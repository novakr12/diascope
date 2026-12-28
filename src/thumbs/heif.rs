use std::fs::File;
use std::io::{BufReader, ErrorKind, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use image::{DynamicImage, GrayImage, RgbImage};
use jpeg_decoder::PixelFormat;

use super::ThumbSize;
use crate::scanner::run_command_cancellable;

const PHOTO: &str = "photo.jpg";
const FIRST_PHOTO: &str = "photo-1.jpg";
const THUMB: &str = "thumb.png";
/// Most bytes of a `meta` box read into memory, so a corrupted file cannot
/// make the scan allocate without bound.
const MAX_META_BYTES: u64 = 16 << 20;

struct Folder(PathBuf);

impl Folder {
    fn new() -> std::io::Result<Self> {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        loop {
            let ticket = COUNTER.fetch_add(1, Ordering::Relaxed);
            let name = format!("diascope-heif-{}-{ticket}", std::process::id());
            let path = std::env::temp_dir().join(name);
            match create_private(&path) {
                Err(err) if err.kind() == ErrorKind::AlreadyExists => {}
                created => return created.map(|()| Self(path)),
            }
        }
    }
}

#[cfg(unix)]
fn create_private(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().mode(0o700).create(path)
}

#[cfg(not(unix))]
fn create_private(path: &Path) -> std::io::Result<()> {
    std::fs::create_dir(path)
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Display dimensions of an HEIF/HEIC/AVIF photo, read from the headers alone.
///
/// The ISO BMFF boxes are walked with seeks, so the multi-megabyte `mdat` box
/// that Samsung and other cameras put in front of `meta` costs nothing, and
/// 64-bit `largesize` boxes are understood.
pub(crate) fn dimensions(path: &Path) -> Option<(u32, u32)> {
    if let Some(size) = bmff_dimensions(path) {
        return Some(size);
    }
    fallback_dimensions(path)
}

/// Fallback for the containers the box walk does not recognise.
fn fallback_dimensions(path: &Path) -> Option<(u32, u32)> {
    let size = imagesize::size(path).ok()?;
    let width = u32::try_from(size.width).ok()?;
    let height = u32::try_from(size.height).ok()?;
    (width > 0 && height > 0).then_some((width, height))
}

fn bmff_dimensions(path: &Path) -> Option<(u32, u32)> {
    let mut file = File::open(path).ok()?;
    let file_end = file.metadata().ok()?.len();
    let mut offset = 0u64;
    while offset + 8 <= file_end {
        let header = read_header(&mut file, offset, file_end)?;
        if &header.kind == b"meta" {
            return meta_dimensions(&mut file, &header);
        }
        offset = header.end;
    }
    None
}

/// Offset and kind of one ISO BMFF box.
struct Header {
    kind: [u8; 4],
    /// Offset of the first payload byte.
    body: u64,
    /// Offset of the first byte after the box.
    end: u64,
}

/// Read the box header at `offset`, honouring 64-bit `largesize` boxes.
fn read_header(file: &mut File, offset: u64, file_end: u64) -> Option<Header> {
    file.seek(SeekFrom::Start(offset)).ok()?;
    let mut head = [0u8; 8];
    file.read_exact(&mut head).ok()?;
    let kind = [head[4], head[5], head[6], head[7]];
    let (size, header) = match u32::from_be_bytes([head[0], head[1], head[2], head[3]]) {
        0 => (file_end.checked_sub(offset)?, 8),
        1 => {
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
    if end > file_end {
        return None;
    }
    Some(Header {
        kind,
        body: offset + header,
        end,
    })
}

/// Read the `meta` box: its `pitm` names the primary item, its `iprp` carries
/// the sizes, rotations and crop apertures of every item.
fn meta_dimensions(file: &mut File, header: &Header) -> Option<(u32, u32)> {
    let length = header.end.checked_sub(header.body)?.min(MAX_META_BYTES);
    let mut payload = vec![0u8; usize::try_from(length).ok()?];
    file.seek(SeekFrom::Start(header.body)).ok()?;
    file.read_exact(&mut payload).ok()?;

    // `meta` is a FullBox, so its own version and flags come before its boxes.
    let mut primary = None;
    let mut properties = Vec::new();
    let mut links = Vec::new();
    for (kind, body) in Boxes::new(payload.get(4..)?) {
        match &kind {
            b"pitm" => primary = primary_item(body),
            b"iprp" => image_properties(body, &mut properties, &mut links),
            _ => {}
        }
    }

    let linked = primary
        .map(|item| linked_properties(&links, &properties, item))
        .unwrap_or_default();
    let chosen = if linked
        .iter()
        .any(|property| matches!(**property, Property::Size(..)))
    {
        linked
    } else {
        // No primary item, or one that declares no size: trust the largest
        // size in `ipco`, which is the whole image rather than one of its tiles.
        largest_properties(&links, &properties)
    };
    size_of(&chosen)
}

/// One property of an `ipco` box.
#[derive(Clone, Copy)]
enum Property {
    /// `ispe`: image spatial extents.
    Size(u32, u32),
    /// `irot`: clockwise rotation in multiples of 90 degrees.
    Rotation(u8),
    /// `clap`: clean aperture, already resolved to whole pixels.
    Aperture(u32, u32),
    /// Any other property; kept only so the 1-based indices still line up.
    Other,
}

/// Turn the properties of one item into the dimensions it is shown at.
fn size_of(properties: &[&Property]) -> Option<(u32, u32)> {
    let (mut dimensions, mut rotation, mut aperture) = (None, 0, None);
    for property in properties {
        match **property {
            Property::Size(width, height) => dimensions = Some((width, height)),
            Property::Rotation(angle) => rotation = angle,
            Property::Aperture(width, height) => aperture = Some((width, height)),
            Property::Other => {}
        }
    }
    let (mut width, mut height) = aperture.or(dimensions)?;
    if matches!(rotation, 1 | 3) {
        (width, height) = (height, width);
    }
    (width > 0 && height > 0).then_some((width, height))
}

/// The properties `ipma` associates with `item`, in declaration order.
fn linked_properties<'a>(
    links: &[(u32, u16)],
    properties: &'a [Property],
    item: u32,
) -> Vec<&'a Property> {
    links
        .iter()
        .filter(|(linked, _)| *linked == item)
        .filter_map(|(_, index)| properties.get(usize::from(*index).checked_sub(1)?))
        .collect()
}

/// The properties of the item that declares the largest size.
fn largest_properties<'a>(links: &[(u32, u16)], properties: &'a [Property]) -> Vec<&'a Property> {
    let largest = properties
        .iter()
        .enumerate()
        .filter_map(|(position, property)| match *property {
            Property::Size(width, height) => Some((u64::from(width) * u64::from(height), position)),
            _ => None,
        })
        .max_by_key(|(area, _)| *area)
        .map(|(_, position)| position);
    let Some(position) = largest else {
        return Vec::new();
    };
    links
        .iter()
        .find(|(_, linked)| usize::from(*linked) == position + 1)
        .map(|(item, _)| linked_properties(links, properties, *item))
        .unwrap_or_else(|| properties.get(position).into_iter().collect())
}

/// `pitm`: the item that holds the image, as opposed to its tiles.
fn primary_item(body: &[u8]) -> Option<u32> {
    let mut cursor = Cursor::new(body);
    let version = cursor.u8()?;
    cursor.take(3)?;
    if version == 0 {
        cursor.u16().map(u32::from)
    } else {
        cursor.u32()
    }
}

fn image_properties(body: &[u8], properties: &mut Vec<Property>, links: &mut Vec<(u32, u16)>) {
    for (kind, payload) in Boxes::new(body) {
        match &kind {
            b"ipco" => {
                for (kind, payload) in Boxes::new(payload) {
                    properties.push(property(&kind, payload).unwrap_or(Property::Other));
                }
            }
            b"ipma" => associations(payload, links),
            _ => {}
        }
    }
}

fn property(kind: &[u8; 4], body: &[u8]) -> Option<Property> {
    let mut cursor = Cursor::new(body);
    match kind {
        b"ispe" => {
            cursor.take(4)?;
            Some(Property::Size(cursor.u32()?, cursor.u32()?))
        }
        b"irot" => Some(Property::Rotation(cursor.u8()? & 3)),
        b"clap" => clean_aperture(&mut cursor),
        _ => None,
    }
}

/// `clap`: `widthN/widthD` and `heightN/heightD` crop the image slightly.
fn clean_aperture(cursor: &mut Cursor<'_>) -> Option<Property> {
    let mut values = [0i32; 8];
    for value in &mut values {
        *value = cursor.i32()?;
    }
    let [
        width_numerator,
        width_denominator,
        height_numerator,
        height_denominator,
        ..,
    ] = values;
    if width_denominator <= 0 || height_denominator <= 0 {
        return None;
    }
    Some(Property::Aperture(
        ratio(width_numerator, width_denominator)?,
        ratio(height_numerator, height_denominator)?,
    ))
}

/// A positive rational dimension, rounded to the nearest whole pixel.
fn ratio(numerator: i32, denominator: i32) -> Option<u32> {
    let numerator = u32::try_from(numerator).ok()?;
    let denominator = u32::try_from(denominator).ok()?;
    if denominator == 0 {
        return None;
    }
    let rounded = (u64::from(numerator) + u64::from(denominator) / 2) / u64::from(denominator);
    let rounded = u32::try_from(rounded).ok()?;
    (rounded > 0).then_some(rounded)
}

/// `ipma`: which properties belong to which item.
///
/// Parsing stops at the first truncated entry; whatever was understood stays.
fn associations(body: &[u8], links: &mut Vec<(u32, u16)>) {
    let mut cursor = Cursor::new(body);
    let mut parse = |cursor: &mut Cursor<'_>| -> Option<()> {
        let version = cursor.u8()?;
        let flags = cursor.take(3)?;
        let wide = flags.get(2).is_some_and(|byte| byte & 1 != 0);
        let entries = cursor.u32()?;
        for _ in 0..entries {
            let item = if version < 1 {
                u32::from(cursor.u16()?)
            } else {
                cursor.u32()?
            };
            let count = cursor.u8()?;
            for _ in 0..count {
                let index = if wide {
                    cursor.u16()? & 0x7FFF
                } else {
                    u16::from(cursor.u8()? & 0x7F)
                };
                links.push((item, index));
            }
        }
        Some(())
    };
    parse(&mut cursor);
}

/// The child boxes of an in-memory box payload, as `(kind, body)`.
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

/// A bounds-checked reader for big-endian box fields.
struct Cursor<'a> {
    data: &'a [u8],
    position: usize,
}

impl<'a> Cursor<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, position: 0 }
    }

    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let end = self.position.checked_add(count)?;
        let bytes = self.data.get(self.position..end)?;
        self.position = end;
        Some(bytes)
    }

    fn u8(&mut self) -> Option<u8> {
        self.take(1)?.first().copied()
    }

    fn u16(&mut self) -> Option<u16> {
        let bytes: [u8; 2] = self.take(2)?.try_into().ok()?;
        Some(u16::from_be_bytes(bytes))
    }

    fn u32(&mut self) -> Option<u32> {
        let bytes: [u8; 4] = self.take(4)?.try_into().ok()?;
        Some(u32::from_be_bytes(bytes))
    }

    fn i32(&mut self) -> Option<i32> {
        let bytes: [u8; 4] = self.take(4)?.try_into().ok()?;
        Some(i32::from_be_bytes(bytes))
    }
}

/// Whether `heif-thumbnailer` (libheif) is installed, probed once per process.
///
/// Started without arguments it prints its usage and exits at once, so `status`
/// is `Ok` with a non-zero code when the program exists and `Err(NotFound)`
/// when it does not.
pub(super) fn has_thumbnailer() -> bool {
    static HAS_THUMBNAILER: OnceLock<bool> = OnceLock::new();
    *HAS_THUMBNAILER.get_or_init(|| {
        let mut command = Command::new("heif-thumbnailer");
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(
            &mut command,
            crate::CREATE_NO_WINDOW,
        );
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok()
    })
}

/// Decode an HEIC or AVIF photo with the installed external decoder.
///
/// Grid thumbnails come from the JPEG that libheif keeps inside the file, which
/// `heif-thumbnailer` copies out in about 50 ms; lightbox ones are rendered by
/// the same program straight from the primary image, scaled in memory. A full
/// decode is far more expensive, so its output is read back with the DCT scaler
/// and a 200MP frame is never allocated whole.
pub(super) fn decode(
    path: &Path,
    size: ThumbSize,
    timeout: Duration,
    cancel: &AtomicBool,
) -> Result<DynamicImage, String> {
    let cannot = |reason: &str| format!("cannot decode {}: {reason}", path.display());
    // `heif-thumbnailer` copies the JPEG that libheif keeps inside the file in
    // about 50 ms, and with `-p` it renders the primary image instead, scaling
    // it in memory. That is three times faster than `heif-dec` writing a full
    // 200MP JPEG to disk, and it never upscales a smaller photo. `Original`
    // still needs more pixels than the thumbnailer offers.
    let thumbnail = matches!(size, ThumbSize::Sm | ThumbSize::Lg)
        .then_some(size)
        .filter(|_| has_thumbnailer() && !cancel.load(Ordering::Relaxed));
    if let Some(size) = thumbnail {
        let folder = Folder::new().map_err(|err| cannot(&err.to_string()))?;
        let mut command = Command::new("heif-thumbnailer");
        if size == ThumbSize::Lg {
            command.arg("-p");
        }
        command
            .arg("-s")
            .arg(size.max_edge().to_string())
            .arg(path)
            .arg(folder.0.join(THUMB));
        match run_command_cancellable(command, timeout, cancel) {
            Err(err) if err.kind() == ErrorKind::Interrupted => {
                return Err(cannot("cancelled"));
            }
            Ok(output) if output.status.success() => {
                let photo = image::open(folder.0.join(THUMB))
                    .ok()
                    .filter(|photo| photo.width() > 0 && photo.height() > 0);
                if let Some(photo) = photo {
                    return Ok(photo);
                }
            }
            _ => {}
        }
    }

    let expected = dimensions(path);
    let mut is_installed = false;
    for program in ["heif-dec", "heif-convert", "ffmpeg"] {
        if cancel.load(Ordering::Relaxed) {
            return Err(cannot("cancelled"));
        }
        let folder = Folder::new().map_err(|err| cannot(&err.to_string()))?;
        let mut command = Command::new(program);
        if program == "ffmpeg" {
            command
                .args(["-loglevel", "error", "-threads", "2", "-i"])
                .arg(path)
                .args(["-frames:v", "1", "-q:v", "2"]);
        } else if program == "heif-dec" {
            // `--quiet` keeps the progress bar off stdout, and a fixed tile
            // count stops concurrent decodes from starting a thread per core;
            // four tiles are still much faster than two on a 200MP photo.
            command
                .args(["--quiet", "--tile-threads", "4", "-q", "85"])
                .arg(path);
        } else {
            command.args(["-q", "95"]).arg(path);
        }
        command.arg(folder.0.join(PHOTO));
        match run_command_cancellable(command, timeout, cancel) {
            Err(err) if err.kind() == ErrorKind::NotFound => continue,
            _ => is_installed = true,
        }
        let photo = [PHOTO, FIRST_PHOTO].iter().find_map(|name| {
            open_decoded(&folder.0.join(name), program, expected, size.max_edge())
        });
        if let Some(photo) = photo {
            return Ok(photo);
        }
    }
    Err(cannot(if is_installed {
        "the installed heif-dec or ffmpeg cannot read this photo"
    } else {
        "install heif-dec (libheif) or ffmpeg 8.1 or newer for HEIC and AVIF photos"
    }))
}

/// Read back the photo a decoder wrote, scaled to fit `max_edge`.
///
/// The DCT scaler is tried first: it decodes only the coefficients of a grid
/// matching the thumbnail, where `image::open` would allocate the full 600 MB
/// frame before any resizing.
fn open_decoded(
    file_path: &Path,
    program: &str,
    expected: Option<(u32, u32)>,
    max_edge: u32,
) -> Option<DynamicImage> {
    if let Some(photo) = read_scaled_jpeg(file_path, program, expected, max_edge) {
        return Some(photo);
    }
    image::open(file_path)
        .ok()
        .filter(|photo| decoded_whole_dims(program, expected, (photo.width(), photo.height())))
}

/// Decode the JPEG with the DCT scaler, which keeps only the grid that fits
/// `max_edge` in memory.
fn read_scaled_jpeg(
    file_path: &Path,
    program: &str,
    expected: Option<(u32, u32)>,
    max_edge: u32,
) -> Option<DynamicImage> {
    let file = File::open(file_path).ok()?;
    let mut decoder = jpeg_decoder::Decoder::new(BufReader::new(file));
    decoder.read_info().ok()?;
    let info = decoder.info()?;
    let (source_width, source_height, pixel_format) = (info.width, info.height, info.pixel_format);
    // `ffmpeg` may stop at one tile, so it is judged by the size of the whole
    // photo, before any scaling.
    if !decoded_whole_dims(
        program,
        expected,
        (u32::from(source_width), u32::from(source_height)),
    ) {
        return None;
    }
    if !matches!(pixel_format, PixelFormat::RGB24 | PixelFormat::L8) {
        return None;
    }
    let edge = u16::try_from(max_edge).unwrap_or(u16::MAX);
    if source_width >= source_height && source_width > edge {
        let _ = decoder.scale(edge, u16::MAX);
    } else if source_height > edge {
        let _ = decoder.scale(u16::MAX, edge);
    }
    let bytes = decoder.decode().ok()?;
    let info = decoder.info()?;
    let (width, height) = (u32::from(info.width), u32::from(info.height));
    match info.pixel_format {
        PixelFormat::L8 => GrayImage::from_raw(width, height, bytes).map(DynamicImage::ImageLuma8),
        _ => RgbImage::from_raw(width, height, bytes).map(DynamicImage::ImageRgb8),
    }
}

/// libheif stitches tiles and applies `irot` and `clap` itself, so its output
/// can be trusted as it is. `ffmpeg` may stop at a single tile, so it is only
/// accepted when the frame is the size of the whole photo.
fn decoded_whole_dims(program: &str, expected: Option<(u32, u32)>, found: (u32, u32)) -> bool {
    if program != "ffmpeg" {
        return true;
    }
    let Some((width, height)) = expected else {
        return true;
    };
    found == (width, height) || found == (height, width)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A box with the usual 8-byte header.
    fn boxed(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let size = u32::try_from(body.len() + 8).expect("box size");
        let mut out = size.to_be_bytes().to_vec();
        out.extend_from_slice(kind);
        out.extend_from_slice(body);
        out
    }

    /// A box with a 64-bit `largesize` header (`size == 1`), as Samsung and
    /// other cameras write them.
    fn large_box(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let size = u64::try_from(body.len() + 16).expect("box size");
        let mut out = 1u32.to_be_bytes().to_vec();
        out.extend_from_slice(kind);
        out.extend_from_slice(&size.to_be_bytes());
        out.extend_from_slice(body);
        out
    }

    /// A FullBox with the usual 8-byte header and a zero version and flags.
    fn full_box(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut payload = vec![0u8; 4];
        payload.extend_from_slice(body);
        boxed(kind, &payload)
    }

    fn ispe(width: u32, height: u32) -> Vec<u8> {
        let mut body = width.to_be_bytes().to_vec();
        body.extend_from_slice(&height.to_be_bytes());
        full_box(b"ispe", &body)
    }

    /// A Samsung-style file: a 64-bit `mdat` box in front of `meta`, which
    /// describes a 512x512 tile and a 2633x3510 primary image, rotated by
    /// `rotation` quarter turns when that is not zero.
    fn samsung_heic(rotation: u8) -> Vec<u8> {
        let mut ipco_body = Vec::new();
        ipco_body.extend(ispe(512, 512));
        ipco_body.extend(ispe(2633, 3510));
        ipco_body.extend(boxed(b"irot", &[rotation]));

        let associated: &[u8] = if rotation == 0 { &[2] } else { &[2, 3] };
        let mut ipma_body = 1u32.to_be_bytes().to_vec();
        ipma_body.extend_from_slice(&1u16.to_be_bytes());
        ipma_body.push(u8::try_from(associated.len()).expect("associations"));
        ipma_body.extend_from_slice(associated);

        let mut iprp_body = boxed(b"ipco", &ipco_body);
        iprp_body.extend(full_box(b"ipma", &ipma_body));
        let pitm_body = 1u16.to_be_bytes().to_vec();

        let mut meta_body = vec![0u8; 4];
        meta_body.extend(full_box(b"pitm", &pitm_body));
        meta_body.extend(boxed(b"iprp", &iprp_body));

        let mut file = boxed(b"ftyp", b"heic\0\0\0\0heic");
        file.extend(large_box(b"mdat", &[0u8; 64]));
        file.extend(boxed(b"meta", &meta_body));
        file
    }

    #[test]
    fn a_missing_or_broken_photo_is_an_error() {
        let folder = Folder::new().unwrap();
        let path = folder.0.join("broken.heic");
        assert!(
            decode(
                &path,
                ThumbSize::Lg,
                Duration::from_secs(20),
                &AtomicBool::new(false)
            )
            .is_err()
        );
        std::fs::write(&path, b"no photo").unwrap();
        assert!(
            decode(
                &path,
                ThumbSize::Lg,
                Duration::from_secs(20),
                &AtomicBool::new(false)
            )
            .is_err()
        );
    }

    #[test]
    fn a_64_bit_mdat_box_before_meta_does_not_hide_the_size() {
        let folder = Folder::new().unwrap();
        let path = folder.0.join("samsung.heic");
        std::fs::write(&path, samsung_heic(0)).unwrap();
        assert_eq!(dimensions(&path), Some((2633, 3510)));

        std::fs::write(&path, samsung_heic(1)).unwrap();
        assert_eq!(dimensions(&path), Some((3510, 2633)), "irot turns it");
    }
}
