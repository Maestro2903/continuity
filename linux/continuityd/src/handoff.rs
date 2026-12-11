use anyhow::{bail, Result};
use std::process::Stdio;
use tokio::process::Command;
use tracing::info;

pub fn is_valid_http_url(raw: &str) -> bool {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    (lower.starts_with("http://") || lower.starts_with("https://"))
        && !trimmed.contains(char::is_whitespace)
        && trimmed.len() > 8
}

pub async fn open_url_locally(raw_url: &str) -> Result<()> {
    let url = raw_url.trim();
    if !is_valid_http_url(url) {
        bail!("Rejected invalid URL: {raw_url}");
    }
    Command::new("xdg-open")
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    info!("Opened handed-off URL via xdg-open: {url}");
    Ok(())
}
