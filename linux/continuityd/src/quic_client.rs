use crate::certs::{build_quic_tls_config, Identity};
use crate::proto;
use anyhow::{bail, Context, Result};
use prost::Message;
use quinn::crypto::rustls::QuicClientConfig;
use quinn::{ClientConfig, Connection, Endpoint, RecvStream, SendStream, TransportConfig};
use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixListener;
use tokio::sync::{broadcast, mpsc, Mutex};
use tracing::{info, warn};

const STREAM_CONTROL: u8 = 0x01;
const STREAM_VIDEO: u8 = 0x02;
const STREAM_AUDIO: u8 = 0x03;
const STREAM_INPUT: u8 = 0x04;
const STREAM_EVENT: u8 = 0x05;
const STREAM_FILE: u8 = crate::file_transfer::STREAM_FILE;
const STREAM_FS: u8 = 0x07;
pub const STREAM_CAMERA: u8 = 0x08;
pub const STREAM_MIC: u8 = 0x09;

static NEXT_REQ_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Clone)]
pub struct QuicConnection {
    pub conn: Connection,
    control: Arc<Mutex<(SendStream, RecvStream)>>,
    fs_stream: Arc<Mutex<Option<(SendStream, RecvStream)>>>,
    audio_dgram_sinks: Arc<std::sync::Mutex<HashMap<i32, mpsc::Sender<Vec<u8>>>>>,
    pub server_cert_der: Vec<u8>,
}

fn runtime_dir() -> PathBuf {
    std::env::var("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("/tmp"))
}

impl QuicConnection {
    pub async fn connect(
        host: &str,
        qport: u16,
        identity: &Identity,
        expected_der: Option<Vec<u8>>,
        expected_fp_prefix: Option<String>,
        event_tx: Option<broadcast::Sender<proto::Envelope>>,
    ) -> Result<Self> {
        // Only a connection to an exact pinned certificate may push data to us. A pairing
        // connection (fingerprint prefix only) is limited to the PairRequest round trip.
        let trusted = expected_der.is_some();
        let (tls_cfg, captured_der) =
            build_quic_tls_config(identity, expected_der, expected_fp_prefix)?;
        let quic_tls = QuicClientConfig::try_from(tls_cfg)
            .map_err(|e| anyhow::anyhow!("QUIC TLS config error: {e:?}"))?;
        let mut client_cfg = ClientConfig::new(Arc::new(quic_tls));
        let mut transport = TransportConfig::default();
        transport.max_idle_timeout(Some(Duration::from_secs(30).try_into().unwrap()));
        transport.keep_alive_interval(Some(Duration::from_secs(5)));
        transport.initial_rtt(Duration::from_millis(5));
        transport.send_window(8 * 1024 * 1024);
        transport.receive_window((8u32 * 1024 * 1024).into());
        transport.stream_receive_window((2u32 * 1024 * 1024).into());
        transport.datagram_receive_buffer_size(Some(256 * 1024));
        client_cfg.transport_config(Arc::new(transport));

        let mut endpoint = Endpoint::client(SocketAddr::V4(SocketAddrV4::new(
            Ipv4Addr::UNSPECIFIED,
            0,
        )))?;
        endpoint.set_default_client_config(client_cfg);

        let remote: SocketAddr = format!("{host}:{qport}")
            .parse()
            .with_context(|| format!("Invalid QUIC address {host}:{qport}"))?;
        let conn = endpoint
            .connect(remote, "continuity.local")?
            .await
            .with_context(|| format!("QUIC connect to {host}:{qport} failed"))?;

        let server_cert_der = captured_der
            .lock()
            .ok()
            .and_then(|g| g.clone())
            .context("Missing server certificate after QUIC handshake")?;

        let (mut send, recv) = conn.open_bi().await?;
        send.write_all(&[STREAM_CONTROL]).await?;

        let audio_dgram_sinks: Arc<std::sync::Mutex<HashMap<i32, mpsc::Sender<Vec<u8>>>>> =
            Arc::new(std::sync::Mutex::new(HashMap::new()));
        if trusted {
            let c = conn.clone();
            let sinks = audio_dgram_sinks.clone();
            tokio::spawn(async move {
                while let Ok(dgram) = c.read_datagram().await {
                    if dgram.len() > 9 && dgram[0] == STREAM_AUDIO {
                        let did = i32::from_be_bytes([dgram[1], dgram[2], dgram[3], dgram[4]]);
                        let frame = dgram[5..].to_vec();
                        if let Ok(guard) = sinks.lock() {
                            if let Some(tx) = guard.get(&did) {
                                let _ = tx.try_send(frame);
                            }
                        }
                    }
                }
            });
        }

        if let Some(ev_tx) = event_tx.filter(|_| trusted) {
            let c = conn.clone();
            tokio::spawn(async move {
                while let Ok(mut uni) = c.accept_uni().await {
                    let ev_tx = ev_tx.clone();
                    tokio::spawn(async move {
                        let mut tag = [0u8; 1];
                        if uni.read_exact(&mut tag).await.is_err() || tag[0] != STREAM_EVENT {
                            return;
                        }
                        let mut len_buf = [0u8; 4];
                        while uni.read_exact(&mut len_buf).await.is_ok() {
                            let len = u32::from_be_bytes(len_buf) as usize;
                            if len == 0 || len > 20 * 1024 * 1024 {
                                break;
                            }
                            let mut buf = vec![0u8; len];
                            if uni.read_exact(&mut buf).await.is_err() {
                                break;
                            }
                            if let Ok(env) = proto::Envelope::decode(buf.as_slice()) {
                                let _ = ev_tx.send(env);
                            }
                        }
                    });
                }
            });
        }

        // Accept incoming bidirectional streams (file handoff from Android), pinned peers only.
        if trusted {
            let c = conn.clone();
            tokio::spawn(async move {
                while let Ok((send, mut recv)) = c.accept_bi().await {
                    tokio::spawn(async move {
                        let mut tag = [0u8; 1];
                        if recv.read_exact(&mut tag).await.is_err() {
                            return;
                        }
                        if tag[0] == STREAM_FILE {
                            crate::file_transfer::handle_incoming_file_stream(send, recv).await;
                        }
                    });
                }
            });
        }

        Ok(Self {
            conn,
            control: Arc::new(Mutex::new((send, recv))),
            fs_stream: Arc::new(Mutex::new(None)),
            audio_dgram_sinks,
            server_cert_der,
        })
    }

    pub async fn request(&self, payload: proto::envelope::Payload) -> Result<proto::Envelope> {
        let req_id = NEXT_REQ_ID.fetch_add(1, Ordering::Relaxed);
        let env = proto::Envelope {
            request_id: req_id,
            payload: Some(payload),
        };
        let encoded = env.encode_to_vec();
        let len = (encoded.len() as u32).to_be_bytes();

        let mut guard = self.control.lock().await;
        guard.0.write_all(&len).await?;
        guard.0.write_all(&encoded).await?;

        let mut len_buf = [0u8; 4];
        guard.1.read_exact(&mut len_buf).await?;
        let resp_len = u32::from_be_bytes(len_buf) as usize;
        if resp_len > 16 * 1024 * 1024 {
            bail!("QUIC response frame too large: {resp_len}");
        }
        let mut resp_buf = vec![0u8; resp_len];
        guard.1.read_exact(&mut resp_buf).await?;
        let resp = proto::Envelope::decode(resp_buf.as_slice())?;
        if let Some(proto::envelope::Payload::Error(err)) = &resp.payload {
            bail!("Remote error ({}): {}", err.code, err.message);
        }
        Ok(resp)
    }

    pub async fn open_tagged_bi_stream(
        &self,
        tag: u8,
    ) -> Result<(quinn::SendStream, quinn::RecvStream)> {
        let (mut send, recv) = self.conn.open_bi().await?;
        send.write_all(&[tag]).await?;
        Ok((send, recv))
    }

    pub async fn fs_request(&self, req: proto::FsRequest) -> Result<proto::FsResponse> {
        let encoded = req.encode_to_vec();
        let len = (encoded.len() as u32).to_be_bytes();
        let mut guard = self.fs_stream.lock().await;
        if guard.is_none() {
            let (mut s, r) = self.conn.open_bi().await?;
            s.write_all(&[STREAM_FS]).await?;
            *guard = Some((s, r));
        }
        let (s, r) = guard.as_mut().unwrap();
        let res: Result<proto::FsResponse> = async {
            s.write_all(&len).await?;
            s.write_all(&encoded).await?;
            let mut len_buf = [0u8; 4];
            tokio::time::timeout(std::time::Duration::from_secs(15), r.read_exact(&mut len_buf))
                .await
                .map_err(|_| anyhow::anyhow!("FS response timeout"))??;
            let resp_len = u32::from_be_bytes(len_buf) as usize;
            if resp_len > 8 * 1024 * 1024 {
                bail!("Invalid FS response length: {resp_len}");
            }
            let mut resp_buf = vec![0u8; resp_len];
            if resp_len > 0 {
                tokio::time::timeout(std::time::Duration::from_secs(15), r.read_exact(&mut resp_buf))
                    .await
                    .map_err(|_| anyhow::anyhow!("FS payload timeout"))??;
            }
            Ok(proto::FsResponse::decode(resp_buf.as_slice())?)
        }
        .await;
        if res.is_err() {
            *guard = None;
        }
        res
    }

    pub async fn send_input(&self, payload: proto::envelope::Payload) -> Result<()> {
        let req_id = NEXT_REQ_ID.fetch_add(1, Ordering::Relaxed);
        let env = proto::Envelope {
            request_id: req_id,
            payload: Some(payload),
        };
        let encoded = env.encode_to_vec();
        if self.conn.send_datagram(encoded.clone().into()).is_ok() {
            return Ok(());
        }
        let mut uni = self.conn.open_uni().await?;
        uni.write_all(&[STREAM_INPUT]).await?;
        uni.write_all(&(encoded.len() as u32).to_be_bytes()).await?;
        uni.write_all(&encoded).await?;
        uni.finish()?;
        Ok(())
    }

    /// Bridges QUIC video/audio/ABR streams for `display_id` onto local Unix domain sockets.
    pub async fn bridge_media_unix(
        &self,
        display_id: i32,
        has_audio: bool,
        stream_token: &str,
    ) -> Result<(String, String)> {
        let dir = runtime_dir();
        let v_path = dir.join(format!("continuity-video-{display_id}.sock"));
        let _ = std::fs::remove_file(&v_path);
        let v_listener = UnixListener::bind(&v_path)?;
        let v_path_str = v_path.to_string_lossy().to_string();

        let conn_v = self.conn.clone();
        let tok_v = stream_token.as_bytes().to_vec();
        let vp_clean = v_path.clone();
        tokio::spawn(async move {
            let res = bridge_unix_stream(v_listener, conn_v, STREAM_VIDEO, display_id, tok_v, true, None).await;
            let _ = std::fs::remove_file(&vp_clean);
            if let Err(e) = res {
                warn!("QUIC video bridge ended (display={display_id}): {e:#}");
            }
        });

        let a_path_str = if has_audio {
            let a_path = dir.join(format!("continuity-audio-{display_id}.sock"));
            let _ = std::fs::remove_file(&a_path);
            let a_listener = UnixListener::bind(&a_path)?;
            let a_str = a_path.to_string_lossy().to_string();
            let conn_a = self.conn.clone();
            let tok_a = stream_token.as_bytes().to_vec();
            let ap_clean = a_path.clone();
            let sinks = self.audio_dgram_sinks.clone();
            let (tx, rx) = mpsc::channel::<Vec<u8>>(128);
            if let Ok(mut guard) = sinks.lock() {
                guard.insert(display_id, tx);
            }
            tokio::spawn(async move {
                let res = bridge_unix_stream(a_listener, conn_a, STREAM_AUDIO, display_id, tok_a, false, Some(rx)).await;
                if let Ok(mut guard) = sinks.lock() {
                    guard.remove(&display_id);
                }
                let _ = std::fs::remove_file(&ap_clean);
                if let Err(e) = res {
                    warn!("QUIC audio bridge ended (display={display_id}): {e:#}");
                }
            });
            a_str
        } else {
            String::new()
        };

        info!("QUIC Unix media bridge ready for display={display_id} (video={v_path_str}, audio={a_path_str})");
        Ok((v_path_str, a_path_str))
    }
}

async fn bridge_unix_stream(
    listener: UnixListener,
    conn: Connection,
    tag: u8,
    display_id: i32,
    expected_token: Vec<u8>,
    forward_abr: bool,
    mut dgram_rx: Option<mpsc::Receiver<Vec<u8>>>,
) -> Result<()> {
    let (mut unix, _) = listener.accept().await?;
    if !expected_token.is_empty() {
        let mut tok = vec![0u8; expected_token.len()];
        unix.read_exact(&mut tok).await?;
        if tok != expected_token {
            bail!("Invalid Unix stream token");
        }
    }

    let (mut q_send, mut q_recv) = conn.open_bi().await?;
    let mut init = [0u8; 5];
    init[0] = tag;
    init[1..5].copy_from_slice(&display_id.to_be_bytes());
    q_send.write_all(&init).await?;

    let (mut u_r, mut u_w) = unix.into_split();

    if let Some(mut rx) = dgram_rx.take() {
        // First 10 bytes header comes on the reliable QUIC audio stream, then packets arrive on datagrams (or stream fallback).
        let mut hdr = [0u8; 10];
        q_recv.read_exact(&mut hdr).await?;
        u_w.write_all(&hdr).await?;

        let mut buf = [0u8; 8192];
        loop {
            tokio::select! {
                pkt = rx.recv() => {
                    let Some(p) = pkt else { break };
                    if u_w.write_all(&p).await.is_err() { break; }
                }
                res = q_recv.read(&mut buf) => {
                    match res {
                        Ok(Some(n)) if n > 0 => {
                            if u_w.write_all(&buf[..n]).await.is_err() { break; }
                        }
                        _ => break,
                    }
                }
            }
        }
        return Ok(());
    }

    let down = tokio::spawn(async move {
        let mut buf = [0u8; 64 * 1024];
        loop {
            match q_recv.read(&mut buf).await {
                Ok(Some(n)) if n > 0 => {
                    if u_w.write_all(&buf[..n]).await.is_err() {
                        break;
                    }
                }
                _ => break,
            }
        }
    });

    if forward_abr {
        let mut fb = [0u8; 12];
        while u_r.read_exact(&mut fb).await.is_ok() {
            if q_send.write_all(&fb).await.is_err() {
                break;
            }
        }
    }
    let _ = down.await;
    Ok(())
}
