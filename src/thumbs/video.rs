use std::io;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use super::ThumbSize;
use crate::scanner::run_command_cancellable;

pub const SQUARE_PIXELS: &str = "scale=iw*sar:ih,setsar=1";

const FFMPEG_TIMEOUT: Duration = Duration::from_secs(20);

pub(super) fn frame(
    source: &Path,
    size: ThumbSize,
    cancel: &AtomicBool,
) -> io::Result<Option<Vec<u8>>> {
    let edge = size.max_edge();
    // Clips shorter than one second produce no frame at `-ss 1`, so retry at 0.
    for seek in ["1", "0"] {
        if cancel.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let mut cmd = Command::new("ffmpeg");
        cmd.args([
            "-loglevel",
            "error",
            "-y",
            "-threads",
            "2",
            "-hwaccel",
            "auto",
        ]);
        if seek == "1" {
            // Decode the keyframe before `seek` and nothing else: without this
            // an 8K clip decodes every frame up to the seek target, which is
            // most of the work of making a thumbnail.
            cmd.args(["-skip_frame", "nokey"]);
        }
        cmd.args(["-ss", seek, "-i"])
            .arg(source)
            .args(["-frames:v", "1", "-vf"])
            .arg(format!(
                "{SQUARE_PIXELS},scale=w='min({edge},iw)':h='min({edge},ih)':flags=fast_bilinear:force_original_aspect_ratio=decrease"
            ))
            .args([
                "-q:v",
                "4",
                "-f",
                "image2pipe",
                "-vcodec",
                "mjpeg",
                "pipe:1",
            ]);

        let output = run_command_cancellable(cmd, FFMPEG_TIMEOUT, cancel)?;
        if output.status.success() && !output.stdout.is_empty() {
            return Ok(Some(output.stdout));
        }
    }
    Ok(None)
}

pub(super) fn card(filename: &str, duration_ms: Option<u64>) -> String {
    let label = escape_xml(&truncate_label(filename, 34));
    let badge = duration_ms
        .map(|ms| escape_xml(&format_duration(ms)))
        .unwrap_or_default();

    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 480 320" width="480" height="320" role="img" aria-label="Video: {label}">
  <defs>
    <linearGradient id="bg" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0" stop-color="#1b1f2a"/>
      <stop offset="1" stop-color="#0d1017"/>
    </linearGradient>
  </defs>
  <rect width="480" height="320" fill="url(#bg)"/>
  <circle cx="240" cy="138" r="46" fill="#101724" stroke="#4c5a75" stroke-width="2"/>
  <path d="M226 114 L268 138 L226 162 Z" fill="#9fb4d6"/>
  <text x="240" y="230" fill="#c8d3e6" font-family="system-ui,-apple-system,Segoe UI,sans-serif" font-size="16" text-anchor="middle">{label}</text>
  <text x="240" y="258" fill="#7f8da6" font-family="system-ui,-apple-system,Segoe UI,sans-serif" font-size="14" letter-spacing="1" text-anchor="middle">{badge}</text>
</svg>"##
    )
}

fn truncate_label(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_owned();
    }
    let head: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    format!("{head}…")
}

fn format_duration(duration_ms: u64) -> String {
    let total_seconds = duration_ms / 1000;
    let hours = total_seconds / 3600;
    let minutes = (total_seconds % 3600) / 60;
    let seconds = total_seconds % 60;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

fn escape_xml(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_video_cards() {
        assert_eq!(format_duration(1000), "0:01");
        assert_eq!(format_duration(3_723_000), "1:02:03");
        let card = card("a <b> & c.mp4", Some(2000));
        assert!(card.contains("a &lt;b&gt; &amp; c.mp4"));
        assert!(card.contains("0:02"));
    }

    #[test]
    fn truncates_long_labels() {
        assert_eq!(truncate_label("short.mp4", 34), "short.mp4");
        let long = "x".repeat(50);
        let truncated = truncate_label(&long, 10);
        assert_eq!(truncated.chars().count(), 10);
        assert!(truncated.ends_with('…'));
    }
}
