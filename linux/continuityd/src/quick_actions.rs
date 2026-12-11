use anyhow::{Context, Result};
use tokio::process::Command;
use tracing::{info, warn};

use crate::proto::{self, QuickActionType};

/// Handles an incoming `QuickActionRequest` sent from the Android device to control Linux.
pub async fn handle_remote_action(req: proto::QuickActionRequest) -> Result<()> {
    let action = QuickActionType::try_from(req.action).unwrap_or(QuickActionType::QuickActionUnspecified);
    match action {
        QuickActionType::MediaPlayPause => send_mpris("PlayPause").await,
        QuickActionType::MediaNext => send_mpris("Next").await,
        QuickActionType::MediaPrev => send_mpris("Previous").await,
        QuickActionType::VolumeUp => run_wpctl(&["set-volume", "-l", "1.0", "@DEFAULT_AUDIO_SINK@", "5%+"]).await,
        QuickActionType::VolumeDown => run_wpctl(&["set-volume", "@DEFAULT_AUDIO_SINK@", "5%-"]).await,
        QuickActionType::VolumeMuteToggle => run_wpctl(&["set-mute", "@DEFAULT_AUDIO_SINK@", "toggle"]).await,
        QuickActionType::VolumeSet => {
            let pct = req.value.clamp(0, 100);
            let arg = format!("{pct}%");
            run_wpctl(&["set-volume", "-l", "1.0", "@DEFAULT_AUDIO_SINK@", &arg]).await
        }
        other => {
            warn!("Ignoring unhandled remote quick action: {:?}", other);
            Ok(())
        }
    }
}

/// Parses a CLI action name into a `QuickActionType`.
pub fn parse_action_name(name: &str) -> Option<QuickActionType> {
    match name.trim().to_ascii_lowercase().as_str() {
        "find-start" | "find_phone_start" | "ring" => Some(QuickActionType::FindPhoneStart),
        "find-stop" | "find_phone_stop" | "stop-ring" => Some(QuickActionType::FindPhoneStop),
        "play-pause" | "media_play_pause" | "playpause" => Some(QuickActionType::MediaPlayPause),
        "next" | "media_next" => Some(QuickActionType::MediaNext),
        "prev" | "previous" | "media_prev" => Some(QuickActionType::MediaPrev),
        "vol-up" | "volume_up" => Some(QuickActionType::VolumeUp),
        "vol-down" | "volume_down" => Some(QuickActionType::VolumeDown),
        "mute" | "volume_mute_toggle" => Some(QuickActionType::VolumeMuteToggle),
        "vol-set" | "volume_set" => Some(QuickActionType::VolumeSet),
        _ => None,
    }
}

async fn send_mpris(method: &str) -> Result<()> {
    let out = Command::new("busctl")
        .args(["--user", "list", "--no-pager", "--no-legend"])
        .output()
        .await
        .context("Failed to list user D-Bus services via busctl")?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    let players: Vec<&str> = stdout
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .filter(|name| name.starts_with("org.mpris.MediaPlayer2."))
        .collect();

    if players.is_empty() {
        warn!("No active MPRIS media player found for {method}");
        return Ok(());
    }

    for player in players {
        let status = Command::new("busctl")
            .args([
                "--user",
                "call",
                player,
                "/org/mpris/MediaPlayer2",
                "org.mpris.MediaPlayer2.Player",
                method,
            ])
            .status()
            .await
            .with_context(|| format!("Failed to call {method} on {player}"))?;
        if status.success() {
            info!("Executed MPRIS {method} on {player}");
            break;
        }
    }
    Ok(())
}

async fn run_wpctl(args: &[&str]) -> Result<()> {
    let out = Command::new("wpctl")
        .args(args)
        .output()
        .await
        .context("Failed to run wpctl")?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        anyhow::bail!("wpctl {:?} failed: {}", args, err.trim());
    }
    info!("Executed wpctl {:?}", args);
    Ok(())
}
