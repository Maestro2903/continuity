use crate::peer_pool::PeerPool;
use crate::proto;
use anyhow::Result;
use image::{codecs::png::PngEncoder, ImageEncoder, ImageFormat, ImageReader};
use sha2::{Digest, Sha256};
use std::io::{Cursor, Read};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::Mutex;
use tracing::{debug, info, warn};
use wl_clipboard_rs::copy::{MimeSource, MimeType as CopyMimeType, Options, Source};
use wl_clipboard_rs::paste::{
    get_contents, get_mime_types, ClipboardType, MimeType as PasteMimeType, Seat as PasteSeat,
};

const MAX_TEXT_BYTES: usize = 1_000_000;
const MAX_IMAGE_BYTES: usize = 16 * 1024 * 1024;

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn truncate_utf8(mut s: String, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s;
    }
    let mut idx = max_bytes;
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    s.truncate(idx);
    s
}

fn compute_digest(mime: &str, text: &str, html: &str, data: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(mime.as_bytes());
    h.update([0]);
    h.update(text.as_bytes());
    h.update([0]);
    h.update(html.as_bytes());
    h.update([0]);
    h.update(data);
    h.finalize().into()
}

fn read_paste_bytes(mime: PasteMimeType<'_>) -> Option<Vec<u8>> {
    let (mut pipe, _) = get_contents(ClipboardType::Regular, PasteSeat::Unspecified, mime).ok()?;
    let mut buf = Vec::new();
    pipe.read_to_end(&mut buf).ok()?;
    if buf.is_empty() {
        return None;
    }
    Some(buf)
}

fn serve_multi_mime(sources: Vec<MimeSource>) -> Result<()> {
    let mut opts = Options::new();
    opts.foreground(true);
    let prepared = opts.prepare_copy_multi(sources)?;
    std::thread::Builder::new()
        .name("wl-clip-serve".into())
        .spawn(move || {
            let _ = prepared.serve();
        })?;
    Ok(())
}

enum ClipboardBackend {
    Wayland,
    X11(Arc<Mutex<X11Clipboard>>),
    Unavailable,
}

#[derive(Default)]
struct X11Clipboard {
    // Arboard serves the selection on its own thread while this handle lives.
    clipboard: Option<arboard::Clipboard>,
    last_state: ([u8; 32], i64),
}

fn x11_image_digest(image: &arboard::ImageData<'_>) -> [u8; 32] {
    compute_digest(
        "image/png", &image.width.to_string(), &image.height.to_string(), &image.bytes,
    )
}

impl X11Clipboard {
    fn connection(&mut self) -> Result<&mut arboard::Clipboard> {
        if self.clipboard.is_none() {
            self.clipboard = Some(arboard::Clipboard::new()?);
        }
        Ok(self.clipboard.as_mut().unwrap())
    }

    fn apply(
        &mut self, mime: &str, text: String, html: String, data: Vec<u8>,
        is_image: bool, timestamp: i64,
    ) -> Result<()> {
        let (previous, last_timestamp) = self.last_state;
        if timestamp > 0 && timestamp <= last_timestamp {
            return Ok(());
        }
        let digest = if is_image {
            let format = match mime {
                "image/png" => ImageFormat::Png,
                "image/jpeg" => ImageFormat::Jpeg,
                "image/webp" => ImageFormat::WebP,
                _ => anyhow::bail!("Unsupported X11 clipboard image type {mime}"),
            };
            let rgba = ImageReader::with_format(Cursor::new(data), format).decode()?.into_rgba8();
            let image = arboard::ImageData {
                width: rgba.width() as usize,
                height: rgba.height() as usize,
                bytes: rgba.into_raw().into(),
            };
            let digest = x11_image_digest(&image);
            if digest != previous {
                self.connection()?.set_image(image)?;
            }
            digest
        } else if mime == "text/html" && !html.is_empty() {
            let plain = if text.is_empty() { html.clone() } else { text };
            let digest = compute_digest("text/html", &plain, &html, &[]);
            if digest != previous {
                self.connection()?.set_html(html, Some(plain))?;
            }
            digest
        } else if !text.is_empty() {
            let digest = compute_digest("text/plain", &text, "", &[]);
            if digest != previous {
                self.connection()?.set_text(text)?;
            }
            digest
        } else {
            return Ok(());
        };
        if digest != previous {
            self.last_state = (digest, if timestamp > 0 { timestamp } else { now_ms() });
        }
        Ok(())
    }

    fn poll(&mut self) -> Result<Option<proto::ClipboardUpdate>> {
        let previous = self.last_state.0;
        let clipboard = self.connection()?;
        let (mime, text, html, data, digest) = if let Ok(image) = clipboard.get_image() {
            let digest = x11_image_digest(&image);
            if digest == previous {
                return Ok(None);
            }
            let mut png = Vec::new();
            PngEncoder::new(&mut png).write_image(
                &image.bytes, image.width as u32, image.height as u32, image::ExtendedColorType::Rgba8,
            )?;
            if png.len() > MAX_IMAGE_BYTES {
                return Ok(None);
            }
            ("image/png", String::new(), String::new(), png, digest)
        } else {
            let html = truncate_utf8(clipboard.get().html().unwrap_or_default(), MAX_TEXT_BYTES);
            let text = truncate_utf8(clipboard.get_text().unwrap_or_default(), MAX_TEXT_BYTES);
            if text.is_empty() && html.is_empty() {
                return Ok(None);
            }
            let mime = if html.is_empty() { "text/plain" } else { "text/html" };
            let digest = compute_digest(mime, &text, &html, &[]);
            (mime, text, html, Vec::new(), digest)
        };
        if digest == previous {
            return Ok(None);
        }
        let timestamp_ms = now_ms();
        self.last_state = (digest, timestamp_ms);
        Ok(Some(proto::ClipboardUpdate {
            text,
            html_text: html,
            data,
            mime_type: mime.to_string(),
            timestamp_ms,
        }))
    }
}

/// Manages bidirectional desktop clipboard sync.
pub struct ClipboardSync {
    backend: ClipboardBackend,
    last_state: Mutex<([u8; 32], i64)>,
}

impl ClipboardSync {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            backend: if std::env::var_os("WAYLAND_DISPLAY").is_some() {
                ClipboardBackend::Wayland
            } else if std::env::var_os("DISPLAY").is_some() {
                ClipboardBackend::X11(Arc::new(Mutex::new(X11Clipboard::default())))
            } else {
                ClipboardBackend::Unavailable
            },
            last_state: Mutex::new(([0u8; 32], 0)),
        })
    }

    pub async fn apply_remote(&self, cu: proto::ClipboardUpdate) -> Result<()> {
        let mime = if cu.mime_type.is_empty() {
            "text/plain".to_string()
        } else {
            cu.mime_type
        };
        let text = truncate_utf8(cu.text, MAX_TEXT_BYTES);
        let html = truncate_utf8(cu.html_text, MAX_TEXT_BYTES);
        let data = cu.data;

        let is_image =
            mime.starts_with("image/") && !data.is_empty() && data.len() <= MAX_IMAGE_BYTES;
        if !is_image && text.is_empty() && html.is_empty() {
            return Ok(());
        }

        match &self.backend {
            ClipboardBackend::X11(x11) => {
                let x11 = x11.clone();
                let timestamp = cu.timestamp_ms;
                return tokio::task::spawn_blocking(move || {
                    x11.blocking_lock().apply(&mime, text, html, data, is_image, timestamp)
                })
                .await?;
            }
            ClipboardBackend::Unavailable => return Ok(()),
            ClipboardBackend::Wayland => {}
        }

        let digest = compute_digest(&mime, &text, &html, &data);
        {
            let mut guard = self.last_state.lock().await;
            if cu.timestamp_ms > 0 && cu.timestamp_ms <= guard.1 {
                debug!("Ignoring stale remote clipboard ts={}", cu.timestamp_ms);
                return Ok(());
            }
            if digest == guard.0 {
                return Ok(());
            }
            guard.0 = digest;
            guard.1 = if cu.timestamp_ms > 0 {
                cu.timestamp_ms
            } else {
                now_ms()
            };
        }

        let mut sources = Vec::new();
        if is_image {
            let len = data.len();
            sources.push(MimeSource {
                source: Source::Bytes(data.into_boxed_slice()),
                mime_type: CopyMimeType::Specific(mime.clone()),
            });
            tokio::task::spawn_blocking(move || serve_multi_mime(sources)).await??;
            info!("Applied remote clipboard image ({mime}, {len} bytes)");
        } else if mime == "text/html" && !html.is_empty() {
            let plain_fallback = if text.is_empty() {
                html.as_bytes()
            } else {
                text.as_bytes()
            };
            let html_len = html.len();
            let text_len = plain_fallback.len();
            sources.push(MimeSource {
                source: Source::Bytes(html.as_bytes().into()),
                mime_type: CopyMimeType::Specific("text/html".to_string()),
            });
            sources.push(MimeSource {
                source: Source::Bytes(plain_fallback.into()),
                mime_type: CopyMimeType::Text,
            });
            tokio::task::spawn_blocking(move || serve_multi_mime(sources)).await??;
            info!("Applied remote clipboard HTML+plain (html={html_len}, plain={text_len} bytes)");
        } else {
            let len = text.len();
            sources.push(MimeSource {
                source: Source::Bytes(text.into_bytes().into_boxed_slice()),
                mime_type: CopyMimeType::Text,
            });
            tokio::task::spawn_blocking(move || serve_multi_mime(sources)).await??;
            info!("Applied remote clipboard text ({len} bytes)");
        }
        Ok(())
    }

    async fn read_and_send_local(&self, pool: &PeerPool) {
        let extracted = tokio::task::spawn_blocking(|| -> Option<(String, String, String, Vec<u8>)> {
            let types = get_mime_types(ClipboardType::Regular, PasteSeat::Unspecified).ok()?;
            if types.is_empty() {
                return None;
            }
            if let Some(img_m) = ["image/png", "image/jpeg", "image/webp"]
                .into_iter()
                .find(|m| types.contains(*m))
            {
                let bytes = read_paste_bytes(PasteMimeType::Specific(img_m))?;
                if bytes.len() > MAX_IMAGE_BYTES {
                    return None;
                }
                return Some((img_m.to_string(), String::new(), String::new(), bytes));
            }
            if types.contains("text/html") {
                let html_bytes = read_paste_bytes(PasteMimeType::Specific("text/html"))?;
                let html = truncate_utf8(
                    String::from_utf8_lossy(&html_bytes).into_owned(),
                    MAX_TEXT_BYTES,
                );
                let plain = read_paste_bytes(PasteMimeType::Text)
                    .map(|b| {
                        truncate_utf8(String::from_utf8_lossy(&b).into_owned(), MAX_TEXT_BYTES)
                    })
                    .unwrap_or_default();
                return Some(("text/html".to_string(), plain, html, Vec::new()));
            }
            if types.contains("text/plain;charset=utf-8") || types.contains("text/plain") {
                let bytes = read_paste_bytes(PasteMimeType::Text)?;
                let text = truncate_utf8(
                    String::from_utf8_lossy(&bytes).into_owned(),
                    MAX_TEXT_BYTES,
                );
                if text.is_empty() {
                    return None;
                }
                return Some(("text/plain".to_string(), text, String::new(), Vec::new()));
            }
            None
        })
        .await
        .ok()
        .flatten();

        let Some((mime, text, html, data)) = extracted else {
            return;
        };

        let digest = compute_digest(&mime, &text, &html, &data);
        let ts = now_ms();
        {
            let mut guard = self.last_state.lock().await;
            if digest == guard.0 {
                return;
            }
            guard.0 = digest;
            guard.1 = ts;
        }

        Self::send_local(pool, proto::ClipboardUpdate {
            text,
            timestamp_ms: ts,
            mime_type: mime,
            data,
            html_text: html,
        }).await;
    }

    async fn send_local(pool: &PeerPool, update: proto::ClipboardUpdate) {
        let Some(quic) = pool.active_quic().await else {
            return;
        };
        let mime = update.mime_type.clone();
        let payload = proto::envelope::Payload::ClipboardUpdate(update);
        if let Err(e) = quic.request(payload).await {
            debug!("Failed to send clipboard update ({mime}): {e:#}");
        } else {
            debug!("Sent Linux clipboard update ({mime}) to Android");
        }
    }

    pub fn spawn_watcher(self: Arc<Self>, pool: Arc<PeerPool>) {
        match &self.backend {
            ClipboardBackend::X11(x11) => {
                let x11 = x11.clone();
                tokio::spawn(async move {
                    let mut interval = tokio::time::interval(Duration::from_millis(500));
                    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                    loop {
                        interval.tick().await;
                        let x11 = x11.clone();
                        match tokio::task::spawn_blocking(move || x11.blocking_lock().poll()).await {
                            Ok(Ok(Some(update))) => Self::send_local(&pool, update).await,
                            Ok(Ok(None)) => {}
                            Ok(Err(e)) => debug!("X11 clipboard poll failed: {e:#}"),
                            Err(e) => warn!("X11 clipboard worker failed: {e}"),
                        }
                    }
                });
                return;
            }
            ClipboardBackend::Unavailable => return,
            ClipboardBackend::Wayland => {}
        }
        tokio::spawn(async move {
            loop {
                let mut child = match Command::new("wl-paste")
                    .args(["--watch", "echo", "changed"])
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .spawn()
                {
                    Ok(c) => c,
                    Err(e) => {
                        warn!("Failed to spawn wl-paste --watch: {e}; retrying in 5s");
                        tokio::time::sleep(Duration::from_secs(5)).await;
                        continue;
                    }
                };

                if let Some(stdout) = child.stdout.take() {
                    let mut lines = BufReader::new(stdout).lines();
                    while let Ok(Some(_)) = lines.next_line().await {
                        self.read_and_send_local(&pool).await;
                    }
                }
                let _ = child.wait().await;
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        });
    }
}
