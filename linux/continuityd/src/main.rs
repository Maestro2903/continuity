mod certs;
mod clipboard;
mod file_transfer;
mod handoff;
mod mdns;
mod pairing;
mod peer_pool;
mod quick_actions;
mod quic_client;
mod remote_fs;
mod webcam;

pub mod proto {
    include!(concat!(env!("OUT_DIR"), "/continuity.rs"));
}

use anyhow::{anyhow, Context, Result};
use certs::{config_dir, load_or_create_identity, load_peers, save_peers, sha256_hex, Identity, PinnedPeer};
use clap::Parser;
use mdns::{DiscoveredPeer, MdnsBrowser};
use peer_pool::PeerPool;
use quic_client::QuicConnection;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::RwLock;
use tracing::{error, info};

#[derive(Parser, Debug)]
#[command(name = "continuityd", about = "ProjectContinuity Linux daemon")]
struct Args {
    #[arg(long)]
    socket: Option<PathBuf>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
enum IpcRequest {
    Discover,
    /// QR pairing v2: create a session and return the URI to show as a QR code.
    PairQrStart,
    /// QR pairing v2: wait until a phone that scanned the QR code completes pairing.
    PairQrWait {
        host: Option<String>,
        port: Option<u16>,
    },
    Pair {
        host: Option<String>,
        port: Option<u16>,
        pin: String,
        fp: Option<String>,
    },
    Capabilities {
        device_id: Option<String>,
        host: Option<String>,
        port: Option<u16>,
    },
    Status {
        device_id: Option<String>,
        host: Option<String>,
        port: Option<u16>,
    },
    Apps {
        device_id: Option<String>,
        host: Option<String>,
        port: Option<u16>,
        #[serde(default)]
        include_system: bool,
    },
    StartApp {
        device_id: Option<String>,
        host: Option<String>,
        port: Option<u16>,
        package_name: String,
        #[serde(default)]
        width: i32,
        #[serde(default)]
        height: i32,
        #[serde(default)]
        dpi: i32,
        #[serde(default = "default_fps")]
        fps: i32,
        #[serde(default)]
        video_codec: String,
    },
    StopApp {
        device_id: Option<String>,
        host: Option<String>,
        port: Option<u16>,
        display_id: i32,
    },
    ResizeApp {
        device_id: Option<String>,
        host: Option<String>,
        port: Option<u16>,
        display_id: i32,
        width: i32,
        height: i32,
        #[serde(default)]
        dpi: i32,
    },
    Touch {
        device_id: Option<String>,
        host: Option<String>,
        port: Option<u16>,
        display_id: i32,
        #[serde(default)]
        pointer_id: i32,
        action: String,
        x: f32,
        y: f32,
        #[serde(default = "default_pressure")]
        pressure: f32,
    },
    Key {
        device_id: Option<String>,
        host: Option<String>,
        port: Option<u16>,
        display_id: i32,
        key_code: i32,
        down: bool,
    },
    Scroll {
        device_id: Option<String>,
        host: Option<String>,
        port: Option<u16>,
        display_id: i32,
        x_axis: f32,
        y_axis: f32,
    },
    MouseMove {
        device_id: Option<String>,
        host: Option<String>,
        port: Option<u16>,
        display_id: i32,
        dx: f32,
        dy: f32,
    },
    MouseButton {
        device_id: Option<String>,
        host: Option<String>,
        port: Option<u16>,
        display_id: i32,
        button_code: i32,
        down: bool,
    },
    FocusDisplay {
        device_id: Option<String>,
        host: Option<String>,
        port: Option<u16>,
        display_id: i32,
    },
    OpenUrl {
        device_id: Option<String>,
        host: Option<String>,
        port: Option<u16>,
        url: String,
    },
    SendClipboard {
        device_id: Option<String>,
        host: Option<String>,
        port: Option<u16>,
        text: String,
    },
    SendFile {
        device_id: Option<String>,
        host: Option<String>,
        port: Option<u16>,
        path: String,
    },
    QuickAction {
        device_id: Option<String>,
        host: Option<String>,
        port: Option<u16>,
        action: String,
        #[serde(default)]
        value: i32,
    },
    StartWebcam {
        device_id: Option<String>,
        host: Option<String>,
        port: Option<u16>,
        #[serde(default = "default_lens")]
        lens: String,
        #[serde(default = "default_cam_w")]
        width: i32,
        #[serde(default = "default_cam_h")]
        height: i32,
        #[serde(default = "default_cam_fps")]
        fps: i32,
        #[serde(default)]
        enable_mic: bool,
        #[serde(default)]
        video_codec: String,
        #[serde(default = "default_video_dev")]
        video_dev: String,
    },
    StopWebcam {
        device_id: Option<String>,
        host: Option<String>,
        port: Option<u16>,
    },
    WebcamLens {
        device_id: Option<String>,
        host: Option<String>,
        port: Option<u16>,
        lens: String,
    },
    WebcamTorch {
        device_id: Option<String>,
        host: Option<String>,
        port: Option<u16>,
        enabled: bool,
    },
}

fn default_lens() -> String { "back".to_string() }
fn default_cam_w() -> i32 { 1280 }
fn default_cam_h() -> i32 { 720 }
fn default_cam_fps() -> i32 { 30 }
fn default_video_dev() -> String { "/dev/video0".to_string() }

fn default_fps() -> i32 { 60 }
fn default_pressure() -> f32 { 1.0 }

#[derive(Debug, Serialize)]
struct IpcResponse {
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    data: Option<serde_json::Value>,
}

struct AppState {
    cfg_dir: PathBuf,
    identity: Identity,
    mdns: MdnsBrowser,
    discovered: Arc<RwLock<HashMap<String, DiscoveredPeer>>>,
    pinned: Arc<RwLock<HashMap<String, PinnedPeer>>>,
    pool: Arc<PeerPool>,
    webcam: webcam::WebcamManager,
    pair_session: tokio::sync::Mutex<Option<pairing::PairSession>>,
}

/// Poll every discovered phone (or the given host) until one that scanned our QR code pairs.
async fn pair_qr_wait(
    state: &AppState,
    host: Option<String>,
    port: Option<u16>,
) -> Result<serde_json::Value> {
    loop {
        {
            let guard = state.pair_session.lock().await;
            match guard.as_ref() {
                None => anyhow::bail!("No pairing in progress; run `continuity-cli pair` again"),
                Some(s) if s.expired() => anyhow::bail!("The QR code expired; run `continuity-cli pair` again"),
                Some(_) => {}
            }
        }
        let targets: Vec<(String, u16)> = match (&host, port) {
            (Some(h), Some(p)) => vec![(h.clone(), p)],
            _ => {
                // refresh() wipes the discovered list and restarts browsing, so only use it
                // when nothing has been found yet; otherwise keep the live list.
                if state.discovered.read().await.is_empty() {
                    let _ = state.mdns.refresh().await;
                    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
                }
                state
                    .discovered
                    .read()
                    .await
                    .values()
                    .map(|d| (d.ip.clone(), d.quic_port.unwrap_or(d.port)))
                    .collect()
            }
        };
        if targets.is_empty() {
            tracing::debug!("QR pairing: no phones discovered yet");
        }
        for (h, p) in targets {
            if let Some(result) = try_pair_v2(state, &h, p).await? {
                *state.pair_session.lock().await = None;
                return Ok(result);
            }
        }
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    }
}

/// One v2 attempt. `Ok(None)` = not this phone, or not yet (keep polling).
async fn try_pair_v2(state: &AppState, host: &str, port: u16) -> Result<Option<serde_json::Value>> {
    let conn = match tokio::time::timeout(
        std::time::Duration::from_secs(3),
        QuicConnection::connect(host, port, &state.identity, None, None, None),
    )
    .await
    {
        Ok(Ok(c)) => c,
        Ok(Err(e)) => {
            tracing::info!("QR pairing: connect to {host}:{port} failed: {e:#}");
            return Ok(None);
        }
        Err(_) => {
            tracing::info!("QR pairing: connect to {host}:{port} timed out");
            return Ok(None);
        }
    };
    let (proof, session_id) = {
        let guard = state.pair_session.lock().await;
        let Some(session) = guard.as_ref() else { return Ok(None) };
        (
            session.linux_proof(&state.identity.cert_der, &conn.server_cert_der),
            session.id.clone(),
        )
    };
    let resp = match conn
        .request(proto::envelope::Payload::PairRequest(proto::PairRequest {
            client_name: pairing::local_name(),
            version: 2,
            proof,
            session_id,
            ..Default::default()
        }))
        .await
    {
        Ok(r) => r,
        Err(e) => {
            tracing::info!("QR pairing: {host}:{port} did not answer the pair request: {e:#}");
            return Ok(None);
        }
    };
    let Some(proto::envelope::Payload::PairResponse(pr)) = resp.payload else {
        tracing::info!("QR pairing: {host}:{port} sent an unexpected reply");
        return Ok(None);
    };
    if !pr.accepted {
        if pr.retry {
            tracing::info!("QR pairing: {host}:{port} has not scanned the code yet");
            return Ok(None);
        }
        // Keep waiting: the user may still be rescanning. Repeated rejections of the current
        // code mean the proofs do not match (possible interference); the phone stops after 5.
        tracing::warn!("QR pairing: {host}:{port} rejected the current code ({})", pr.reason);
        return Ok(None);
    }
    let valid = {
        let guard = state.pair_session.lock().await;
        guard.as_ref().is_some_and(|s| {
            s.phone_proof_valid(&state.identity.cert_der, &conn.server_cert_der, &pr.proof)
        })
    };
    if !valid {
        anyhow::bail!("The phone at {host} could not prove it scanned our QR code; nothing was paired");
    }
    let info = pr.device_info.context("Missing device_info")?;
    let cert_sha256 = sha256_hex(&conn.server_cert_der);
    {
        let mut guard = state.pinned.write().await;
        guard.insert(
            info.device_id.clone(),
            PinnedPeer {
                device_id: info.device_id.clone(),
                model: info.model.clone(),
                host: host.to_string(),
                port,
                cert_sha256: cert_sha256.clone(),
                cert_der_hex: hex::encode(&conn.server_cert_der),
            },
        );
        save_peers(&state.cfg_dir, &guard)?;
    }
    Ok(Some(serde_json::json!({
        "paired": true,
        "device_id": info.device_id,
        "model": info.model,
        "os_version": info.os_version,
        "api_level": info.api_level,
        "cert_sha256": cert_sha256,
    })))
}

fn default_socket_path() -> PathBuf {
    // Never fall back to world-writable /tmp: the IPC socket controls the paired phone.
    let runtime = std::env::var("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(format!("/run/user/{}", unsafe { libc::getuid() })));
    runtime.join("continuityd.sock")
}

/// Only the user who runs the daemon may talk to it over IPC.
fn ipc_peer_allowed(stream: &UnixStream) -> bool {
    match stream.peer_cred() {
        Ok(cred) => cred.uid() == unsafe { libc::getuid() },
        Err(_) => false,
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "continuityd=info".into()),
        )
        .init();

    rustls::crypto::ring::default_provider()
        .install_default()
        .map_err(|_| anyhow!("Failed to install ring crypto provider"))?;

    let args = Args::parse();
    let cfg_dir = config_dir()?;
    let identity = load_or_create_identity(&cfg_dir)?;
    let pinned = load_peers(&cfg_dir)?;

    info!(
        "Loaded Linux identity (sha256: {})",
        &identity.fingerprint_sha256[..16]
    );

    let discovered = Arc::new(RwLock::new(HashMap::new()));
    let mdns = MdnsBrowser::start(discovered.clone())?;
    let pool = PeerPool::new(identity.clone(), mdns.clone(), discovered.clone());

    let state = Arc::new(AppState {
        cfg_dir,
        identity,
        mdns,
        discovered,
        pinned: Arc::new(RwLock::new(pinned)),
        pool,
        webcam: webcam::WebcamManager::new(),
        pair_session: tokio::sync::Mutex::new(None),
    });

    let clipboard = clipboard::ClipboardSync::new();
    {
        let mut ev_rx = state.pool.subscribe_events();
        let cb = clipboard.clone();
        tokio::spawn(async move {
            loop {
                let env = match ev_rx.recv().await {
                    Ok(env) => env,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                        tracing::warn!("Event loop lagged; dropped {n} phone events");
                        continue;
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                };
                match env.payload {
                    Some(proto::envelope::Payload::ClipboardUpdate(cu)) => {
                        if let Err(e) = cb.apply_remote(cu).await {
                            error!("Failed to apply remote clipboard: {e:#}");
                        }
                    }
                    Some(proto::envelope::Payload::OpenUrlRequest(req)) => {
                        if let Err(e) = handoff::open_url_locally(&req.url).await {
                            error!("Failed to open handed-off URL: {e:#}");
                        }
                    }
                    Some(proto::envelope::Payload::QuickActionRequest(req)) => {
                        if let Err(e) = quick_actions::handle_remote_action(req).await {
                            error!("Failed to execute remote quick action: {e:#}");
                        }
                    }
                    _ => {}
                }
            }
        });
    }
    clipboard.spawn_watcher(state.pool.clone());

    // Keep an active QUIC control/event connection to the paired peer when idle so always-on
    // clipboard sync, URL handoff, and ~/Android FUSE mount work immediately.
    {
        let st = state.clone();
        let rt_handle = tokio::runtime::Handle::current();
        tokio::spawn(async move {
            let mut fs_mount: Option<remote_fs::RemoteFsMount> = None;
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                if st.pool.active_quic().await.is_some() {
                    if fs_mount.is_none() {
                        match remote_fs::RemoteFsMount::mount(st.pool.clone(), rt_handle.clone()) {
                            Ok(m) => fs_mount = Some(m),
                            Err(e) => tracing::warn!("Failed to mount ~/Phone FUSE: {e:#}"),
                        }
                    }
                    continue;
                }
                if fs_mount.is_some() {
                    fs_mount = None;
                }
                if let Ok((h, p, cert)) = resolve_target(&st, None, None, None).await {
                    let _ = st
                        .pool
                        .request(
                            &h,
                            p,
                            cert,
                            proto::envelope::Payload::DeviceStatusRequest(
                                proto::DeviceStatusRequest {},
                            ),
                        )
                        .await;
                }
            }
        });
    }

    let sock_path = args.socket.unwrap_or_else(default_socket_path);
    if sock_path.exists() {
        let _ = std::fs::remove_file(&sock_path);
    }
    let listener = UnixListener::bind(&sock_path)
        .with_context(|| format!("Failed to bind {}", sock_path.display()))?;
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&sock_path, std::fs::Permissions::from_mode(0o600))
            .with_context(|| format!("Failed to restrict {}", sock_path.display()))?;
    }
    info!("Listening on IPC socket {}", sock_path.display());

    loop {
        let (stream, _) = listener.accept().await?;
        if !ipc_peer_allowed(&stream) {
            tracing::warn!("Rejected IPC connection from another user");
            continue;
        }
        let state = state.clone();
        tokio::spawn(async move {
            if let Err(e) = handle_ipc(stream, state).await {
                error!("IPC error: {e:#}");
            }
        });
    }
}

async fn handle_ipc(stream: UnixStream, state: Arc<AppState>) -> Result<()> {
    let (reader, mut writer) = stream.into_split();
    let mut lines = BufReader::new(reader).lines();

    while let Some(line) = lines.next_line().await? {
        if line.trim().is_empty() {
            continue;
        }
        let resp = match serde_json::from_str::<IpcRequest>(&line) {
            Ok(req) => match dispatch(req, &state).await {
                Ok(data) => IpcResponse {
                    ok: true,
                    error: None,
                    data: Some(data),
                },
                Err(e) => IpcResponse {
                    ok: false,
                    error: Some(format!("{e:#}")),
                    data: None,
                },
            },
            Err(e) => IpcResponse {
                ok: false,
                error: Some(format!("Invalid request: {e}")),
                data: None,
            },
        };

        let out = serde_json::to_string(&resp)? + "\n";
        writer.write_all(out.as_bytes()).await?;
    }
    Ok(())
}

async fn resolve_target(
    state: &AppState,
    device_id: Option<String>,
    host: Option<String>,
    port: Option<u16>,
) -> Result<(String, u16, Vec<u8>)> {
    let pinned_guard = state.pinned.read().await;
    let peer = if let Some(id) = device_id {
        pinned_guard
            .get(&id)
            .cloned()
            .with_context(|| format!("Device {id} is not paired"))?
    } else if pinned_guard.len() == 1 {
        pinned_guard.values().next().unwrap().clone()
    } else if pinned_guard.is_empty() {
        anyhow::bail!("No paired devices found. Run `continuity-cli pair` first.");
    } else {
        anyhow::bail!("Multiple paired devices found; specify --device-id");
    };

    let discovered_guard = state.discovered.read().await;
    let (resolved_host, resolved_port) = if let (Some(h), Some(p)) = (host, port) {
        (h, p)
    } else if let Some(d) = discovered_guard.get(&peer.device_id) {
        (d.ip.clone(), d.port)
    } else {
        (peer.host.clone(), peer.port)
    };

    let cert_der = hex::decode(&peer.cert_der_hex)?;
    Ok((resolved_host, resolved_port, cert_der))
}

async fn dispatch(req: IpcRequest, state: &AppState) -> Result<serde_json::Value> {
    match req {
        IpcRequest::Discover => {
            if state.discovered.read().await.is_empty() {
                let _ = state.mdns.refresh().await;
                tokio::time::sleep(std::time::Duration::from_millis(600)).await;
            }
            let discovered = state.discovered.read().await;
            let pinned = state.pinned.read().await;
            let list: Vec<serde_json::Value> = discovered
                .values()
                .map(|p| {
                    serde_json::json!({
                        "device_id": p.device_id,
                        "name": p.name,
                        "ip": p.ip,
                        "port": p.port,
                        "fp_prefix": p.fp_prefix,
                        "paired": pinned.contains_key(&p.device_id),
                    })
                })
                .collect();
            Ok(serde_json::json!({ "peers": list }))
        }
        IpcRequest::PairQrStart => {
            let session = pairing::PairSession::new()?;
            let name = pairing::local_name();
            let uri = session.qr_uri(&state.identity, &name);
            let expires_in = session.remaining().as_secs();
            *state.pair_session.lock().await = Some(session);
            Ok(serde_json::json!({
                "uri": uri,
                "name": name,
                "expires_in": expires_in,
                "fingerprint": state.identity.fingerprint_sha256,
            }))
        }
        IpcRequest::PairQrWait { host, port } => pair_qr_wait(state, host, port).await,
        IpcRequest::Pair {
            host,
            port,
            pin,
            fp,
        } => {
            if host.is_none() && state.discovered.read().await.is_empty() {
                let _ = state.mdns.refresh().await;
                tokio::time::sleep(std::time::Duration::from_millis(600)).await;
            }
            // The fingerprint must come from the user reading the phone's screen. The `fp`
            // TXT record in mDNS is set by whoever answers, so it is only used to pick a target.
            let expected_fp = certs::normalize_pairing_fp(fp.as_deref().unwrap_or_default())
                .context("Pairing needs --fp: copy the TLS fingerprint from the phone's dashboard")?;
            let (target_host, target_port) = match (host, port) {
                (Some(h), Some(p)) => (h, p),
                _ => {
                    let discovered = state.discovered.read().await;
                    let first = discovered
                        .values()
                        .find(|d| {
                            d.fp_prefix.is_empty()
                                || expected_fp.starts_with(&d.fp_prefix.to_lowercase())
                                || d.fp_prefix.to_lowercase().starts_with(&expected_fp)
                        })
                        .context("No mDNS device matches that fingerprint; pass --host and --port")?;
                    (first.ip.clone(), first.port)
                }
            };
            let expected_fp = Some(expected_fp);

            let conn = QuicConnection::connect(
                &target_host,
                target_port,
                &state.identity,
                None,
                expected_fp,
                None,
            )
            .await?;

            let client_name = std::env::var("HOSTNAME").unwrap_or_else(|_| "linux-host".into());
            let resp = conn
                .request(proto::envelope::Payload::PairRequest(proto::PairRequest {
                    client_name,
                    pin,
                    client_cert_der: state.identity.cert_der.clone(),
                    version: 1,
                    ..Default::default()
                }))
                .await?;

            let Some(proto::envelope::Payload::PairResponse(pair_resp)) = resp.payload else {
                anyhow::bail!("Unexpected response to PairRequest");
            };
            if !pair_resp.accepted {
                anyhow::bail!("Pairing rejected: {}", pair_resp.reason);
            }
            let info = pair_resp.device_info.context("Missing device_info")?;
            let cert_sha256 = sha256_hex(&conn.server_cert_der);
            let pinned_peer = PinnedPeer {
                device_id: info.device_id.clone(),
                model: info.model.clone(),
                host: target_host,
                port: target_port,
                cert_sha256: cert_sha256.clone(),
                cert_der_hex: hex::encode(&conn.server_cert_der),
            };
            {
                let mut guard = state.pinned.write().await;
                guard.insert(info.device_id.clone(), pinned_peer);
                save_peers(&state.cfg_dir, &guard)?;
            }

            Ok(serde_json::json!({
                "paired": true,
                "device_id": info.device_id,
                "model": info.model,
                "os_version": info.os_version,
                "api_level": info.api_level,
                "cert_sha256": cert_sha256,
            }))
        }
        IpcRequest::Capabilities {
            device_id,
            host,
            port,
        } => {
            let (h, p, cert_der) = resolve_target(state, device_id, host, port).await?;
            let resp = send_control_request(
                state,
                &h,
                p,
                cert_der,
                proto::envelope::Payload::CapabilitiesRequest(proto::CapabilitiesRequest {}),
            )
            .await?;
            let Some(proto::envelope::Payload::CapabilitiesResponse(cap)) = resp.payload else {
                anyhow::bail!("Unexpected response to CapabilitiesRequest");
            };
            let info = cap.device_info.unwrap_or_default();
            Ok(serde_json::json!({
                "device_id": info.device_id,
                "model": info.model,
                "vdm_available": cap.vdm_available,
                "app_streaming_role_held": cap.app_streaming_role_held,
                "notification_access_granted": cap.notification_access_granted,
                "supported_video_codecs": cap.supported_video_codecs,
                "screen_width": cap.screen_width,
                "screen_height": cap.screen_height,
                "screen_dpi": cap.screen_dpi,
            }))
        }
        IpcRequest::Status {
            device_id,
            host,
            port,
        } => {
            let (h, p, cert_der) = resolve_target(state, device_id, host, port).await?;
            let resp = send_control_request(
                state,
                &h,
                p,
                cert_der,
                proto::envelope::Payload::DeviceStatusRequest(proto::DeviceStatusRequest {}),
            )
            .await?;
            let Some(proto::envelope::Payload::DeviceStatusResponse(st)) = resp.payload else {
                anyhow::bail!("Unexpected response to DeviceStatusRequest");
            };
            let info = st.device_info.unwrap_or_default();
            Ok(serde_json::json!({
                "device_id": info.device_id,
                "model": info.model,
                "os_version": info.os_version,
                "api_level": info.api_level,
                "battery_percent": st.battery_percent,
                "is_charging": st.is_charging,
                "charge_source": st.charge_source,
                "screen_on": st.screen_on,
                "timestamp_ms": st.timestamp_ms,
                "wifi_ssid": st.wifi_ssid,
                "wifi_rssi_dbm": st.wifi_rssi_dbm,
                "media_title": st.media_title,
                "media_artist": st.media_artist,
                "media_playing": st.media_playing,
                "media_volume": st.media_volume,
                "media_volume_max": st.media_volume_max,
                "find_phone_active": st.find_phone_active,
            }))
        }
        IpcRequest::Apps {
            device_id,
            host,
            port,
            include_system,
        } => {
            let (h, p, cert_der) = resolve_target(state, device_id, host, port).await?;
            let resp = send_control_request(
                state,
                &h,
                p,
                cert_der,
                proto::envelope::Payload::AppListRequest(proto::AppListRequest {
                    include_system_apps: include_system,
                }),
            )
            .await?;
            let Some(proto::envelope::Payload::AppListResponse(apps)) = resp.payload else {
                anyhow::bail!("Unexpected response to AppListRequest");
            };
            let items: Vec<serde_json::Value> = apps
                .apps
                .into_iter()
                .map(|a| {
                    serde_json::json!({
                        "package_name": a.package_name,
                        "label": a.label,
                        "is_system": a.is_system,
                    })
                })
                .collect();
            Ok(serde_json::json!({ "count": items.len(), "apps": items }))
        }
        IpcRequest::StartApp {
            device_id,
            host,
            port,
            package_name,
            width,
            height,
            dpi,
            fps,
            video_codec,
        } => {
            let (h, p, cert_der) = resolve_target(state, device_id, host, port).await?;
            let target_cert = cert_der.clone();
            let resp = send_control_request(
                state,
                &h,
                p,
                cert_der,
                proto::envelope::Payload::StartAppRequest(proto::StartAppRequest {
                    package_name,
                    width,
                    height,
                    dpi,
                    fps,
                    video_codec,
                }),
            )
            .await?;
            let Some(proto::envelope::Payload::StartAppResponse(sr)) = resp.payload else {
                anyhow::bail!("Unexpected response to StartAppRequest");
            };
            if !sr.ok {
                anyhow::bail!("StartApp failed: {}", sr.error);
            }
            let (v_sock, a_sock) = if let Some(q) = state.pool.active_quic_for(&target_cert).await {
                q.bridge_media_unix(sr.display_id, sr.audio_port > 0, &sr.stream_token)
                    .await?
            } else {
                anyhow::bail!("No active QUIC connection for media bridge");
            };
            Ok(serde_json::json!({
                "ok": true,
                "host": "unix",
                "display_id": sr.display_id,
                "stream_port": if v_sock.is_empty() { 0 } else { 1 },
                "video_sock": v_sock,
                "negotiated_codec": sr.negotiated_codec,
                "audio_port": if a_sock.is_empty() { 0 } else { 1 },
                "audio_sock": a_sock,
                "negotiated_audio_codec": sr.negotiated_audio_codec,
                "stream_token": sr.stream_token,
            }))
        }
        IpcRequest::StopApp {
            device_id,
            host,
            port,
            display_id,
        } => {
            let (h, p, cert_der) = resolve_target(state, device_id, host, port).await?;
            let resp = send_control_request(
                state,
                &h,
                p,
                cert_der,
                proto::envelope::Payload::StopAppRequest(proto::StopAppRequest { display_id }),
            )
            .await?;
            let Some(proto::envelope::Payload::StopAppResponse(sr)) = resp.payload else {
                anyhow::bail!("Unexpected response to StopAppRequest");
            };
            Ok(serde_json::json!({ "ok": sr.ok }))
        }
        IpcRequest::ResizeApp {
            device_id,
            host,
            port,
            display_id,
            width,
            height,
            dpi,
        } => {
            let (h, p, cert_der) = resolve_target(state, device_id, host, port).await?;
            let resp = send_control_request(
                state,
                &h,
                p,
                cert_der,
                proto::envelope::Payload::ResizeAppRequest(proto::ResizeAppRequest {
                    display_id,
                    width,
                    height,
                    dpi,
                }),
            )
            .await?;
            let Some(proto::envelope::Payload::ResizeAppResponse(rr)) = resp.payload else {
                anyhow::bail!("Unexpected response to ResizeAppRequest");
            };
            if !rr.ok {
                anyhow::bail!("ResizeApp failed: {}", rr.error);
            }
            Ok(serde_json::json!({ "ok": true, "display_id": rr.display_id }))
        }
        IpcRequest::Touch {
            device_id,
            host,
            port,
            display_id,
            pointer_id,
            action,
            x,
            y,
            pressure,
        } => {
            let act = match action.as_str() {
                "down" => proto::TouchAction::Down as i32,
                "move" => proto::TouchAction::Move as i32,
                "up" => proto::TouchAction::Up as i32,
                "cancel" => proto::TouchAction::Cancel as i32,
                _ => anyhow::bail!("Invalid touch action: {action}"),
            };
            let (h, p, cert_der) = resolve_target(state, device_id, host, port).await?;
            let payload = proto::envelope::Payload::TouchEvent(proto::TouchEvent {
                display_id,
                pointer_id,
                action: act,
                x,
                y,
                pressure,
            });
            send_input_event(state, &h, p, cert_der, payload).await?;
            Ok(serde_json::json!({ "ok": true }))
        }
        IpcRequest::Key {
            device_id,
            host,
            port,
            display_id,
            key_code,
            down,
        } => {
            let (h, p, cert_der) = resolve_target(state, device_id, host, port).await?;
            let payload = proto::envelope::Payload::KeyEvent(proto::KeyEvent {
                display_id,
                key_code,
                down,
            });
            send_input_event(state, &h, p, cert_der, payload).await?;
            Ok(serde_json::json!({ "ok": true }))
        }
        IpcRequest::Scroll {
            device_id,
            host,
            port,
            display_id,
            x_axis,
            y_axis,
        } => {
            let (h, p, cert_der) = resolve_target(state, device_id, host, port).await?;
            let payload = proto::envelope::Payload::ScrollEvent(proto::ScrollEvent {
                display_id,
                x_axis,
                y_axis,
            });
            send_input_event(state, &h, p, cert_der, payload).await?;
            Ok(serde_json::json!({ "ok": true }))
        }
        IpcRequest::MouseMove {
            device_id,
            host,
            port,
            display_id,
            dx,
            dy,
        } => {
            let (h, p, cert_der) = resolve_target(state, device_id, host, port).await?;
            let payload = proto::envelope::Payload::MouseMoveEvent(proto::MouseMoveEvent {
                display_id,
                dx,
                dy,
            });
            send_input_event(state, &h, p, cert_der, payload).await?;
            Ok(serde_json::json!({ "ok": true }))
        }
        IpcRequest::MouseButton {
            device_id,
            host,
            port,
            display_id,
            button_code,
            down,
        } => {
            let (h, p, cert_der) = resolve_target(state, device_id, host, port).await?;
            let payload = proto::envelope::Payload::MouseButtonEvent(proto::MouseButtonEvent {
                display_id,
                button_code,
                down,
            });
            send_input_event(state, &h, p, cert_der, payload).await?;
            Ok(serde_json::json!({ "ok": true }))
        }
        IpcRequest::FocusDisplay {
            device_id,
            host,
            port,
            display_id,
        } => {
            let (h, p, cert_der) = resolve_target(state, device_id, host, port).await?;
            let payload = proto::envelope::Payload::FocusDisplayEvent(proto::FocusDisplayEvent {
                display_id,
            });
            send_input_event(state, &h, p, cert_der, payload).await?;
            Ok(serde_json::json!({ "ok": true }))
        }
        IpcRequest::OpenUrl {
            device_id,
            host,
            port,
            url,
        } => {
            if !handoff::is_valid_http_url(&url) {
                anyhow::bail!("Invalid http/https URL: {url}");
            }
            let (h, p, cert_der) = resolve_target(state, device_id, host, port).await?;
            let payload = proto::envelope::Payload::OpenUrlRequest(proto::OpenUrlRequest {
                url: url.trim().to_string(),
            });
            send_control_request(state, &h, p, cert_der, payload).await?;
            Ok(serde_json::json!({ "ok": true, "url": url.trim() }))
        }
        IpcRequest::SendClipboard {
            device_id,
            host,
            port,
            text,
        } => {
            let (h, p, cert_der) = resolve_target(state, device_id, host, port).await?;
            let ts = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0);
            let payload = proto::envelope::Payload::ClipboardUpdate(proto::ClipboardUpdate {
                text,
                timestamp_ms: ts,
                mime_type: "text/plain".to_string(),
                data: Vec::new(),
                html_text: String::new(),
            });
            send_control_request(state, &h, p, cert_der, payload).await?;
            Ok(serde_json::json!({ "ok": true, "timestamp_ms": ts }))
        }
        IpcRequest::SendFile {
            device_id,
            host,
            port,
            path,
        } => {
            let (h, p, cert_der) = resolve_target(state, device_id, host, port).await?;
            let ack = state
                .pool
                .send_file(&h, p, cert_der, std::path::Path::new(&path))
                .await?;
            Ok(serde_json::json!({
                "ok": ack.ok,
                "transfer_id": ack.transfer_id,
                "saved_path": ack.saved_path,
            }))
        }
        IpcRequest::QuickAction {
            device_id,
            host,
            port,
            action,
            value,
        } => {
            let action_enum = quick_actions::parse_action_name(&action)
                .ok_or_else(|| anyhow!("Unknown quick action: {action}"))?;
            let (h, p, cert_der) = resolve_target(state, device_id, host, port).await?;
            let payload = proto::envelope::Payload::QuickActionRequest(proto::QuickActionRequest {
                action: action_enum as i32,
                value,
            });
            let resp = send_control_request(state, &h, p, cert_der, payload).await?;
            let Some(proto::envelope::Payload::QuickActionResponse(qa)) = resp.payload else {
                anyhow::bail!("Unexpected response to QuickActionRequest");
            };
            Ok(serde_json::json!({
                "ok": qa.ok,
                "message": qa.message,
            }))
        }
        IpcRequest::StartWebcam {
            device_id,
            host,
            port,
            lens,
            width,
            height,
            fps,
            enable_mic,
            video_codec,
            video_dev,
        } => {
            let (h, p, cert_der) = resolve_target(state, device_id, host, port).await?;
            if state.pool.active_quic_for(&cert_der).await.is_none() {
                let _ = send_control_request(
                    state,
                    &h,
                    p,
                    cert_der.clone(),
                    proto::envelope::Payload::DeviceStatusRequest(proto::DeviceStatusRequest {}),
                )
                .await?;
            }
            let quic = state
                .pool
                .active_quic_for(&cert_der)
                .await
                .ok_or_else(|| anyhow!("No active QUIC connection to that phone"))?;
            let lens_enum = if lens.eq_ignore_ascii_case("front") {
                proto::CameraLens::Front
            } else {
                proto::CameraLens::Back
            };
            let res = state
                .webcam
                .start(quic, lens_enum, width, height, fps, enable_mic, video_codec, &video_dev)
                .await?;
            Ok(serde_json::json!({
                "ok": res.ok,
                "width": res.width,
                "height": res.height,
                "fps": res.fps,
                "mic_enabled": res.mic_enabled,
                "video_codec": res.video_codec,
                "video_dev": video_dev,
            }))
        }
        IpcRequest::StopWebcam {
            device_id: _,
            host: _,
            port: _,
        } => {
            let quic = state.pool.active_quic().await;
            state.webcam.stop(quic.as_ref()).await?;
            Ok(serde_json::json!({ "ok": true }))
        }
        IpcRequest::WebcamLens {
            device_id,
            host,
            port,
            lens,
        } => {
            let (h, p, cert_der) = resolve_target(state, device_id, host, port).await?;
            let lens_enum = if lens.eq_ignore_ascii_case("front") {
                proto::CameraLens::Front
            } else {
                proto::CameraLens::Back
            };
            let resp = send_control_request(
                state,
                &h,
                p,
                cert_der,
                proto::envelope::Payload::SwitchCameraLensRequest(
                    proto::SwitchCameraLensRequest {
                        lens: lens_enum as i32,
                    },
                ),
            )
            .await?;
            let Some(proto::envelope::Payload::WebcamActionResponse(wa)) = resp.payload else {
                anyhow::bail!("Unexpected response to SwitchCameraLensRequest");
            };
            Ok(serde_json::json!({ "ok": wa.ok, "error": wa.error }))
        }
        IpcRequest::WebcamTorch {
            device_id,
            host,
            port,
            enabled,
        } => {
            let (h, p, cert_der) = resolve_target(state, device_id, host, port).await?;
            let resp = send_control_request(
                state,
                &h,
                p,
                cert_der,
                proto::envelope::Payload::SetTorchRequest(proto::SetTorchRequest { enabled }),
            )
            .await?;
            let Some(proto::envelope::Payload::WebcamActionResponse(wa)) = resp.payload else {
                anyhow::bail!("Unexpected response to SetTorchRequest");
            };
            Ok(serde_json::json!({ "ok": wa.ok, "error": wa.error }))
        }
    }
}

async fn send_control_request(
    state: &AppState,
    host: &str,
    port: u16,
    cert_der: Vec<u8>,
    payload: proto::envelope::Payload,
) -> Result<proto::Envelope> {
    state.pool.request(host, port, cert_der, payload).await
}

async fn send_input_event(
    state: &AppState,
    host: &str,
    port: u16,
    cert_der: Vec<u8>,
    payload: proto::envelope::Payload,
) -> Result<()> {
    state.pool.send_input(host, port, cert_der, payload).await
}
