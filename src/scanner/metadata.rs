use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use exif::{Exif, Field as ExifField, In, Reader as ExifReader, Tag, Value as ExifValue};
use serde_json::Value as Json;

use super::command::run_command_with_timeout;
use super::walk::FoundFile;
use crate::db::{MediaItem, MediaKind, media_id};
use crate::thumbs::{heif_dimensions, is_heif};

const FFPROBE_TIMEOUT: Duration = Duration::from_secs(10);
/// Most bytes of a `moov` box read into memory, so a corrupted file cannot
/// make the scan allocate without bound.
const MAX_MOOV_BYTES: u64 = 16 << 20;

pub(super) fn build_item(root: &Path, file: &FoundFile) -> (MediaItem, bool) {
    let rel_path = file.rel_path.as_str();
    let (folder, filename) = rel_path.rsplit_once('/').unwrap_or(("", rel_path));
    let mut item = MediaItem {
        id: media_id(rel_path),
        rel_path: rel_path.to_owned(),
        folder: folder.to_owned(),
        filename: filename.to_owned(),
        kind: file.kind,
        size_bytes: file.size_bytes,
        mtime_ns: file.mtime_ns,
        taken_at: wall_clock_time(file.mtime_ns.div_euclid(1_000_000_000)),
        width: 0,
        height: 0,
        orientation: 1,
        camera_make: None,
        camera_model: None,
        lens_model: None,
        focal_length: None,
        aperture: None,
        exposure: None,
        iso: None,
        duration_ms: None,
        blur_hex: None,
    };

    let path = root.join(rel_path);
    let mut probed = true;
    match file.kind {
        MediaKind::Photo => enrich_photo(&mut item, &path),
        MediaKind::Video => match ffprobe_outcome(&path) {
            ProbeOutcome::Ok(probe) => apply_probe(&mut item, &probe),
            ProbeOutcome::Rejected => {}
            ProbeOutcome::Unavailable => probed = false,
        },
    }
    if item.width == 0 && File::open(&path).is_err() {
        item.mtime_ns = 0;
    }
    (item, probed)
}

fn wall_clock_time(unix_seconds: i64) -> i64 {
    let Ok(ts) = jiff::Timestamp::from_second(unix_seconds) else {
        return unix_seconds;
    };
    let offset = jiff::tz::TimeZone::system().to_offset(ts);
    unix_seconds + i64::from(offset.seconds())
}

fn enrich_photo(item: &mut MediaItem, path: &Path) {
    if let Some(exif) = read_exif(path) {
        apply_exif(item, &exif);
    }

    if is_heif(path) {
        item.orientation = 1;
    }
    let (mut width, mut height) = probe_dimensions(path);
    if item.orientation >= 5 {
        // Orientations 5..=8 are rotated by 90 degrees, so the stored
        // dimensions describe the sideways image: swap for display aspect.
        std::mem::swap(&mut width, &mut height);
    }
    item.width = width;
    item.height = height;
}

fn probe_dimensions(path: &Path) -> (u32, u32) {
    if is_heif(path)
        && let Some(size) = heif_dimensions(path)
    {
        return size;
    }
    if let Ok(size) = imagesize::size(path) {
        return (
            u32::try_from(size.width).unwrap_or(u32::MAX),
            u32::try_from(size.height).unwrap_or(u32::MAX),
        );
    }
    image::image_dimensions(path).unwrap_or((0, 0))
}

fn read_exif(path: &Path) -> Option<Exif> {
    let mut reader = BufReader::new(File::open(path).ok()?);
    ExifReader::new()
        .continue_on_error(true)
        .read_from_container(&mut reader)
        .or_else(|err| err.distill_partial_result(|_| {}))
        .ok()
}

fn apply_exif(item: &mut MediaItem, exif: &Exif) {
    let field = |tag| exif.get_field(tag, In::PRIMARY);
    let text = |tag| field(tag).map(ascii_field).filter(|text| !text.is_empty());
    let number = |tag| field(tag).and_then(|field| rational_value(&field.value));

    if let Some(ExifValue::Short(items)) = field(Tag::Orientation).map(|field| &field.value)
        && let Some(orientation) = items.first()
    {
        item.orientation = (*orientation).clamp(1, 8);
    }

    let taken_at = [Tag::DateTimeOriginal, Tag::DateTimeDigitized, Tag::DateTime]
        .into_iter()
        .find_map(|tag| exif_datetime_to_unix(&ascii_field(field(tag)?)));
    if let Some(taken_at) = taken_at {
        item.taken_at = taken_at;
    }

    item.camera_make = text(Tag::Make);
    item.camera_model = text(Tag::Model);
    item.lens_model = text(Tag::LensModel);
    item.focal_length =
        number(Tag::FocalLength).map(|value| format!("{} mm", fmt_decimal(value, 1)));
    item.aperture = number(Tag::FNumber)
        .filter(|value| *value > 0.0)
        .map(|value| format!("f/{}", fmt_decimal(value, 1)));
    item.exposure = number(Tag::ExposureTime)
        .filter(|value| *value > 0.0)
        .map(format_exposure);
    item.iso = field(Tag::PhotographicSensitivity).and_then(|field| match &field.value {
        ExifValue::Short(items) => items.first().map(|value| u32::from(*value)),
        ExifValue::Long(items) => items.first().copied(),
        _ => None,
    });
}

fn ascii_field(field: &ExifField) -> String {
    match &field.value {
        ExifValue::Ascii(parts) => {
            let bytes: Vec<u8> = parts.iter().flatten().copied().collect();
            String::from_utf8_lossy(&bytes)
                .trim_matches(|ch: char| ch == '\0' || ch.is_whitespace())
                .to_owned()
        }
        // Numeric EXIF values are rendered relative to their own tag.
        other => other
            .display_as(field.tag)
            .to_string()
            .trim_matches(|ch: char| ch == '\0' || ch.is_whitespace())
            .to_owned(),
    }
}

fn rational_value(value: &ExifValue) -> Option<f64> {
    match value {
        ExifValue::Rational(items) => items
            .first()
            .filter(|item| item.denom != 0)
            .map(|item| item.to_f64()),
        ExifValue::SRational(items) => items
            .first()
            .filter(|item| item.denom != 0)
            .map(|item| item.to_f64()),
        ExifValue::Short(items) => items.first().map(|item| f64::from(*item)),
        ExifValue::Long(items) => items.first().map(|item| f64::from(*item)),
        _ => None,
    }
}

fn format_exposure(value: f64) -> String {
    if value >= 0.3 {
        format!("{} s", fmt_decimal(value, 2))
    } else {
        format!("1/{} s", (1.0 / value).round() as u64)
    }
}

fn fmt_decimal(value: f64, decimals: usize) -> String {
    let formatted = format!("{value:.decimals$}");
    let trimmed = formatted.trim_end_matches('0').trim_end_matches('.');
    if trimmed.is_empty() {
        "0".to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// Convert an EXIF `"YYYY:MM:DD HH:MM:SS"` timestamp to a Unix timestamp.
///
/// Interpreted as UTC; the EXIF specification does not carry a time zone.
fn exif_datetime_to_unix(raw: &str) -> Option<i64> {
    let parts: Vec<i64> = raw
        .split(|ch: char| !ch.is_ascii_digit())
        .filter(|part| !part.is_empty())
        .filter_map(|part| part.parse::<i64>().ok())
        .collect();
    if parts.len() < 3 {
        return None;
    }

    let year = parts[0];
    let month = parts[1];
    let day = parts[2];
    let hour = parts.get(3).copied().unwrap_or(0);
    let minute = parts.get(4).copied().unwrap_or(0);
    let second = parts.get(5).copied().unwrap_or(0);

    if !(1900..=9999).contains(&year)
        || !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || !(0..=23).contains(&hour)
        || !(0..=59).contains(&minute)
        || !(0..=60).contains(&second)
    {
        return None;
    }

    let days = days_from_civil(year, month, day);
    let seconds = days * 86_400 + hour * 3_600 + minute * 60 + second;
    Some(seconds)
}

/// Days since 1970-01-01 for a proleptic Gregorian date (Howard Hinnant).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = (if year >= 0 { year } else { year - 399 }) / 400;
    let year_of_era = year - era * 400;
    let shifted_month = (month + 9) % 12;
    let day_of_year = (153 * shifted_month + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

fn apply_probe(item: &mut MediaItem, probe: &Json) {
    if let Some(video) = first_video_stream(probe) {
        let (mut width, mut height) = (json_u32(&video["width"]), json_u32(&video["height"]));
        width = (f64::from(width) * pixel_shape(video)).round() as u32;
        if is_sideways(video) {
            std::mem::swap(&mut width, &mut height);
        }
        if width > 0 && height > 0 {
            (item.width, item.height) = (width, height);
        }
        item.duration_ms = json_millis(&video["duration"]);
    }
    item.duration_ms = item
        .duration_ms
        .or_else(|| json_millis(&probe["format"]["duration"]));
}

pub fn video_length(path: &Path) -> Option<u64> {
    json_millis(&ffprobe(path)?["format"]["duration"])
}

/// Clockwise display rotation of a video, in degrees: `0`, `90`, `180`, `270`.
///
/// MP4/MOV files answer straight out of the `tkhd` matrix with a few seeks;
/// anything else (MKV, WebM, a container we cannot make sense of) is handed
/// to `ffprobe`.
pub fn video_rotation(path: &Path) -> i32 {
    if let Some(rotation) = mp4_tkhd_rotation(path) {
        return rotation;
    }
    ffprobe(path)
        .as_ref()
        .and_then(probe_rotation)
        .unwrap_or_default()
}

/// The first video stream that is not an embedded cover art image.
fn first_video_stream(probe: &Json) -> Option<&Json> {
    let is_cover = |stream: &Json| stream["disposition"]["attached_pic"] == 1;
    probe["streams"]
        .as_array()?
        .iter()
        .find(|stream| stream["codec_type"] == "video" && !is_cover(stream))
}

/// Clockwise rotation promised by an ffprobe result, if it promises one.
fn probe_rotation(probe: &Json) -> Option<i32> {
    let degrees = stream_rotation(first_video_stream(probe)?)?;
    Some(normalize_rotation(degrees.round() as i32))
}

/// Clockwise rotation in degrees declared by an ffprobe video stream.
fn stream_rotation(video: &Json) -> Option<f64> {
    let matrix = video["side_data_list"]
        .as_array()
        .and_then(|list| list.iter().find_map(|data| data["rotation"].as_f64()));
    if let Some(degrees) = matrix {
        // The display matrix rotation runs counter-clockwise, so -90 is a
        // quarter turn clockwise.
        return Some(-degrees);
    }
    // Older MP4s only carry the clockwise `rotate` tag.
    json_f64(&video["tags"]["rotate"])
}

/// Snap arbitrary degrees to the nearest quarter turn, `0..=270` clockwise.
fn normalize_rotation(degrees: i32) -> i32 {
    let norm = degrees.rem_euclid(360);
    ((norm + 45) / 90 * 90) % 360
}

/// Clockwise rotation from the `tkhd` matrix of the first video track.
///
/// The top-level boxes are walked with seeks, so the multi-gigabyte `mdat`
/// box in front of `moov` costs microseconds. `None` means the file is not an
/// ISO BMFF container we understand, or has no video track with a readable
/// `tkhd`, and the caller should ask `ffprobe`.
fn mp4_tkhd_rotation(path: &Path) -> Option<i32> {
    let mut file = File::open(path).ok()?;
    let file_end = file.metadata().ok()?.len();
    let mut offset = 0u64;
    loop {
        let header = read_box_header(&mut file, offset, file_end)?;
        if &header.kind == b"moov" {
            return moov_rotation(&mut file, &header);
        }
        offset = header.end;
    }
}

/// Offset and kind of one top-level ISO BMFF box.
struct BoxHeader {
    kind: [u8; 4],
    /// Offset of the first payload byte.
    body: u64,
    /// Offset of the first byte after the box.
    end: u64,
}

/// Read the box header at `offset`, honouring 64-bit `largesize` boxes.
fn read_box_header(file: &mut File, offset: u64, file_end: u64) -> Option<BoxHeader> {
    let remaining = file_end.checked_sub(offset)?;
    if remaining < 8 {
        return None;
    }
    file.seek(SeekFrom::Start(offset)).ok()?;
    let mut head = [0u8; 8];
    file.read_exact(&mut head).ok()?;
    let (size, header) = match u32::from_be_bytes([head[0], head[1], head[2], head[3]]) {
        0 => (remaining, 8),
        1 => {
            if remaining < 16 {
                return None;
            }
            let mut large = [0u8; 8];
            file.read_exact(&mut large).ok()?;
            (u64::from_be_bytes(large), 16)
        }
        size => (u64::from(size), 8),
    };
    if size < header {
        return None;
    }
    let end = offset.checked_add(size)?;
    (end <= file_end).then_some(BoxHeader {
        kind: [head[4], head[5], head[6], head[7]],
        body: offset + header,
        end,
    })
}

/// Rotation of the first video track inside a `moov` box.
fn moov_rotation(file: &mut File, header: &BoxHeader) -> Option<i32> {
    let length = header.end.checked_sub(header.body)?.min(MAX_MOOV_BYTES);
    let mut payload = vec![0u8; usize::try_from(length).ok()?];
    file.seek(SeekFrom::Start(header.body)).ok()?;
    file.read_exact(&mut payload).ok()?;

    Boxes::new(&payload).find_map(|(kind, body)| match &kind {
        b"trak" => track_rotation(body),
        _ => None,
    })
}

/// Rotation of one `trak`, provided its `hdlr` says it carries video.
fn track_rotation(body: &[u8]) -> Option<i32> {
    let (mut rotation, mut is_video) = (None, false);
    for (kind, payload) in Boxes::new(body) {
        match &kind {
            b"tkhd" => rotation = tkhd_rotation(payload),
            b"mdia" => is_video = is_video_track(payload),
            _ => {}
        }
    }
    if is_video { rotation } else { None }
}

/// Whether an `mdia` box declares the `vide` handler.
fn is_video_track(body: &[u8]) -> bool {
    Boxes::new(body)
        .find_map(|(kind, payload)| match &kind {
            // 4 bytes of FullBox header, 4 bytes of `pre_defined`, then the
            // handler type.
            b"hdlr" => Some(payload.get(8..12) == Some(&b"vide"[..])),
            _ => None,
        })
        .unwrap_or(false)
}

/// Clockwise rotation encoded in a `tkhd` matrix.
fn tkhd_rotation(body: &[u8]) -> Option<i32> {
    // The 3x3 display matrix follows a version-dependent run of timestamps.
    let matrix = if body.first() == Some(&1) { 52 } else { 40 };
    let a: [u8; 4] = body.get(matrix..matrix + 4)?.try_into().ok()?;
    let b: [u8; 4] = body.get(matrix + 4..matrix + 8)?.try_into().ok()?;
    let degrees = f64::from(i32::from_be_bytes(b))
        .atan2(f64::from(i32::from_be_bytes(a)))
        .to_degrees()
        .round() as i32;
    Some(normalize_rotation(degrees))
}

/// The child boxes of an in-memory box payload, as `(kind, payload)`.
///
/// Iteration stops silently at the first truncated or impossible size.
struct Boxes<'a> {
    data: &'a [u8],
}

impl<'a> Boxes<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data }
    }
}

impl<'a> Iterator for Boxes<'a> {
    type Item = ([u8; 4], &'a [u8]);

    fn next(&mut self) -> Option<Self::Item> {
        let data = self.data;
        let head: [u8; 8] = data.get(..8)?.try_into().ok()?;
        let kind = [head[4], head[5], head[6], head[7]];
        let (size, header) = match u32::from_be_bytes([head[0], head[1], head[2], head[3]]) {
            0 => (data.len(), 8usize),
            1 => {
                let large: [u8; 8] = data.get(8..16)?.try_into().ok()?;
                (usize::try_from(u64::from_be_bytes(large)).ok()?, 16)
            }
            size => (usize::try_from(size).ok()?, 8),
        };
        if size < header || size > data.len() {
            self.data = &[];
            return None;
        }
        self.data = &data[size..];
        Some((kind, &data[header..size]))
    }
}

fn pixel_shape(video: &Json) -> f64 {
    let shape = video["sample_aspect_ratio"].as_str().unwrap_or_default();
    let parts = shape.split_once(':');
    match parts.map(|(width, height)| (width.parse::<f64>(), height.parse::<f64>())) {
        Some((Ok(width), Ok(height))) if width > 0.0 && height > 0.0 => width / height,
        _ => 1.0,
    }
}

fn is_sideways(video: &Json) -> bool {
    stream_rotation(video)
        .is_some_and(|degrees| matches!(normalize_rotation(degrees.round() as i32), 90 | 270))
}

#[derive(Debug)]
enum ProbeOutcome {
    Ok(Json),
    /// `ffprobe` ran and rejected the file as corrupt or unsupported.
    Rejected,
    /// `ffprobe` could not be launched (missing) or timed out.
    Unavailable,
}

fn ffprobe_with(program: &str, path: &Path, timeout: Duration) -> ProbeOutcome {
    let mut cmd = Command::new(program);
    cmd.args([
        "-v",
        "error",
        "-print_format",
        "json",
        "-show_format",
        "-show_streams",
    ])
    .arg(path);

    let output = match run_command_with_timeout(cmd, timeout) {
        Ok(output) => output,
        Err(_) => return ProbeOutcome::Unavailable,
    };
    if !output.status.success() {
        return ProbeOutcome::Rejected;
    }
    match serde_json::from_slice(&output.stdout) {
        Ok(json) => ProbeOutcome::Ok(json),
        Err(_) => ProbeOutcome::Rejected,
    }
}

fn ffprobe_outcome(path: &Path) -> ProbeOutcome {
    ffprobe_with("ffprobe", path, FFPROBE_TIMEOUT)
}

fn ffprobe(path: &Path) -> Option<Json> {
    match ffprobe_outcome(path) {
        ProbeOutcome::Ok(json) => Some(json),
        ProbeOutcome::Rejected | ProbeOutcome::Unavailable => None,
    }
}

fn json_u32(value: &Json) -> u32 {
    value
        .as_u64()
        .map_or(0, |value| u32::try_from(value).unwrap_or(u32::MAX))
}

/// A JSON number, or a string that spells one, as `f64`.
fn json_f64(value: &Json) -> Option<f64> {
    let parsed = match value {
        Json::Number(number) => number.as_f64()?,
        Json::String(text) => text.trim().parse::<f64>().ok()?,
        _ => return None,
    };
    parsed.is_finite().then_some(parsed)
}

fn json_millis(value: &Json) -> Option<u64> {
    let seconds = json_f64(value)?;
    if seconds < 0.0 {
        return None;
    }
    Some((seconds * 1000.0).round() as u64)
}

#[cfg(test)]
mod tests {
    use exif::experimental::Writer;
    use exif::{Field, Rational};
    use serde_json::json;

    use super::*;

    fn blank_item(kind: MediaKind) -> MediaItem {
        let file = FoundFile {
            rel_path: "trips/missing.file".to_owned(),
            kind,
            size_bytes: 5,
            mtime_ns: -1,
        };
        build_item(Path::new("/nonexistent"), &file).0
    }

    fn with_exif(fields: &[(Tag, ExifValue)]) -> MediaItem {
        let fields: Vec<Field> = fields
            .iter()
            .map(|(tag, value)| Field {
                tag: *tag,
                ifd_num: In::PRIMARY,
                value: value.clone(),
            })
            .collect();
        let mut writer = Writer::new();
        fields.iter().for_each(|field| writer.push_field(field));
        let mut tiff = std::io::Cursor::new(Vec::new());
        writer.write(&mut tiff, false).expect("write exif");
        let exif = ExifReader::new().read_raw(tiff.into_inner());
        let mut item = blank_item(MediaKind::Photo);
        apply_exif(&mut item, &exif.expect("read exif"));
        item
    }

    fn ascii(text: &str) -> ExifValue {
        ExifValue::Ascii(vec![text.as_bytes().to_vec()])
    }

    fn rational(num: u32, denom: u32) -> ExifValue {
        ExifValue::Rational(vec![Rational { num, denom }])
    }

    #[test]
    fn unreadable_files_keep_what_stat_tells() {
        let item = blank_item(MediaKind::Photo);
        assert_eq!((item.folder.as_str(), item.size_bytes), ("trips", 5));
        assert_eq!((item.width, item.height, item.orientation), (0, 0, 1));
        assert_eq!(
            item.taken_at,
            wall_clock_time(-1),
            "rounded down, also before 1970"
        );
    }

    #[test]
    fn exif_fields_fill_the_item() {
        let item = with_exif(&[
            (Tag::Orientation, ExifValue::Short(vec![6])),
            (Tag::DateTime, ascii("2025:01:01 00:00:00")),
            (Tag::DateTimeOriginal, ascii("2024:05:17 10:11:12")),
            (Tag::Make, ascii("Google\0\0")),
            (Tag::Model, ascii(" Pixel 9 Pro ")),
            (Tag::LensModel, ascii("   ")),
            (Tag::FocalLength, rational(690, 100)),
            (Tag::FNumber, rational(168, 100)),
            (Tag::ExposureTime, rational(1, 250)),
            (Tag::PhotographicSensitivity, ExifValue::Short(vec![400])),
        ]);
        assert_eq!(item.orientation, 6);
        assert_eq!(item.taken_at, 1_715_940_672);
        assert_eq!(item.camera_make.as_deref(), Some("Google"));
        assert_eq!(item.camera_model.as_deref(), Some("Pixel 9 Pro"));
        assert_eq!(item.lens_model, None);
        assert_eq!(item.focal_length.as_deref(), Some("6.9 mm"));
        assert_eq!(item.aperture.as_deref(), Some("f/1.7"));
        assert_eq!(item.exposure.as_deref(), Some("1/250 s"));
        assert_eq!(item.iso, Some(400));
    }

    #[test]
    fn broken_exif_fields_are_skipped() {
        let item = with_exif(&[
            (Tag::Orientation, ExifValue::Short(vec![99])),
            (Tag::DateTimeOriginal, ascii("0000:00:00 00:00:00")),
            (Tag::DateTime, ascii("2024:05:17 10:11:12")),
            (Tag::FocalLength, rational(5, 0)),
            (Tag::FNumber, rational(0, 1)),
            (Tag::ExposureTime, rational(2, 1)),
        ]);
        assert_eq!(item.orientation, 8);
        assert_eq!(item.taken_at, 1_715_940_672, "the next valid date is used");
        assert_eq!((item.focal_length, item.aperture), (None, None));
        assert_eq!(item.exposure.as_deref(), Some("2 s"));
    }

    fn with_probe(probe: Json) -> (u32, u32, Option<u64>) {
        let mut item = blank_item(MediaKind::Video);
        apply_probe(&mut item, &probe);
        (item.width, item.height, item.duration_ms)
    }

    #[test]
    fn video_streams_give_display_size_and_duration() {
        let cover = json!({
            "codec_type": "video", "width": 300, "height": 300,
            "disposition": { "attached_pic": 1 }
        });
        let sound = json!({ "codec_type": "audio", "duration": "9.0" });
        let video = json!({
            "codec_type": "video", "width": 1920, "height": 1080, "duration": "2.5"
        });
        let mut portrait = video.clone();
        portrait["side_data_list"] = json!([{ "rotation": -90 }]);
        let mut upside_down = video.clone();
        upside_down["side_data_list"] = json!([{ "rotation": 180 }]);

        let mut stretched = portrait.clone();
        stretched["width"] = json!(1440);
        stretched["sample_aspect_ratio"] = json!("4:3");
        let mut unknown = video.clone();
        unknown["sample_aspect_ratio"] = json!("0:1");

        let streams = |video: Json| json!({ "streams": [cover, sound, video] });
        assert_eq!(with_probe(streams(video)), (1920, 1080, Some(2500)));
        assert_eq!(with_probe(streams(portrait)), (1080, 1920, Some(2500)));
        assert_eq!(with_probe(streams(upside_down)), (1920, 1080, Some(2500)));
        assert_eq!(with_probe(streams(stretched)), (1080, 1920, Some(2500)));
        assert_eq!(with_probe(streams(unknown)), (1920, 1080, Some(2500)));

        let container = json!({ "streams": [cover], "format": { "duration": "61.0" } });
        assert_eq!(with_probe(container), (0, 0, Some(61_000)));
        assert_eq!(with_probe(json!({})), (0, 0, None));
    }

    #[test]
    fn parses_exif_datetimes() {
        // 2024-05-17T10:11:12Z
        assert_eq!(
            exif_datetime_to_unix("2024:05:17 10:11:12"),
            Some(1_715_940_672)
        );
        assert_eq!(exif_datetime_to_unix("1970:01:01 00:00:00"), Some(0));
        let pre_epoch = exif_datetime_to_unix("1965:03:04 12:00:00").expect("pre-1970 date");
        assert!(pre_epoch < 0);
        assert_eq!(exif_datetime_to_unix("0000:00:00 00:00:00"), None);
        assert_eq!(exif_datetime_to_unix("garbage"), None);
    }

    #[test]
    fn formats_exposure_times_accurately() {
        assert_eq!(format_exposure(2.0), "2 s");
        assert_eq!(format_exposure(1.0), "1 s");
        assert_eq!(format_exposure(0.8), "0.8 s");
        assert_eq!(format_exposure(0.6), "0.6 s");
        assert_eq!(format_exposure(0.3), "0.3 s");
        assert_eq!(format_exposure(0.25), "1/4 s");
        assert_eq!(format_exposure(1.0 / 250.0), "1/250 s");
    }

    #[test]
    fn partial_exif_with_trailing_error_still_keeps_valid_fields() {
        // Construct a minimal JPEG with an EXIF APP1 block containing valid
        // DateTimeOriginal and Model fields, followed by a truncated entry.
        let mut tiff = Vec::new();
        // Big-endian TIFF header, IFD0 at offset 8.
        tiff.extend_from_slice(b"MM\x00\x2a\x00\x00\x00\x08");
        // IFD0: 2 entries (Model = "TestCam\0", plus a truncated entry pointing past EOF).
        tiff.extend_from_slice(&2u16.to_be_bytes());
        // Entry 1: Tag::Model (0x0110), ASCII (2), count 8, offset 38.
        tiff.extend_from_slice(&0x0110u16.to_be_bytes());
        tiff.extend_from_slice(&2u16.to_be_bytes());
        tiff.extend_from_slice(&8u32.to_be_bytes());
        tiff.extend_from_slice(&38u32.to_be_bytes());
        // Entry 2: Tag::ImageDescription (0x010e), ASCII (2), count 999 (truncated!), offset 500.
        tiff.extend_from_slice(&0x010eu16.to_be_bytes());
        tiff.extend_from_slice(&2u16.to_be_bytes());
        tiff.extend_from_slice(&999u32.to_be_bytes());
        tiff.extend_from_slice(&500u32.to_be_bytes());
        // Next IFD offset: 0.
        tiff.extend_from_slice(&0u32.to_be_bytes());
        // Offset 38: "TestCam\0"
        tiff.extend_from_slice(b"TestCam\0");

        let mut jpeg = Vec::new();
        jpeg.extend_from_slice(&[0xFF, 0xD8, 0xFF, 0xE1]);
        let app1_len = (2 + 6 + tiff.len()) as u16;
        jpeg.extend_from_slice(&app1_len.to_be_bytes());
        jpeg.extend_from_slice(b"Exif\0\0");
        jpeg.extend_from_slice(&tiff);
        jpeg.extend_from_slice(&[0xFF, 0xD9]);

        let path =
            std::env::temp_dir().join(format!("diascope-partial-exif-{}.jpg", std::process::id()));
        std::fs::write(&path, &jpeg).expect("write jpeg");
        let exif = read_exif(&path).expect("partial exif should still be recovered");
        let _ = std::fs::remove_file(&path);
        let mut item = blank_item(MediaKind::Photo);
        apply_exif(&mut item, &exif);
        assert_eq!(item.camera_model.as_deref(), Some("TestCam"));
    }

    #[test]
    fn missing_ffprobe_is_marked_unavailable() {
        let outcome = ffprobe_with(
            "diascope-nonexistent-ffprobe-binary",
            Path::new("clip.mp4"),
            Duration::from_secs(1),
        );
        assert!(matches!(outcome, ProbeOutcome::Unavailable));
    }

    #[test]
    fn formats_exif_numbers() {
        assert_eq!(fmt_decimal(35.0, 1), "35");
        assert_eq!(fmt_decimal(1.8, 1), "1.8");
        assert_eq!(fmt_decimal(2.0, 2), "2");
    }
}
