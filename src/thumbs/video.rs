use std::io;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use super::ThumbSize;
use crate::scanner::run_command_cancellable;

pub const SQUARE_PIXELS: &str = "scale=iw*sar:ih,setsar=1";

const FFMPEG_TIMEOUT: Duration = Duration::from_secs(20);

/// The VA-API render node every recent Linux GPU driver publishes.
const VAAPI_DEVICE: &str = "/dev/dri/renderD128";

/// How a video frame should be decoded and scaled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoHwAccel {
    /// NVDEC decode with `scale_cuda` on the GPU.
    Cuda,
    /// VA-API decode with `scale_vaapi` on the GPU.
    Vaapi,
    /// Plain software decoding.
    None,
}

/// What this `ffmpeg` and this machine can do, probed once per process.
#[derive(Debug, Clone, Copy)]
struct HwSupport {
    cuda: bool,
    vaapi: bool,
}

/// Set when a GPU attempt failed to initialise its device, so no later clip
/// pays for the same doomed process.
static CUDA_FAILED: AtomicBool = AtomicBool::new(false);
static VAAPI_FAILED: AtomicBool = AtomicBool::new(false);

/// Whether the user allows the GPU paths at all.
static HW_ACCEL_ENABLED: AtomicBool = AtomicBool::new(true);

/// Switch the GPU decode paths on or off for the rest of the process.
pub fn set_hw_accel_enabled(enabled: bool) {
    HW_ACCEL_ENABLED.store(enabled, Ordering::Relaxed);
}

/// Probe `ffmpeg -hwaccels` and `ffmpeg -filters` once.
///
/// An 8K clip is worth the GPU, but only when the build carries the matching
/// scaler *and* the machine really has the device: AMD, Intel and headless
/// boxes must never spawn a CUDA process that can only fail.
fn hw_support() -> HwSupport {
    static SUPPORT: OnceLock<HwSupport> = OnceLock::new();
    *SUPPORT.get_or_init(|| {
        let list = |option: &str| -> Option<String> {
            let mut cmd = Command::new("ffmpeg");
            cmd.args(["-loglevel", "error", option]);
            #[cfg(windows)]
            std::os::windows::process::CommandExt::creation_flags(
                &mut cmd,
                crate::CREATE_NO_WINDOW,
            );
            let output = cmd.stderr(Stdio::null()).output().ok()?;
            if !output.status.success() {
                return None;
            }
            Some(String::from_utf8_lossy(&output.stdout).into_owned())
        };
        let has = |listing: &Option<String>, needle: &str| {
            listing.as_deref().is_some_and(|text| text.contains(needle))
        };
        let hwaccels = list("-hwaccels");
        let filters = list("-filters");

        #[cfg(target_os = "linux")]
        let cuda = Path::new("/dev/nvidiactl").exists()
            && has(&hwaccels, "cuda")
            && has(&filters, "scale_cuda");
        #[cfg(not(target_os = "linux"))]
        let cuda = has(&hwaccels, "cuda") && has(&filters, "scale_cuda");

        #[cfg(target_os = "linux")]
        let vaapi = Path::new(VAAPI_DEVICE).exists()
            && has(&hwaccels, "vaapi")
            && has(&filters, "scale_vaapi");
        #[cfg(not(target_os = "linux"))]
        let vaapi = false;

        HwSupport { cuda, vaapi }
    })
}

/// The hardware-acceleration path to use for the next video thumbnail.
pub fn video_hw_accel() -> VideoHwAccel {
    if !HW_ACCEL_ENABLED.load(Ordering::Relaxed) {
        return VideoHwAccel::None;
    }
    let support = hw_support();
    if support.cuda && !CUDA_FAILED.load(Ordering::Relaxed) {
        return VideoHwAccel::Cuda;
    }
    if support.vaapi && !VAAPI_FAILED.load(Ordering::Relaxed) {
        return VideoHwAccel::Vaapi;
    }
    VideoHwAccel::None
}

/// The `ffmpeg` arguments that let it pick a GPU decoder on its own, if the
/// user allows that.
pub fn auto_hw_accel() -> &'static [&'static str] {
    if HW_ACCEL_ENABLED.load(Ordering::Relaxed) {
        &["-hwaccel", "auto"]
    } else {
        &[]
    }
}

/// Latch a hardware path off for the rest of the process if the errors of a
/// run without a picture say that its device is broken.
pub fn skip_broken_hw_accel(accel: VideoHwAccel, stderr: &str) {
    if !is_device_init_failure(stderr) {
        return;
    }
    match accel {
        VideoHwAccel::Cuda => CUDA_FAILED.store(true, Ordering::Relaxed),
        VideoHwAccel::Vaapi => VAAPI_FAILED.store(true, Ordering::Relaxed),
        VideoHwAccel::None => {}
    }
}

/// Whether a failed run never got as far as decoding, so the GPU path is
/// broken here rather than merely unable to read this clip.
fn is_device_init_failure(stderr: &str) -> bool {
    let stderr = stderr.to_ascii_lowercase();
    // A codec the GPU cannot decode also prints "CUDA_ERROR_NO_DEVICE" and
    // "Failed setup for format cuda", so those say nothing about the device.
    [
        "device creation failed",
        "device setup failed",
        "cannot load",
        "no device available",
    ]
    .iter()
    .any(|hint| stderr.contains(hint))
}

/// Decode one frame on the GPU and download the scaled thumbnail.
///
/// `Ok(None)` means the GPU path did not produce a frame; the caller's
/// software loop takes over from there.
fn gpu_frame(
    source: &Path,
    size: ThumbSize,
    cancel: &AtomicBool,
    accel: VideoHwAccel,
) -> io::Result<Option<Vec<u8>>> {
    let (hwaccel, scaler) = match accel {
        VideoHwAccel::Cuda => ("cuda", "scale_cuda"),
        VideoHwAccel::Vaapi => ("vaapi", "scale_vaapi"),
        VideoHwAccel::None => return Ok(None),
    };
    let edge = size.max_edge();
    let turn = match crate::scanner::video_rotation(source) {
        90 => "transpose=1,",
        180 => "hflip,vflip,",
        270 => "transpose=2,",
        _ => "",
    };

    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-loglevel", "error", "-y"]);
    if accel == VideoHwAccel::Vaapi {
        cmd.args(["-vaapi_device", VAAPI_DEVICE]);
    }
    cmd.args([
        "-noautorotate",
        "-hwaccel",
        hwaccel,
        "-hwaccel_output_format",
        hwaccel,
        "-skip_frame",
        "nokey",
        "-ss",
        "1",
        "-i",
    ])
    .arg(source)
    .args(["-frames:v", "1", "-vf"])
    .arg(format!(
        "{scaler}=w='min(iw,{edge})':h='min(ih,{edge})':format=nv12:force_original_aspect_ratio=decrease,hwdownload,format=nv12,{turn}{SQUARE_PIXELS},scale=w='min({edge},iw)':h='min({edge},ih)':flags=fast_bilinear:force_original_aspect_ratio=decrease"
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

    match run_command_cancellable(cmd, FFMPEG_TIMEOUT, cancel) {
        Ok(output) if output.status.success() && !output.stdout.is_empty() => {
            Ok(Some(output.stdout))
        }
        // The caller asked us to stop; do not start another encode.
        Err(err) if err.kind() == io::ErrorKind::Interrupted => Err(err),
        // No usable GPU device, a clip with no keyframe in its first second, a
        // codec the GPU will not decode: the universal path below produces the
        // thumbnail anyway.
        Ok(output) => {
            skip_broken_hw_accel(accel, &String::from_utf8_lossy(&output.stderr));
            Ok(None)
        }
        Err(_) => Ok(None),
    }
}

pub(super) fn frame(
    source: &Path,
    size: ThumbSize,
    cancel: &AtomicBool,
) -> io::Result<Option<Vec<u8>>> {
    let edge = size.max_edge();

    // 4K and 8K clips are the ones that hurt: scaling on the CPU pulls the whole
    // frame back to system memory first, while `scale_cuda` and `scale_vaapi`
    // resize the decoded NV12 surface on the GPU and download only the
    // thumbnail. `-noautorotate` keeps the rotation for the software tail of
    // the filter chain, which is where the display matrix is honoured.
    if cancel.load(Ordering::Relaxed) {
        return Err(io::Error::from(io::ErrorKind::Interrupted));
    }
    if let Some(frame) = gpu_frame(source, size, cancel, video_hw_accel())? {
        return Ok(Some(frame));
    }

    // Clips shorter than one second produce no frame at `-ss 1`, so retry at 0.
    for (seek, keyframe_only) in [("1", true), ("0", false)] {
        if cancel.load(Ordering::Relaxed) {
            return Err(io::Error::from(io::ErrorKind::Interrupted));
        }
        let mut cmd = Command::new("ffmpeg");
        cmd.args(["-loglevel", "error", "-y", "-threads", "2"])
            .args(auto_hw_accel());
        if keyframe_only {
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
    fn cancelled_frame_reports_interrupted_instead_of_frameless() {
        let cancel = AtomicBool::new(true);
        let result = frame(Path::new("clip.mp4"), ThumbSize::Sm, &cancel);
        assert_eq!(
            result.expect_err("cancelled").kind(),
            io::ErrorKind::Interrupted
        );
    }

    #[test]
    fn only_a_broken_device_turns_the_gpu_off() {
        let broken = [
            "[CUDA @ 0x1] cu->cuInit(0) failed -> CUDA_ERROR_NO_DEVICE: no CUDA-capable device is \
             detected\nDevice creation failed: -542398533.",
            "[VAAPI @ 0x1] Failed to initialise VAAPI connection: -1 (unknown libva error).\n\
             Device creation failed: -5.",
            "[h264 @ 0x1] Cannot load libnvcuvid.so.1",
            "[h264 @ 0x1] No device available for decoder: device type vaapi needed.",
        ];
        for stderr in broken {
            assert!(is_device_init_failure(stderr), "{stderr}");
        }
        let unreadable = "[mjpeg @ 0x1] decoder->cvdl->cuvidCreateDecoder(&decoder->decoder, \
             params) failed -> CUDA_ERROR_NO_DEVICE: no CUDA-capable device is detected\n\
             [mjpeg @ 0x1] Failed setup for format cuda: hwaccel initialisation returned error.";
        assert!(!is_device_init_failure(unreadable));
        assert!(!is_device_init_failure(""), "a seek past the last frame");
    }

    #[test]
    fn the_setting_turns_every_gpu_decoder_off() {
        set_hw_accel_enabled(false);
        let (path, arguments) = (video_hw_accel(), auto_hw_accel());
        set_hw_accel_enabled(true);
        assert_eq!(path, VideoHwAccel::None);
        assert!(arguments.is_empty());
        assert_eq!(auto_hw_accel(), ["-hwaccel", "auto"]);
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
