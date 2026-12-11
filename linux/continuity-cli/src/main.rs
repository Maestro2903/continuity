use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use serde::Deserialize;
use std::path::PathBuf;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

#[derive(Parser, Debug)]
#[command(name = "continuity-cli", about = "CLI for ProjectContinuity daemon")]
struct Cli {
    #[arg(long)]
    socket: Option<PathBuf>,
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// List Android devices discovered via mDNS
    Discover,
    /// Pair with a phone: shows a QR code to scan in the Continuity app.
    /// Legacy: --pin and --fp pair with the PIN and fingerprint shown on the phone instead.
    Pair {
        #[arg(long, requires = "fp")]
        pin: Option<String>,
        #[arg(long)]
        host: Option<String>,
        #[arg(long)]
        port: Option<u16>,
        /// TLS fingerprint from the phone's dashboard (at least the first 16 hex characters)
        #[arg(long, requires = "pin")]
        fp: Option<String>,
    },
    /// Query paired device capabilities
    Capabilities {
        #[arg(long)]
        device_id: Option<String>,
        #[arg(long)]
        host: Option<String>,
        #[arg(long)]
        port: Option<u16>,
    },
    /// Query paired device battery & status
    Status {
        #[arg(long)]
        device_id: Option<String>,
        #[arg(long)]
        host: Option<String>,
        #[arg(long)]
        port: Option<u16>,
    },
    /// List launchable apps on the paired Android device
    Apps {
        #[arg(long)]
        device_id: Option<String>,
        #[arg(long)]
        host: Option<String>,
        #[arg(long)]
        port: Option<u16>,
        #[arg(long, default_value_t = false)]
        include_system: bool,
    },
    /// Launch and stream an Android app in a native Linux window
    Cast {
        package_name: String,
        #[arg(long)]
        device_id: Option<String>,
        #[arg(long)]
        host: Option<String>,
        #[arg(long)]
        port: Option<u16>,
        #[arg(long, default_value_t = 0)]
        width: i32,
        #[arg(long, default_value_t = 0)]
        height: i32,
        #[arg(long, default_value_t = 0)]
        dpi: i32,
        #[arg(long, default_value_t = 60)]
        fps: i32,
        /// Start the stream without launching the GUI viewer window
        #[arg(long, default_value_t = false)]
        headless: bool,
    },
    /// Stop an active App Cast session by display_id
    StopCast {
        display_id: i32,
        #[arg(long)]
        device_id: Option<String>,
        #[arg(long)]
        host: Option<String>,
        #[arg(long)]
        port: Option<u16>,
    },
    /// Open an http/https URL on the paired Android device
    OpenUrl {
        url: String,
        #[arg(long)]
        device_id: Option<String>,
        #[arg(long)]
        host: Option<String>,
        #[arg(long)]
        port: Option<u16>,
    },
    /// Push text to the paired Android device clipboard
    Clip {
        text: String,
        #[arg(long)]
        device_id: Option<String>,
        #[arg(long)]
        host: Option<String>,
        #[arg(long)]
        port: Option<u16>,
    },
    /// Send a local file to the paired Android device (Downloads/Continuity)
    SendFile {
        path: String,
        #[arg(long)]
        device_id: Option<String>,
        #[arg(long)]
        host: Option<String>,
        #[arg(long)]
        port: Option<u16>,
    },
    /// Ring your paired Android phone to help locate it
    FindPhone {
        #[arg(long, default_value_t = false)]
        stop: bool,
        #[arg(long)]
        device_id: Option<String>,
        #[arg(long)]
        host: Option<String>,
        #[arg(long)]
        port: Option<u16>,
    },
    /// Trigger a quick action on the paired Android phone (play-pause, next, prev, vol-up, vol-down, mute, vol-set)
    Action {
        action: String,
        #[arg(long, default_value_t = 0)]
        value: i32,
        #[arg(long)]
        device_id: Option<String>,
        #[arg(long)]
        host: Option<String>,
        #[arg(long)]
        port: Option<u16>,
    },
    /// Stream the paired Android phone camera/mic as a Linux webcam (/dev/video0)
    Webcam {
        #[command(subcommand)]
        sub: WebcamCommands,
    },
}

#[derive(Subcommand, Debug)]
enum WebcamCommands {
    /// Start phone camera (and optional mic) stream to /dev/video0
    Start {
        #[arg(long, default_value = "back")]
        lens: String,
        #[arg(long, default_value_t = 1280)]
        width: i32,
        #[arg(long, default_value_t = 720)]
        height: i32,
        #[arg(long, default_value_t = 30)]
        fps: i32,
        #[arg(long, default_value_t = false)]
        mic: bool,
        #[arg(long, default_value = "h264")]
        codec: String,
        #[arg(long, default_value = "/dev/video0")]
        video_dev: String,
        #[arg(long)]
        device_id: Option<String>,
        #[arg(long)]
        host: Option<String>,
        #[arg(long)]
        port: Option<u16>,
    },
    /// Stop active phone webcam stream
    Stop {
        #[arg(long)]
        device_id: Option<String>,
        #[arg(long)]
        host: Option<String>,
        #[arg(long)]
        port: Option<u16>,
    },
    /// Switch active webcam lens (back or front)
    Lens {
        lens: String,
        #[arg(long)]
        device_id: Option<String>,
        #[arg(long)]
        host: Option<String>,
        #[arg(long)]
        port: Option<u16>,
    },
    /// Toggle back camera torch/flashlight (on or off)
    Torch {
        state: String,
        #[arg(long)]
        device_id: Option<String>,
        #[arg(long)]
        host: Option<String>,
        #[arg(long)]
        port: Option<u16>,
    },
}

#[derive(Debug, Deserialize)]
struct IpcResponse {
    ok: bool,
    error: Option<String>,
    data: Option<serde_json::Value>,
}

fn default_socket_path() -> PathBuf {
    // Must match continuityd: $XDG_RUNTIME_DIR, else /run/user/<uid>. Never /tmp.
    let runtime = std::env::var("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(|_| {
        use std::os::unix::fs::MetadataExt;
        let uid = std::fs::metadata("/proc/self").map(|m| m.uid()).unwrap_or(0);
        PathBuf::from(format!("/run/user/{uid}"))
    });
    runtime.join("continuityd.sock")
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let sock_path = cli.socket.unwrap_or_else(default_socket_path);

    match cli.command {
        Commands::Pair {
            pin: None,
            host,
            port,
            ..
        } => pair_with_qr(&sock_path, host, port).await,
        Commands::Cast {
            package_name,
            device_id,
            host,
            port,
            width,
            height,
            dpi,
            fps,
            headless,
        } => {
            if headless {
                let resp = ipc_call(
                    &sock_path,
                    serde_json::json!({
                        "cmd": "start_app",
                        "device_id": device_id,
                        "host": host,
                        "port": port,
                        "package_name": package_name,
                        "width": width,
                        "height": height,
                        "dpi": dpi,
                        "fps": fps,
                    }),
                )
                .await?;
                println!("{}", serde_json::to_string_pretty(&resp)?);
                return Ok(());
            }

            let caps = ipc_call(
                &sock_path,
                serde_json::json!({
                    "cmd": "capabilities",
                    "device_id": device_id,
                    "host": host,
                    "port": port,
                }),
            )
            .await?;

            let phone_w = caps["screen_width"].as_i64().unwrap_or(1080) as i32;
            let phone_h = caps["screen_height"].as_i64().unwrap_or(2400) as i32;
            let phone_dpi = caps["screen_dpi"].as_i64().unwrap_or(440) as i32;
            let supported_codecs = caps["supported_video_codecs"]
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str())
                        .collect::<Vec<_>>()
                        .join(",")
                })
                .unwrap_or_default();

            let viewer_bin = std::env::current_exe()?
                .parent()
                .context("No parent dir")?
                .join("continuity-viewer");

            let mut cmd = tokio::process::Command::new(viewer_bin);
            cmd.args([
                "--package",
                &package_name,
                "--phone-w",
                &phone_w.to_string(),
                "--phone-h",
                &phone_h.to_string(),
                "--phone-dpi",
                &phone_dpi.to_string(),
                "--supported-codecs",
                &supported_codecs,
                "--width",
                &width.to_string(),
                "--height",
                &height.to_string(),
                "--dpi",
                &dpi.to_string(),
                "--fps",
                &fps.to_string(),
                "--socket",
                &sock_path.to_string_lossy(),
            ]);
            if let Some(ref did) = device_id {
                cmd.args(["--device-id", did]);
            }
            if let Some(ref h) = host {
                cmd.args(["--host", h]);
            }
            if let Some(p) = port {
                cmd.args(["--port", &p.to_string()]);
            }

            let mut child = cmd.spawn().context("Failed to launch continuity-viewer")?;

            tokio::select! {
                _ = child.wait() => {}
                _ = tokio::signal::ctrl_c() => {
                    let _ = tokio::time::timeout(
                        std::time::Duration::from_millis(1500),
                        child.wait(),
                    ).await;
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                }
            }
            return Ok(());
        }
        other => {
            let payload = match other {
                Commands::Discover => serde_json::json!({ "cmd": "discover" }),
                Commands::Pair { pin, host, port, fp } => serde_json::json!({
                    "cmd": "pair",
                    "pin": pin,
                    "host": host,
                    "port": port,
                    "fp": fp,
                }),
                Commands::Capabilities { device_id, host, port } => serde_json::json!({
                    "cmd": "capabilities",
                    "device_id": device_id,
                    "host": host,
                    "port": port,
                }),
                Commands::Status { device_id, host, port } => serde_json::json!({
                    "cmd": "status",
                    "device_id": device_id,
                    "host": host,
                    "port": port,
                }),
                Commands::Apps { device_id, host, port, include_system } => serde_json::json!({
                    "cmd": "apps",
                    "device_id": device_id,
                    "host": host,
                    "port": port,
                    "include_system": include_system,
                }),
                Commands::StopCast { display_id, device_id, host, port } => serde_json::json!({
                    "cmd": "stop_app",
                    "display_id": display_id,
                    "device_id": device_id,
                    "host": host,
                    "port": port,
                }),
                Commands::OpenUrl { url, device_id, host, port } => serde_json::json!({
                    "cmd": "open_url",
                    "url": url,
                    "device_id": device_id,
                    "host": host,
                    "port": port,
                }),
                Commands::Clip { text, device_id, host, port } => serde_json::json!({
                    "cmd": "send_clipboard",
                    "text": text,
                    "device_id": device_id,
                    "host": host,
                    "port": port,
                }),
                Commands::SendFile { path, device_id, host, port } => {
                    let abs = std::fs::canonicalize(&path).unwrap_or_else(|_| std::path::PathBuf::from(&path));
                    serde_json::json!({
                        "cmd": "send_file",
                        "path": abs.to_string_lossy(),
                        "device_id": device_id,
                        "host": host,
                        "port": port,
                    })
                }
                Commands::FindPhone { stop, device_id, host, port } => serde_json::json!({
                    "cmd": "quick_action",
                    "action": if stop { "find-stop" } else { "find-start" },
                    "value": 0,
                    "device_id": device_id,
                    "host": host,
                    "port": port,
                }),
                Commands::Action { action, value, device_id, host, port } => serde_json::json!({
                    "cmd": "quick_action",
                    "action": action,
                    "value": value,
                    "device_id": device_id,
                    "host": host,
                    "port": port,
                }),
                Commands::Webcam { sub } => match sub {
                    WebcamCommands::Start {
                        lens,
                        width,
                        height,
                        fps,
                        mic,
                        codec,
                        video_dev,
                        device_id,
                        host,
                        port,
                    } => serde_json::json!({
                        "cmd": "start_webcam",
                        "lens": lens,
                        "width": width,
                        "height": height,
                        "fps": fps,
                        "enable_mic": mic,
                        "video_codec": codec,
                        "video_dev": video_dev,
                        "device_id": device_id,
                        "host": host,
                        "port": port,
                    }),
                    WebcamCommands::Stop { device_id, host, port } => serde_json::json!({
                        "cmd": "stop_webcam",
                        "device_id": device_id,
                        "host": host,
                        "port": port,
                    }),
                    WebcamCommands::Lens { lens, device_id, host, port } => serde_json::json!({
                        "cmd": "webcam_lens",
                        "lens": lens,
                        "device_id": device_id,
                        "host": host,
                        "port": port,
                    }),
                    WebcamCommands::Torch { state, device_id, host, port } => serde_json::json!({
                        "cmd": "webcam_torch",
                        "enabled": matches!(state.to_ascii_lowercase().as_str(), "on" | "true" | "1"),
                        "device_id": device_id,
                        "host": host,
                        "port": port,
                    }),
                },
                Commands::Cast { .. } => unreachable!(),
            };
            let data = ipc_call(&sock_path, payload).await?;
            println!("{}", serde_json::to_string_pretty(&data)?);
            Ok(())
        }
    }
}

async fn ipc_call(sock_path: &PathBuf, payload: serde_json::Value) -> Result<serde_json::Value> {
    let stream = UnixStream::connect(sock_path)
        .await
        .with_context(|| format!("Failed to connect to continuityd at {}", sock_path.display()))?;
    let (reader, mut writer) = stream.into_split();

    let msg = serde_json::to_string(&payload)? + "\n";
    writer.write_all(msg.as_bytes()).await?;
    writer.flush().await?;

    let mut lines = BufReader::new(reader).lines();
    let line = lines
        .next_line()
        .await?
        .context("continuityd closed connection without responding")?;
    let resp: IpcResponse = serde_json::from_str(&line)?;
    if !resp.ok {
        bail!("{}", resp.error.unwrap_or_else(|| "Unknown error".into()));
    }
    Ok(resp.data.unwrap_or(serde_json::Value::Null))
}

async fn pair_with_qr(sock_path: &PathBuf, host: Option<String>, port: Option<u16>) -> Result<()> {
    let start = ipc_call(sock_path, serde_json::json!({ "cmd": "pair_qr_start" })).await?;
    let uri = start["uri"].as_str().context("continuityd returned no pairing URI")?;
    let code = qrcode::QrCode::new(uri.as_bytes()).context("Failed to build QR code")?;
    let art = code
        .render::<qrcode::render::unicode::Dense1x2>()
        .dark_color(qrcode::render::unicode::Dense1x2::Light)
        .light_color(qrcode::render::unicode::Dense1x2::Dark)
        .quiet_zone(true)
        .build();
    println!("{art}");
    println!(
        "On your phone: Continuity app > Pair a computer, then scan this code.\nThis computer: {}  (code expires in {} s)\nWaiting for the phone...",
        start["name"].as_str().unwrap_or("?"),
        start["expires_in"].as_u64().unwrap_or(300)
    );
    let done = ipc_call(
        sock_path,
        serde_json::json!({ "cmd": "pair_qr_wait", "host": host, "port": port }),
    )
    .await?;
    println!(
        "Paired with {} (Android {}). Phone certificate sha256 {}",
        done["model"].as_str().unwrap_or("phone"),
        done["os_version"].as_str().unwrap_or("?"),
        done["cert_sha256"].as_str().unwrap_or("?")
    );
    Ok(())
}
