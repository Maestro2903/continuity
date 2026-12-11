use anyhow::{anyhow, Context, Result};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use tokio::io::AsyncWriteExt;
use tokio::process::{Child, Command};
use tokio::sync::{watch, Mutex};
use tokio::task::JoinHandle;
use tracing::{error, info, warn};

use crate::proto;
use crate::quic_client::{QuicConnection, STREAM_CAMERA, STREAM_MIC};

pub struct WebcamSession {
    stop_tx: watch::Sender<bool>,
    ffmpeg: Option<Child>,
    pipe_mod_id: Option<u32>,
    mic_fifo: Option<PathBuf>,
    tasks: Vec<JoinHandle<()>>,
}

#[derive(Clone, Default)]
pub struct WebcamManager {
    inner: Arc<Mutex<Option<WebcamSession>>>,
}

impl WebcamManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn start(
        &self,
        quic: QuicConnection,
        lens: proto::CameraLens,
        width: i32,
        height: i32,
        fps: i32,
        enable_mic: bool,
        video_codec: String,
        video_dev: &str,
    ) -> Result<proto::StartWebcamResponse> {
        self.stop_with_conn(Some(&quic)).await;

        let resp = quic
            .request(proto::envelope::Payload::StartWebcamRequest(
                proto::StartWebcamRequest {
                    lens: lens as i32,
                    width,
                    height,
                    fps,
                    enable_mic,
                    video_codec,
                },
            ))
            .await?;

        let Some(proto::envelope::Payload::StartWebcamResponse(sw)) = resp.payload else {
            anyhow::bail!("Unexpected response to StartWebcamRequest");
        };
        if !sw.ok {
            anyhow::bail!("Android refused webcam start: {}", sw.error);
        }

        let (stop_tx, mut stop_rx) = watch::channel(false);
        let mut tasks = Vec::new();

        // 1. Video stream -> ffmpeg -> v4l2loopback (/dev/video0)
        let (mut cam_send, mut cam_recv) = quic
            .open_tagged_bi_stream(STREAM_CAMERA)
            .await
            .context("Failed to open STREAM_CAMERA")?;

        let fps_str = sw.fps.max(15).to_string();
        let input_fmt = if sw.video_codec.eq_ignore_ascii_case("video/hevc") {
            "hevc"
        } else {
            "h264"
        };
        let mut ffmpeg = Command::new("ffmpeg")
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-fflags",
                "nobuffer",
                "-flags",
                "low_delay",
                "-use_wallclock_as_timestamps",
                "1",
                "-framerate",
                &fps_str,
                "-f",
                input_fmt,
                "-i",
                "pipe:0",
                "-vf",
                "format=yuyv422",
                "-r",
                &fps_str,
                "-f",
                "v4l2",
                video_dev,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .with_context(|| format!("Failed to spawn ffmpeg for {video_dev}"))?;

        let mut ffmpeg_stdin = ffmpeg
            .stdin
            .take()
            .ok_or_else(|| anyhow!("ffmpeg stdin missing"))?;

        if let Some(stderr) = ffmpeg.stderr.take() {
            tasks.push(tokio::spawn(async move {
                use tokio::io::AsyncBufReadExt;
                let mut lines = tokio::io::BufReader::new(stderr).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    warn!("ffmpeg webcam: {line}");
                }
            }));
        }

        let mut stop_cam = stop_rx.clone();
        tasks.push(tokio::spawn(async move {
            let mut buf = vec![0u8; 64 * 1024];
            let mut total_bytes: u64 = 0;
            loop {
                tokio::select! {
                    _ = stop_cam.changed() => break,
                    res = cam_recv.read(&mut buf) => {
                        match res {
                            Ok(Some(n)) => {
                                total_bytes += n as u64;
                                if ffmpeg_stdin.write_all(&buf[..n]).await.is_err() {
                                    warn!("ffmpeg stdin closed after {total_bytes} bytes");
                                    break;
                                }
                            }
                            Ok(None) => {
                                if total_bytes == 0 {
                                    warn!("STREAM_CAMERA EOF after 0 bytes");
                                }
                                break;
                            }
                            Err(e) => {
                                warn!("STREAM_CAMERA read error after {total_bytes} bytes: {e}");
                                break;
                            }
                        }
                    }
                }
            }
            let _ = cam_send.finish();
        }));

        // 2. Optional Mic stream -> PipeWire module-pipe-source FIFO
        let mut pipe_mod_id = None;
        let mut mic_fifo = None;
        if sw.mic_enabled {
            match setup_pipewire_mic().await {
                Ok((mod_id, fifo_path)) => {
                    pipe_mod_id = Some(mod_id);
                    mic_fifo = Some(fifo_path.clone());
                    match quic.open_tagged_bi_stream(STREAM_MIC).await {
                        Ok((mut mic_send, mut mic_recv)) => {
                            let mut stop_mic = stop_rx.clone();
                            tasks.push(tokio::spawn(async move {
                                // Opening FIFO for write blocks until Pulse/PipeWire opens read side.
                                let Ok(mut fifo) = tokio::fs::OpenOptions::new()
                                    .write(true)
                                    .open(&fifo_path)
                                    .await
                                else {
                                    warn!("Failed to open mic FIFO {}", fifo_path.display());
                                    return;
                                };
                                let mut buf = vec![0u8; 16 * 1024];
                                loop {
                                    tokio::select! {
                                        _ = stop_mic.changed() => break,
                                        res = mic_recv.read(&mut buf) => {
                                            match res {
                                                Ok(Some(n)) => {
                                                    if fifo.write_all(&buf[..n]).await.is_err() {
                                                        break;
                                                    }
                                                }
                                                Ok(None) | Err(_) => break,
                                            }
                                        }
                                    }
                                }
                                let _ = mic_send.finish();
                            }));
                        }
                        Err(e) => {
                            warn!("Failed to open STREAM_MIC: {e:#}");
                        }
                    }
                }
                Err(e) => {
                    warn!("Failed to create PipeWire virtual mic: {e:#}");
                }
            }
        }

        let _ = &mut stop_rx;
        *self.inner.lock().await = Some(WebcamSession {
            stop_tx,
            ffmpeg: Some(ffmpeg),
            pipe_mod_id,
            mic_fifo,
            tasks,
        });

        info!(
            "Phone webcam active on {video_dev} ({}x{}@{}fps, mic={})",
            sw.width, sw.height, sw.fps, sw.mic_enabled
        );
        Ok(sw)
    }

    pub async fn stop(&self, quic: Option<&QuicConnection>) -> Result<()> {
        self.stop_with_conn(quic).await;
        Ok(())
    }

    async fn stop_with_conn(&self, quic: Option<&QuicConnection>) {
        let session = self.inner.lock().await.take();
        if let Some(mut s) = session {
            let _ = s.stop_tx.send(true);
            for t in s.tasks.drain(..) {
                t.abort();
            }
            if let Some(mut child) = s.ffmpeg.take() {
                let _ = child.kill().await;
            }
            if let Some(mod_id) = s.pipe_mod_id {
                let _ = Command::new("pactl")
                    .args(["unload-module", &mod_id.to_string()])
                    .status()
                    .await;
            }
            if let Some(fifo) = s.mic_fifo {
                let _ = tokio::fs::remove_file(fifo).await;
            }
        }
        if let Some(q) = quic {
            if let Err(e) = q
                .request(proto::envelope::Payload::StopWebcamRequest(
                    proto::StopWebcamRequest {},
                ))
                .await
            {
                error!("StopWebcamRequest failed: {e:#}");
            }
        }
    }
}

async fn setup_pipewire_mic() -> Result<(u32, PathBuf)> {
    let runtime = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".to_string());
    let dir = PathBuf::from(runtime).join("continuity");
    tokio::fs::create_dir_all(&dir).await?;
    let fifo = dir.join("mic.pcm");
    let _ = tokio::fs::remove_file(&fifo).await;

    let status = Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .await
        .context("Failed to create mic FIFO")?;
    if !status.success() {
        anyhow::bail!("mkfifo failed for {}", fifo.display());
    }

    let file_arg = format!("file={}", fifo.display());
    let out = Command::new("pactl")
        .args([
            "load-module",
            "module-pipe-source",
            "source_name=continuity_mic",
            &file_arg,
            "format=s16le",
            "rate=48000",
            "channels=1",
            "source_properties=device.description=Continuity_Phone_Mic",
        ])
        .output()
        .await
        .context("Failed to load module-pipe-source")?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        anyhow::bail!("pactl load-module failed: {}", err.trim());
    }
    let mod_id: u32 = String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse()
        .context("Invalid module id from pactl")?;

    Ok((mod_id, fifo))
}
