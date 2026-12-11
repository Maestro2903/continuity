use crate::proto;
use anyhow::{bail, Context, Result};
use prost::Message;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tracing::{info, warn};

pub const STREAM_FILE: u8 = 0x06;
const CHUNK_SIZE: usize = 64 * 1024;
const MAX_HEADER_BYTES: usize = 64 * 1024;
/// Hard cap on one incoming file, whatever the header claims.
const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024 * 1024;

/// Transfer IDs come from the phone and end up in a file name: keep only [A-Za-z0-9_-].
fn sanitize_transfer_id(raw: &str) -> String {
    let id: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(64)
        .collect();
    if id.is_empty() { "rx".to_string() } else { id }
}

pub fn receive_dir() -> PathBuf {
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home).join("Downloads").join("Continuity");
    }
    PathBuf::from("/tmp/Continuity")
}

fn sanitize_filename(raw: &str) -> String {
    let base = Path::new(raw)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .trim();
    let cleaned: String = base
        .chars()
        .filter(|c| !c.is_control() && *c != '/' && *c != '\\')
        .collect();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        "continuity_file".to_string()
    } else {
        cleaned
    }
}

fn unique_dest_path(dir: &Path, filename: &str) -> PathBuf {
    let candidate = dir.join(filename);
    if !candidate.exists() {
        return candidate;
    }
    let p = Path::new(filename);
    let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("file");
    let ext = p.extension().and_then(|s| s.to_str());
    for i in 1..1000 {
        let next = match ext {
            Some(e) if !e.is_empty() => format!("{stem} ({i}).{e}"),
            _ => format!("{stem} ({i})"),
        };
        let path = dir.join(next);
        if !path.exists() {
            return path;
        }
    }
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    dir.join(format!("{ts}_{filename}"))
}

fn guess_mime_type(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "mp4" => "video/mp4",
        "mkv" => "video/x-matroska",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" | "opus" => "audio/ogg",
        "pdf" => "application/pdf",
        "txt" | "log" | "md" => "text/plain",
        "json" => "application/json",
        "zip" => "application/zip",
        "apk" => "application/vnd.android.package-archive",
        _ => "application/octet-stream",
    }
}

fn notify_received(filename: &str, dest: &Path) {
    let body = format!("{filename}\nSaved to {}", dest.display());
    std::thread::spawn(move || {
        let _ = std::process::Command::new("notify-send")
            .args(["-a", "Continuity", "File received from phone", &body])
            .status();
    });
}

async fn write_ack(send: &mut quinn::SendStream, ack: proto::FileTransferAck) {
    let bytes = ack.encode_to_vec();
    let len = (bytes.len() as u32).to_be_bytes();
    let _ = send.write_all(&len).await;
    let _ = send.write_all(&bytes).await;
    let _ = send.finish();
}

pub async fn handle_incoming_file_stream(mut send: quinn::SendStream, mut recv: quinn::RecvStream) {
    let mut len_buf = [0u8; 4];
    if recv.read_exact(&mut len_buf).await.is_err() {
        return;
    }
    let hdr_len = u32::from_be_bytes(len_buf) as usize;
    if hdr_len == 0 || hdr_len > MAX_HEADER_BYTES {
        return;
    }
    let mut hdr_buf = vec![0u8; hdr_len];
    if recv.read_exact(&mut hdr_buf).await.is_err() {
        return;
    }
    let Ok(hdr) = proto::FileTransferHeader::decode(hdr_buf.as_slice()) else {
        return;
    };

    let transfer_id = hdr.transfer_id.clone();
    let safe_name = sanitize_filename(&hdr.file_name);
    let dir = receive_dir();
    if let Err(e) = tokio::fs::create_dir_all(&dir).await {
        warn!("Failed to create {}: {e}", dir.display());
        write_ack(
            &mut send,
            proto::FileTransferAck {
                transfer_id,
                ok: false,
                saved_path: String::new(),
                error: format!("mkdir failed: {e}"),
            },
        )
        .await;
        return;
    }

    let dest = unique_dest_path(&dir, &safe_name);
    let part_name = format!(".{}.{}.part", safe_name, sanitize_transfer_id(&transfer_id));
    let part_path = dir.join(part_name);

    let mut file = match tokio::fs::File::create(&part_path).await {
        Ok(f) => f,
        Err(e) => {
            warn!("Failed to create {}: {e}", part_path.display());
            write_ack(
                &mut send,
                proto::FileTransferAck {
                    transfer_id,
                    ok: false,
                    saved_path: String::new(),
                    error: format!("create failed: {e}"),
                },
            )
            .await;
            return;
        }
    };

    let mut buf = vec![0u8; CHUNK_SIZE];
    let mut received: u64 = 0;
    let mut stream_err: Option<String> = None;
    let limit = if hdr.size_bytes > 0 { hdr.size_bytes.min(MAX_FILE_BYTES) } else { MAX_FILE_BYTES };
    if hdr.size_bytes > MAX_FILE_BYTES {
        stream_err = Some(format!("file too large: {} bytes", hdr.size_bytes));
    }

    while stream_err.is_none() {
        match recv.read(&mut buf).await {
            Ok(Some(0)) | Ok(None) => break,
            Ok(Some(n)) => {
                if received + n as u64 > limit {
                    stream_err = Some(format!("sender exceeded the declared {limit} bytes"));
                    break;
                }
                if let Err(e) = file.write_all(&buf[..n]).await {
                    stream_err = Some(format!("write failed: {e}"));
                    break;
                }
                received += n as u64;
            }
            Err(e) => {
                stream_err = Some(format!("recv failed: {e}"));
                break;
            }
        }
    }

    if stream_err.is_none() {
        if let Err(e) = file.flush().await {
            stream_err = Some(format!("flush failed: {e}"));
        }
    }
    drop(file);

    if stream_err.is_none() && hdr.size_bytes > 0 && received != hdr.size_bytes {
        stream_err = Some(format!(
            "incomplete transfer: got {received} of {} bytes",
            hdr.size_bytes
        ));
    }

    if let Some(err) = stream_err {
        let _ = tokio::fs::remove_file(&part_path).await;
        warn!("Incoming file {} failed: {err}", safe_name);
        write_ack(
            &mut send,
            proto::FileTransferAck {
                transfer_id,
                ok: false,
                saved_path: String::new(),
                error: err,
            },
        )
        .await;
        return;
    }

    if let Err(e) = tokio::fs::rename(&part_path, &dest).await {
        let _ = tokio::fs::remove_file(&part_path).await;
        warn!("Failed to rename {} -> {}: {e}", part_path.display(), dest.display());
        write_ack(
            &mut send,
            proto::FileTransferAck {
                transfer_id,
                ok: false,
                saved_path: String::new(),
                error: format!("rename failed: {e}"),
            },
        )
        .await;
        return;
    }

    info!("Received file {} ({received} bytes) -> {}", safe_name, dest.display());
    notify_received(&safe_name, &dest);
    write_ack(
        &mut send,
        proto::FileTransferAck {
            transfer_id,
            ok: true,
            saved_path: dest.to_string_lossy().into_owned(),
            error: String::new(),
        },
    )
    .await;
}

pub async fn send_file_over_quic(
    conn: &quinn::Connection,
    path: &Path,
) -> Result<proto::FileTransferAck> {
    let meta = tokio::fs::metadata(path)
        .await
        .with_context(|| format!("Cannot stat {}", path.display()))?;
    if !meta.is_file() {
        bail!("Not a regular file: {}", path.display());
    }
    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .context("Invalid file name")?
        .to_string();
    let size_bytes = meta.len();
    let mime_type = guess_mime_type(path).to_string();
    let transfer_id = format!(
        "tx-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0)
    );

    let header = proto::FileTransferHeader {
        transfer_id: transfer_id.clone(),
        file_name: file_name.clone(),
        mime_type,
        size_bytes,
        sha256: Vec::new(),
    };
    let hdr_bytes = header.encode_to_vec();

    let (mut send, mut recv) = conn.open_bi().await?;
    send.write_all(&[STREAM_FILE]).await?;
    send.write_all(&(hdr_bytes.len() as u32).to_be_bytes()).await?;
    send.write_all(&hdr_bytes).await?;

    let mut file = tokio::fs::File::open(path)
        .await
        .with_context(|| format!("Cannot open {}", path.display()))?;
    let mut buf = vec![0u8; CHUNK_SIZE];
    loop {
        let n = file.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        send.write_all(&buf[..n]).await?;
    }
    send.finish()?;

    let mut len_buf = [0u8; 4];
    tokio::time::timeout(Duration::from_secs(60), recv.read_exact(&mut len_buf))
        .await
        .context("Timed out waiting for Android file transfer ACK")??;
    let ack_len = u32::from_be_bytes(len_buf) as usize;
    if ack_len == 0 || ack_len > MAX_HEADER_BYTES {
        bail!("Invalid FileTransferAck length: {ack_len}");
    }
    let mut ack_buf = vec![0u8; ack_len];
    tokio::time::timeout(Duration::from_secs(60), recv.read_exact(&mut ack_buf))
        .await
        .context("Timed out reading Android file transfer ACK")??;
    let ack = proto::FileTransferAck::decode(ack_buf.as_slice())?;
    if !ack.ok {
        bail!("Android rejected file transfer: {}", ack.error);
    }
    info!("Sent file {file_name} ({size_bytes} bytes) -> {}", ack.saved_path);
    Ok(ack)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transfer_id_cannot_escape_directory() {
        assert_eq!(sanitize_transfer_id("../../.ssh/authorized_keys"), "sshauthorized_keys");
        assert_eq!(sanitize_transfer_id("/etc/passwd"), "etcpasswd");
        assert_eq!(sanitize_transfer_id(""), "rx");
        assert_eq!(sanitize_transfer_id("abc-123_x"), "abc-123_x");
        assert!(sanitize_transfer_id(&"a".repeat(500)).len() <= 64);
    }
}
