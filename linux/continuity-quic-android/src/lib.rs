use bytes::{BufMut, Bytes, BytesMut};
use jni::objects::{GlobalRef, JByteArray, JByteBuffer, JClass, JObject, JValue};
use jni::sys::jint;
use jni::{JNIEnv, JavaVM};
use quinn::crypto::rustls::QuicServerConfig;
use quinn::{Endpoint, RecvStream, SendStream, ServerConfig, TransportConfig};
use rustls::client::danger::HandshakeSignatureValid;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::{DigitallySignedStruct, DistinguishedName, SignatureScheme};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::os::fd::FromRawFd;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::runtime::Runtime;
use tokio::sync::mpsc;

const STREAM_CONTROL: u8 = 0x01;
const STREAM_VIDEO: u8 = 0x02;
const STREAM_AUDIO: u8 = 0x03;
const STREAM_INPUT: u8 = 0x04;
const STREAM_EVENT: u8 = 0x05;
const STREAM_FILE: u8 = 0x06;
const STREAM_FS: u8 = 0x07;
const STREAM_CAMERA: u8 = 0x08;
const STREAM_MIC: u8 = 0x09;
const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024 * 1024;
static NEXT_RECEIVE_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Debug)]
struct PermissiveMtlsVerifier {
    algs: rustls::crypto::WebPkiSupportedAlgorithms,
}

impl ClientCertVerifier for PermissiveMtlsVerifier {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> Result<ClientCertVerified, rustls::Error> {
        Ok(ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.algs)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.algs)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algs.supported_schemes()
    }

    fn client_auth_mandatory(&self) -> bool {
        false
    }
}

struct MediaChannel {
    tx: mpsc::Sender<Bytes>,
    conn: quinn::Connection,
}

struct QuicServerState {
    rt: Runtime,
    jvm: JavaVM,
    callback: GlobalRef,
    running: AtomicBool,
    endpoint: Endpoint,
    next_conn_id: AtomicU64,
    video_streams: Mutex<HashMap<i32, MediaChannel>>,
    audio_streams: Mutex<HashMap<i32, MediaChannel>>,
    video_headers: Mutex<HashMap<i32, Bytes>>,
    audio_headers: Mutex<HashMap<i32, Bytes>>,
    event_senders: Mutex<HashMap<u64, mpsc::Sender<Bytes>>>,
    connections: Mutex<HashMap<u64, quinn::Connection>>,
    camera_tx: Mutex<Option<(u64, mpsc::Sender<Bytes>)>>,
    mic_tx: Mutex<Option<(u64, mpsc::Sender<Bytes>)>>,
}

static STATE: OnceLock<Mutex<Option<Arc<QuicServerState>>>> = OnceLock::new();

fn state_lock() -> &'static Mutex<Option<Arc<QuicServerState>>> {
    STATE.get_or_init(|| Mutex::new(None))
}

fn peer_der(conn: &quinn::Connection) -> Option<CertificateDer<'static>> {
    let certs = conn.peer_identity()?.downcast::<Vec<CertificateDer<'static>>>().ok()?;
    (*certs).into_iter().next()
}

fn is_pinned(state: &QuicServerState, cert: &[u8]) -> Option<bool> {
    let mut env = state.jvm.attach_current_thread().ok()?;
    let der = env.byte_array_from_slice(cert).ok()?;
    env.call_method(state.callback.as_obj(), "isPeerPinned", "([B)Z",
        &[JValue::Object(&der)]).ok()?.z().ok()
}

fn call_control(
    state: &QuicServerState,
    conn_id: u64,
    cert: &[u8],
    pairing_only: bool,
    req_bytes: &[u8],
) -> Option<Vec<u8>> {
    let mut env = state.jvm.attach_current_thread().ok()?;
    let cert_j = env.byte_array_from_slice(cert).ok()?;
    let req_j = env.byte_array_from_slice(req_bytes).ok()?;
    let res = env
        .call_method(
            state.callback.as_obj(),
            "onControlMessage",
            "(J[BZ[B)[B",
            &[
                JValue::Long(conn_id as i64),
                JValue::Object(&cert_j),
                JValue::Bool(u8::from(pairing_only)),
                JValue::Object(&req_j),
            ],
        )
        .ok()?
        .l()
        .ok()?;
    if res.is_null() {
        return None;
    }
    let arr: JByteArray = res.into();
    env.convert_byte_array(arr).ok()
}

fn call_input(state: &QuicServerState, env_bytes: &[u8]) {
    let Ok(mut env) = state.jvm.attach_current_thread() else {
        return;
    };
    let Ok(bytes_j) = env.byte_array_from_slice(env_bytes) else {
        return;
    };
    let _ = env.call_method(
        state.callback.as_obj(),
        "onInputMessage",
        "([B)V",
        &[JValue::Object(&bytes_j)],
    );
}

fn call_abr(state: &QuicServerState, display_id: i32, data: &[u8]) {
    let Ok(mut env) = state.jvm.attach_current_thread() else {
        return;
    };
    let Ok(bytes_j) = env.byte_array_from_slice(data) else {
        return;
    };
    let _ = env.call_method(
        state.callback.as_obj(),
        "onAbrFeedback",
        "(I[B)V",
        &[JValue::Int(display_id), JValue::Object(&bytes_j)],
    );
}

fn file_spec(state: &QuicServerState, header: &[u8]) -> Option<(u64, Vec<u8>)> {
    let mut env = state.jvm.attach_current_thread().ok()?;
    let hdr = env.byte_array_from_slice(header).ok()?;
    let result = env.call_method(state.callback.as_obj(), "onFileSpec", "([B)[B",
        &[JValue::Object(&hdr)]).ok()?.l().ok()?;
    if result.is_null() {
        return None;
    }
    let spec = env.convert_byte_array(JByteArray::from(result)).ok()?;
    let size = u64::from_be_bytes(spec.get(..8)?.try_into().ok()?);
    let hash = &spec[8..];
    if size > MAX_FILE_BYTES || !(hash.is_empty() || hash.len() == 32) {
        return None;
    }
    Some((size, hash.to_vec()))
}

fn call_file_incoming(state: &QuicServerState, receive_id: u64, header_bytes: &[u8]) -> i32 {
    let Ok(mut env) = state.jvm.attach_current_thread() else {
        return -1;
    };
    let Ok(hdr_j) = env.byte_array_from_slice(header_bytes) else {
        return -1;
    };
    env.call_method(
        state.callback.as_obj(),
        "onFileIncoming",
        "(J[B)I",
        &[JValue::Long(receive_id as i64), JValue::Object(&hdr_j)],
    )
    .ok()
    .and_then(|v| v.i().ok())
    .unwrap_or(-1)
}

fn call_file_complete(
    state: &QuicServerState,
    receive_id: u64,
    header_bytes: &[u8],
    ok: bool,
    error: &str,
) -> Option<Vec<u8>> {
    let mut env = state.jvm.attach_current_thread().ok()?;
    let hdr_j = env.byte_array_from_slice(header_bytes).ok()?;
    let err_j = env.new_string(error).ok()?;
    let res = env
        .call_method(
            state.callback.as_obj(),
            "onFileComplete",
            "(J[BZLjava/lang/String;)[B",
            &[
                JValue::Long(receive_id as i64),
                JValue::Object(&hdr_j),
                JValue::Bool(if ok { 1 } else { 0 }),
                JValue::Object(&err_j),
            ],
        )
        .ok()?
        .l()
        .ok()?;
    if res.is_null() {
        return None;
    }
    let arr: JByteArray = res.into();
    env.convert_byte_array(arr).ok()
}

async fn handle_file_stream(
    state: Arc<QuicServerState>,
    mut send: SendStream,
    mut recv: RecvStream,
) {
    let mut len_buf = [0u8; 4];
    if recv.read_exact(&mut len_buf).await.is_err() {
        return;
    }
    let hdr_len = u32::from_be_bytes(len_buf) as usize;
    if hdr_len == 0 || hdr_len > 65536 {
        return;
    }
    let mut hdr_buf = vec![0u8; hdr_len];
    if recv.read_exact(&mut hdr_buf).await.is_err() {
        return;
    }

    let receive_id = NEXT_RECEIVE_ID.fetch_add(1, Ordering::Relaxed);
    let st_in = state.clone();
    let hdr_in = hdr_buf.clone();
    let destination = tokio::task::spawn_blocking(move || {
        let (size, hash) = file_spec(&st_in, &hdr_in)?;
        Some((call_file_incoming(&st_in, receive_id, &hdr_in), size, hash))
    }).await.ok().flatten();

    let (ok, err_msg) = if let Some((fd, size, expected_hash)) = destination.filter(|d| d.0 >= 0) {
        let std_file = unsafe { std::fs::File::from_raw_fd(fd) };
        let mut file = tokio::fs::File::from_std(std_file);
        let mut chunk = vec![0u8; 64 * 1024];
        let mut copy_err: Option<String> = None;
        let mut remaining = size;
        let mut hasher = Sha256::new();
        loop {
            match recv.read(&mut chunk).await {
                Ok(Some(0)) | Ok(None) => break,
                Ok(Some(n)) => {
                    if n as u64 > remaining {
                        copy_err = Some("File exceeds declared size".into());
                        break;
                    }
                    remaining -= n as u64;
                    if !expected_hash.is_empty() {
                        hasher.update(&chunk[..n]);
                    }
                    if let Err(e) = file.write_all(&chunk[..n]).await {
                        copy_err = Some(format!("write failed: {e}"));
                        break;
                    }
                }
                Err(e) => {
                    copy_err = Some(format!("recv failed: {e}"));
                    break;
                }
            }
        }
        if copy_err.is_none() && remaining != 0 {
            copy_err = Some("File shorter than declared size".into());
        }
        if copy_err.is_none() && !expected_hash.is_empty()
            && &hasher.finalize()[..] != expected_hash.as_slice()
        {
            copy_err = Some("File SHA-256 mismatch".into());
        }
        if copy_err.is_none() {
            if let Err(e) = file.flush().await {
                copy_err = Some(format!("flush failed: {e}"));
            }
        }
        drop(file);
        match copy_err {
            None => (true, String::new()),
            Some(e) => (false, e),
        }
    } else {
        (false, "Invalid file header or destination unavailable".into())
    };
    if !ok {
        let _ = recv.stop(1u32.into());
    }

    let st_done = state.clone();
    if let Ok(Some(ack_bytes)) =
        tokio::task::spawn_blocking(move || call_file_complete(&st_done, receive_id, &hdr_buf, ok, &err_msg))
            .await
    {
        let ack_len = (ack_bytes.len() as u32).to_be_bytes();
        let _ = send.write_all(&ack_len).await;
        let _ = send.write_all(&ack_bytes).await;
    }
    let _ = send.finish();
}

fn call_fs(state: &QuicServerState, req_bytes: &[u8]) -> Option<Vec<u8>> {
    let mut env = state.jvm.attach_current_thread().ok()?;
    let req_j = env.byte_array_from_slice(req_bytes).ok()?;
    let res = env
        .call_method(
            state.callback.as_obj(),
            "onFsMessage",
            "([B)[B",
            &[JValue::Object(&req_j)],
        )
        .ok()?
        .l()
        .ok()?;
    if res.is_null() {
        return None;
    }
    let arr: JByteArray = res.into();
    env.convert_byte_array(arr).ok()
}

async fn handle_fs_stream(
    state: Arc<QuicServerState>,
    mut send: SendStream,
    mut recv: RecvStream,
) {
    let mut len_buf = [0u8; 4];
    while recv.read_exact(&mut len_buf).await.is_ok() {
        let len = u32::from_be_bytes(len_buf) as usize;
        if len == 0 || len > 8 * 1024 * 1024 {
            break;
        }
        let mut req_buf = vec![0u8; len];
        if recv.read_exact(&mut req_buf).await.is_err() {
            break;
        }
        let st = state.clone();
        let resp = tokio::task::spawn_blocking(move || call_fs(&st, &req_buf))
            .await
            .ok()
            .flatten()
            .unwrap_or_default();
        let resp_len = (resp.len() as u32).to_be_bytes();
        if send.write_all(&resp_len).await.is_err() || send.write_all(&resp).await.is_err() {
            break;
        }
    }
}

async fn handle_control_stream(
    state: Arc<QuicServerState>,
    conn_id: u64,
    cert: CertificateDer<'static>,
    mut send: SendStream,
    mut recv: RecvStream,
) {
    let mut len_buf = [0u8; 4];
    while recv.read_exact(&mut len_buf).await.is_ok() {
        let len = u32::from_be_bytes(len_buf) as usize;
        if len == 0 || len > 20 * 1024 * 1024 {
            break;
        }
        let mut req_buf = vec![0u8; len];
        if recv.read_exact(&mut req_buf).await.is_err() {
            break;
        }
        let st = state.clone();
        let der = cert.clone();
        let resp = tokio::task::spawn_blocking(move || call_control(&st, conn_id, der.as_ref(), false, &req_buf))
            .await
            .ok()
            .flatten();
        let Some(resp_bytes) = resp else {
            break;
        };
        let rlen = (resp_bytes.len() as u32).to_be_bytes();
        if send.write_all(&rlen).await.is_err() || send.write_all(&resp_bytes).await.is_err() {
            break;
        }
    }
}

async fn handle_media_stream(
    state: Arc<QuicServerState>,
    conn: quinn::Connection,
    is_video: bool,
    mut send: SendStream,
    mut recv: RecvStream,
) {
    let mut id_buf = [0u8; 4];
    if recv.read_exact(&mut id_buf).await.is_err() {
        return;
    }
    let display_id = i32::from_be_bytes(id_buf);
    let (tx, mut rx) = mpsc::channel::<Bytes>(96);

    let cached_hdr = {
        let hdr_map = if is_video {
            &state.video_headers
        } else {
            &state.audio_headers
        };
        hdr_map.lock().ok().and_then(|m| m.get(&display_id).cloned())
    };
    {
        let map = if is_video {
            &state.video_streams
        } else {
            &state.audio_streams
        };
        if let Ok(mut guard) = map.lock() {
            guard.insert(display_id, MediaChannel { tx, conn });
        }
    }

    if let Some(hdr) = cached_hdr {
        if send.write_all(&hdr).await.is_err() {
            return;
        }
    }

    if is_video {
        let st = state.clone();
        tokio::spawn(async move {
            let mut fb = [0u8; 12];
            while recv.read_exact(&mut fb).await.is_ok() {
                let st2 = st.clone();
                let _ = tokio::task::spawn_blocking(move || call_abr(&st2, display_id, &fb)).await;
            }
        });
    }

    while let Some(pkt) = rx.recv().await {
        if send.write_all(&pkt).await.is_err() {
            break;
        }
    }
    let map = if is_video {
        &state.video_streams
    } else {
        &state.audio_streams
    };
    if let Ok(mut guard) = map.lock() {
        guard.remove(&display_id);
    }
}

async fn handle_connection(state: Arc<QuicServerState>, incoming: quinn::Incoming) {
    let Ok(conn) = incoming.await else {
        return;
    };
    let conn_id = state.next_conn_id.fetch_add(1, Ordering::Relaxed);
    let Some(cert) = peer_der(&conn) else {
        conn.close(1u32.into(), b"client certificate required");
        return;
    };
    let mut pairing_stream = None;
    let mut pairing_tag_read = false;
    // Admit only pinned peers to normal dispatch and all outbound registries.
    loop {
        {
            let Ok(mut connections) = state.connections.lock() else {
                conn.close(1u32.into(), b"authorization unavailable");
                return;
            };
            match is_pinned(&state, cert.as_ref()) {
                Some(true) if conn.close_reason().is_none() => {
                    connections.insert(conn_id, conn.clone());
                    break;
                }
                Some(false) => {}
                _ => {
                    conn.close(1u32.into(), b"authorization failed");
                    return;
                }
            }
        }
        let stream = if let Some(stream) = pairing_stream.take() {
            Some(stream)
        } else {
            tokio::select! {
                biased;
                _ = conn.read_datagram() => None,
                _ = conn.accept_uni() => None,
                result = conn.accept_bi() => result.ok(),
            }
        };
        let Some((mut send, mut recv)) = stream else {
            conn.close(1u32.into(), b"pair request required");
            return;
        };
        let request = tokio::select! {
            biased;
            _ = conn.read_datagram() => None,
            _ = conn.accept_uni() => None,
            _ = conn.accept_bi() => None,
            result = async {
                if !pairing_tag_read {
                    let mut tag = [0u8; 1];
                    recv.read_exact(&mut tag).await.ok()?;
                    if tag[0] != STREAM_CONTROL {
                        return None;
                    }
                    pairing_tag_read = true;
                }
                let mut len = [0u8; 4];
                recv.read_exact(&mut len).await.ok()?;
                let len = u32::from_be_bytes(len) as usize;
                if len == 0 || len > 64 * 1024 {
                    return None;
                }
                let mut bytes = vec![0; len];
                recv.read_exact(&mut bytes).await.ok()?;
                Some(bytes)
            } => result,
        };
        let Some(request) = request else {
            conn.close(1u32.into(), b"pair request required");
            return;
        };
        let st = state.clone();
        let der = cert.clone();
        let response = tokio::task::spawn_blocking(move || {
            call_control(&st, conn_id, der.as_ref(), true, &request)
        }).await.ok().flatten();
        let Some(response) = response else {
            conn.close(1u32.into(), b"pair request required");
            return;
        };
        if send.write_all(&(response.len() as u32).to_be_bytes()).await.is_err()
            || send.write_all(&response).await.is_err()
        {
            conn.close(1u32.into(), b"pair response failed");
            return;
        }
        pairing_stream = Some((send, recv));
    }
    if let Some((send, recv)) = pairing_stream {
        tokio::spawn(handle_control_stream(state.clone(), conn_id, cert.clone(), send, recv));
    }

    // Server -> Client unsolicited event push stream (clipboard, URL handoff, notifications).
    {
        let (ev_tx, mut ev_rx) = mpsc::channel::<Bytes>(64);
        if let Ok(mut guard) = state.event_senders.lock() {
            guard.insert(conn_id, ev_tx);
        }
        let st = state.clone();
        let c = conn.clone();
        tokio::spawn(async move {
            if let Ok(mut send) = c.open_uni().await {
                if send.write_all(&[STREAM_EVENT]).await.is_ok() {
                    while let Some(pkt) = ev_rx.recv().await {
                        let len = (pkt.len() as u32).to_be_bytes();
                        if send.write_all(&len).await.is_err() || send.write_all(&pkt).await.is_err()
                        {
                            break;
                        }
                    }
                }
            }
            if let Ok(mut guard) = st.event_senders.lock() {
                guard.remove(&conn_id);
            }
        });
    }

    // Datagram receiver for ultra-low-latency input events.
    {
        let st = state.clone();
        let c = conn.clone();
        tokio::spawn(async move {
            while let Ok(dgram) = c.read_datagram().await {
                let st2 = st.clone();
                let _ = tokio::task::spawn_blocking(move || call_input(&st2, &dgram)).await;
            }
        });
    }

    // Uni-stream receiver for reliable input events.
    {
        let st = state.clone();
        let c = conn.clone();
        tokio::spawn(async move {
            while let Ok(mut recv) = c.accept_uni().await {
                let st2 = st.clone();
                tokio::spawn(async move {
                    let mut tag = [0u8; 1];
                    if recv.read_exact(&mut tag).await.is_err() || tag[0] != STREAM_INPUT {
                        return;
                    }
                    let mut len_buf = [0u8; 4];
                    while recv.read_exact(&mut len_buf).await.is_ok() {
                        let len = u32::from_be_bytes(len_buf) as usize;
                        if len == 0 || len > 1024 * 1024 {
                            break;
                        }
                        let mut buf = vec![0u8; len];
                        if recv.read_exact(&mut buf).await.is_err() {
                            break;
                        }
                        let st3 = st2.clone();
                        let _ = tokio::task::spawn_blocking(move || call_input(&st3, &buf)).await;
                    }
                });
            }
        });
    }

    // Bi-stream dispatcher.
    while let Ok((send, mut recv)) = conn.accept_bi().await {
        let mut tag = [0u8; 1];
        if recv.read_exact(&mut tag).await.is_err() {
            continue;
        }
        match tag[0] {
            STREAM_CONTROL => {
                tokio::spawn(handle_control_stream(
                    state.clone(),
                    conn_id,
                    cert.clone(),
                    send,
                    recv,
                ));
            }
            STREAM_VIDEO => {
                tokio::spawn(handle_media_stream(state.clone(), conn.clone(), true, send, recv));
            }
            STREAM_AUDIO => {
                tokio::spawn(handle_media_stream(state.clone(), conn.clone(), false, send, recv));
            }
            STREAM_FILE => {
                tokio::spawn(handle_file_stream(state.clone(), send, recv));
            }
            STREAM_FS => {
                tokio::spawn(handle_fs_stream(state.clone(), send, recv));
            }
            STREAM_CAMERA => {
                tokio::spawn(handle_outbound_media_stream(state.clone(), true, send, recv));
            }
            STREAM_MIC => {
                tokio::spawn(handle_outbound_media_stream(state.clone(), false, send, recv));
            }
            _ => {}
        }
    }
    if let Ok(mut guard) = state.connections.lock() {
        guard.remove(&conn_id);
    }
    if let Ok(mut guard) = state.event_senders.lock() {
        guard.remove(&conn_id);
    }
}

#[no_mangle]
pub extern "system" fn Java_com_continuity_app_link_QuicTransport_nativeStartServer(
    env: JNIEnv,
    _cls: JClass,
    cert_der: JByteArray,
    key_pkcs8_der: JByteArray,
    preferred_port: jint,
    callback: JObject,
) -> jint {
    let _ = rustls::crypto::ring::default_provider().install_default();

    let Ok(cert_bytes) = env.convert_byte_array(&cert_der) else {
        return -1;
    };
    let Ok(key_bytes) = env.convert_byte_array(&key_pkcs8_der) else {
        return -1;
    };
    let Ok(jvm) = env.get_java_vm() else {
        return -1;
    };
    let Ok(cb_ref) = env.new_global_ref(callback) else {
        return -1;
    };

    let rt = match Runtime::new() {
        Ok(r) => r,
        Err(_) => return -1,
    };

    let verifier = Arc::new(PermissiveMtlsVerifier {
        algs: rustls::crypto::ring::default_provider().signature_verification_algorithms,
    });
    let certs = vec![CertificateDer::from(cert_bytes)];
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key_bytes));
    let mut tls_cfg = match rustls::ServerConfig::builder()
        .with_client_cert_verifier(verifier)
        .with_single_cert(certs, key)
    {
        Ok(c) => c,
        Err(_) => return -1,
    };
    tls_cfg.alpn_protocols = vec![b"continuity-quic/1".to_vec()];

    let Ok(quic_tls) = QuicServerConfig::try_from(tls_cfg) else {
        return -1;
    };
    let mut server_cfg = ServerConfig::with_crypto(Arc::new(quic_tls));
    let mut transport = TransportConfig::default();
    transport.max_idle_timeout(Some(Duration::from_secs(30).try_into().unwrap()));
    transport.keep_alive_interval(Some(Duration::from_secs(5)));
    transport.initial_rtt(Duration::from_millis(5));
    transport.send_window(8 * 1024 * 1024);
    transport.receive_window((8u32 * 1024 * 1024).into());
    transport.stream_receive_window((2u32 * 1024 * 1024).into());
    transport.datagram_receive_buffer_size(Some(256 * 1024));
    server_cfg.transport_config(Arc::new(transport));

    let _guard = rt.enter();
    let bind_port = if preferred_port > 0 && preferred_port <= 65535 {
        preferred_port as u16
    } else {
        0
    };
    let endpoint = Endpoint::server(
        server_cfg.clone(),
        SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, bind_port)),
    )
    .or_else(|_| {
        Endpoint::server(
            server_cfg,
            SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0)),
        )
    });
    let Ok(endpoint) = endpoint else {
        return -1;
    };
    let local_port = endpoint.local_addr().map(|a| a.port() as jint).unwrap_or(-1);

    let state = Arc::new(QuicServerState {
        rt,
        jvm,
        callback: cb_ref,
        running: AtomicBool::new(true),
        endpoint: endpoint.clone(),
        next_conn_id: AtomicU64::new(1),
        video_streams: Mutex::new(HashMap::new()),
        audio_streams: Mutex::new(HashMap::new()),
        video_headers: Mutex::new(HashMap::new()),
        audio_headers: Mutex::new(HashMap::new()),
        event_senders: Mutex::new(HashMap::new()),
        connections: Mutex::new(HashMap::new()),
        camera_tx: Mutex::new(None),
        mic_tx: Mutex::new(None),
    });

    if let Ok(mut guard) = state_lock().lock() {
        if let Some(old) = guard.take() {
            old.running.store(false, Ordering::Relaxed);
            old.endpoint.close(0u32.into(), b"restart");
        }
        *guard = Some(state.clone());
    }

    let st_loop = state.clone();
    state.rt.spawn(async move {
        while st_loop.running.load(Ordering::Relaxed) {
            let Some(incoming) = st_loop.endpoint.accept().await else {
                break;
            };
            tokio::spawn(handle_connection(st_loop.clone(), incoming));
        }
    });

    local_port
}

#[no_mangle]
pub extern "system" fn Java_com_continuity_app_link_QuicTransport_nativeStopServer(
    _env: JNIEnv,
    _cls: JClass,
) {
    if let Ok(mut guard) = state_lock().lock() {
        if let Some(old) = guard.take() {
            old.running.store(false, Ordering::Relaxed);
            old.endpoint.close(0u32.into(), b"shutdown");
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_com_continuity_app_link_QuicTransport_nativeDisconnectPeers(
    _env: JNIEnv,
    _obj: JObject,
) {
    if let Ok(state) = state_lock().lock() {
        if let Some(state) = state.as_ref() {
            if let Ok(mut connections) = state.connections.lock() {
                for (_, conn) in connections.drain() {
                    conn.close(1u32.into(), b"pairing revoked");
                }
            }
        }
    }
}

fn push_framed_bytes(is_video: bool, display_id: i32, payload: &[u8], is_header: bool) {
    let state = {
        let Ok(guard) = state_lock().lock() else {
            return;
        };
        guard.clone()
    };
    let Some(state) = state else {
        return;
    };

    let mut framed = BytesMut::with_capacity(4 + payload.len());
    framed.put_u32(payload.len() as u32);
    framed.extend_from_slice(payload);
    let bytes = framed.freeze();

    if is_header {
        let hdr_map = if is_video {
            &state.video_headers
        } else {
            &state.audio_headers
        };
        if let Ok(mut guard) = hdr_map.lock() {
            guard.insert(display_id, bytes.clone());
        }
    }

    let map = if is_video {
        &state.video_streams
    } else {
        &state.audio_streams
    };
    if let Ok(guard) = map.lock() {
        if let Some(ch) = guard.get(&display_id) {
            if !is_video && !is_header {
                let mut dgram = BytesMut::with_capacity(9 + payload.len());
                dgram.put_u8(STREAM_AUDIO);
                dgram.put_i32(display_id);
                dgram.put_u32(payload.len() as u32);
                dgram.extend_from_slice(payload);
                if ch.conn.send_datagram(dgram.freeze()).is_ok() {
                    return;
                }
            }
            let _ = ch.tx.try_send(bytes);
        }
    };
}

fn send_from_buffer(
    env: &JNIEnv,
    buf: &JByteBuffer,
    offset: jint,
    len: jint,
    is_video: bool,
    display_id: i32,
    is_header: bool,
) {
    if len <= 0 || offset < 0 {
        return;
    }
    let Ok(ptr) = env.get_direct_buffer_address(buf) else {
        return;
    };
    let Ok(cap) = env.get_direct_buffer_capacity(buf) else {
        return;
    };
    let off = offset as usize;
    if off >= cap {
        return;
    }
    let n = (len as usize).min(cap - off);
    let slice = unsafe { std::slice::from_raw_parts(ptr.add(off), n) };
    push_framed_bytes(is_video, display_id, slice, is_header);
}

#[no_mangle]
pub extern "system" fn Java_com_continuity_app_link_QuicTransport_nativeSendVideoDirect(
    env: JNIEnv,
    _cls: JClass,
    display_id: jint,
    buf: JByteBuffer,
    offset: jint,
    len: jint,
    is_header: jint,
) {
    send_from_buffer(&env, &buf, offset, len, true, display_id, is_header != 0);
}

#[no_mangle]
pub extern "system" fn Java_com_continuity_app_link_QuicTransport_nativeSendVideoBytes(
    env: JNIEnv,
    _cls: JClass,
    display_id: jint,
    arr: JByteArray,
    is_header: jint,
) {
    if let Ok(bytes) = env.convert_byte_array(&arr) {
        push_framed_bytes(true, display_id, &bytes, is_header != 0);
    }
}

#[no_mangle]
pub extern "system" fn Java_com_continuity_app_link_QuicTransport_nativeSendAudioDirect(
    env: JNIEnv,
    _cls: JClass,
    display_id: jint,
    buf: JByteBuffer,
    offset: jint,
    len: jint,
) {
    send_from_buffer(&env, &buf, offset, len, false, display_id, false);
}

#[no_mangle]
pub extern "system" fn Java_com_continuity_app_link_QuicTransport_nativeSetAudioHeader(
    env: JNIEnv,
    _cls: JClass,
    display_id: jint,
    arr: JByteArray,
) {
    let state = {
        let Ok(guard) = state_lock().lock() else {
            return;
        };
        guard.clone()
    };
    let Some(state) = state else {
        return;
    };
    if let Ok(bytes) = env.convert_byte_array(&arr) {
        let b = Bytes::from(bytes);
        if let Ok(mut guard) = state.audio_headers.lock() {
            guard.insert(display_id, b.clone());
        }
        if let Ok(guard) = state.audio_streams.lock() {
            if let Some(ch) = guard.get(&display_id) {
                let _ = ch.tx.try_send(b);
            }
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_com_continuity_app_link_QuicTransport_nativeClearMediaSession(
    _env: JNIEnv,
    _cls: JClass,
    display_id: jint,
) {
    let state = {
        let Ok(guard) = state_lock().lock() else {
            return;
        };
        guard.clone()
    };
    if let Some(state) = state {
        if let Ok(mut g) = state.video_streams.lock() {
            g.remove(&display_id);
        }
        if let Ok(mut g) = state.audio_streams.lock() {
            g.remove(&display_id);
        }
        if let Ok(mut g) = state.video_headers.lock() {
            g.remove(&display_id);
        }
        if let Ok(mut g) = state.audio_headers.lock() {
            g.remove(&display_id);
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_com_continuity_app_link_QuicTransport_nativeSendEvent(
    env: JNIEnv,
    _cls: JClass,
    env_bytes: JByteArray,
) {
    let Ok(bytes) = env.convert_byte_array(&env_bytes) else {
        return;
    };
    let state = {
        let Ok(guard) = state_lock().lock() else {
            return;
        };
        guard.clone()
    };
    let Some(state) = state else {
        return;
    };
    let pkt = Bytes::from(bytes);
    if let Ok(guard) = state.event_senders.lock() {
        for tx in guard.values() {
            let _ = tx.try_send(pkt.clone());
        }
    };
}

#[no_mangle]
pub extern "system" fn Java_com_continuity_app_link_QuicTransport_nativeSendFile<'local>(
    env: JNIEnv<'local>,
    _cls: JClass<'local>,
    header_bytes: JByteArray<'local>,
    fd: jint,
) -> JByteArray<'local> {
    if fd < 0 {
        return JObject::null().into();
    }
    let std_file = unsafe { std::fs::File::from_raw_fd(fd) };
    let Ok(hdr) = env.convert_byte_array(&header_bytes) else {
        drop(std_file);
        return JObject::null().into();
    };
    let state = {
        let Ok(guard) = state_lock().lock() else {
            drop(std_file);
            return JObject::null().into();
        };
        guard.clone()
    };
    let Some(state) = state else {
        drop(std_file);
        return JObject::null().into();
    };
    let conn = {
        let Ok(guard) = state.connections.lock() else {
            drop(std_file);
            return JObject::null().into();
        };
        guard.values().find(|conn| conn.close_reason().is_none()).cloned()
    };
    let Some(conn) = conn else {
        drop(std_file);
        return JObject::null().into();
    };

    let ack_bytes: Option<Vec<u8>> = state.rt.block_on(async move {
        let (mut send, mut recv) = conn.open_bi().await.ok()?;
        send.write_all(&[STREAM_FILE]).await.ok()?;
        send.write_all(&(hdr.len() as u32).to_be_bytes()).await.ok()?;
        send.write_all(&hdr).await.ok()?;

        let mut file = tokio::fs::File::from_std(std_file);
        let mut chunk = vec![0u8; 64 * 1024];
        loop {
            let n = file.read(&mut chunk).await.ok()?;
            if n == 0 {
                break;
            }
            send.write_all(&chunk[..n]).await.ok()?;
        }
        send.finish().ok()?;

        let mut len_buf = [0u8; 4];
        tokio::time::timeout(Duration::from_secs(30), recv.read_exact(&mut len_buf))
            .await
            .ok()?
            .ok()?;
        let ack_len = u32::from_be_bytes(len_buf) as usize;
        if ack_len == 0 || ack_len > 65536 {
            return None;
        }
        let mut ack_buf = vec![0u8; ack_len];
        tokio::time::timeout(Duration::from_secs(30), recv.read_exact(&mut ack_buf))
            .await
            .ok()?
            .ok()?;
        Some(ack_buf)
    });

    match ack_bytes {
        Some(bytes) => env
            .byte_array_from_slice(&bytes)
            .unwrap_or_else(|_| JObject::null().into()),
        None => JObject::null().into(),
    }
}

async fn handle_outbound_media_stream(
    state: Arc<QuicServerState>,
    is_camera: bool,
    mut send: SendStream,
    mut recv: RecvStream,
) {
    let stream_id = state.next_conn_id.fetch_add(1, Ordering::Relaxed);
    let (tx, mut rx) = mpsc::channel::<Bytes>(128);
    {
        let lock = if is_camera {
            &state.camera_tx
        } else {
            &state.mic_tx
        };
        if let Ok(mut guard) = lock.lock() {
            *guard = Some((stream_id, tx));
        }
    }

    let mut eof_buf = [0u8; 64];
    loop {
        tokio::select! {
            maybe_chunk = rx.recv() => {
                let Some(chunk) = maybe_chunk else { break; };
                if send.write_all(&chunk).await.is_err() {
                    break;
                }
            }
            res = recv.read(&mut eof_buf) => {
                match res {
                    Ok(None) | Err(_) => break,
                    Ok(Some(_)) => {}
                }
            }
        }
    }
    let _ = send.finish();
    let lock = if is_camera {
        &state.camera_tx
    } else {
        &state.mic_tx
    };
    if let Ok(mut guard) = lock.lock() {
        if guard.as_ref().map(|(id, _)| *id) == Some(stream_id) {
            *guard = None;
        }
    }
}

fn send_outbound_media(is_camera: bool, env: JNIEnv, data: JByteArray) -> bool {
    let Ok(bytes) = env.convert_byte_array(&data) else {
        return false;
    };
    let state = {
        let Ok(guard) = state_lock().lock() else {
            return false;
        };
        guard.clone()
    };
    let Some(state) = state else {
        return false;
    };
    let lock = if is_camera {
        &state.camera_tx
    } else {
        &state.mic_tx
    };
    let ok = if let Ok(guard) = lock.lock() {
        if let Some((_, tx)) = guard.as_ref() {
            tx.try_send(Bytes::from(bytes)).is_ok()
        } else {
            false
        }
    } else {
        false
    };
    ok
}

#[no_mangle]
pub extern "system" fn Java_com_continuity_app_link_QuicTransport_nativeSendCameraData(
    env: JNIEnv,
    _cls: JClass,
    data: JByteArray,
) -> jni::sys::jboolean {
    if send_outbound_media(true, env, data) { 1 } else { 0 }
}

#[no_mangle]
pub extern "system" fn Java_com_continuity_app_link_QuicTransport_nativeSendMicData(
    env: JNIEnv,
    _cls: JClass,
    data: JByteArray,
) {
    let _ = send_outbound_media(false, env, data);
}
