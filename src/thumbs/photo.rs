use std::error::Error;
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use fast_image_resize::images::{TypedImage, TypedImageRef};
use fast_image_resize::pixels::{U8, U8x3};
use fast_image_resize::{PixelTrait, ResizeAlg, ResizeOptions, Resizer};
use image::codecs::jpeg::JpegEncoder;
use image::metadata::Orientation;
use image::{
    DynamicImage, GrayImage, ImageBuffer, ImageDecoder, ImageReader, Limits, Pixel, RgbImage, Rgba,
};
use jpeg_decoder::{CodingProcess, PixelFormat};

use super::ThumbSize;

const MAX_DECODE_BYTES: u64 = 2 << 30;
const MAX_PIXELS: u64 = 500_000_000;
const HEIF_TIMEOUT: Duration = Duration::from_secs(30);
const HEIF_BYTES_PER_PIXEL: u64 = 6;
/// Cost of an HEIC grid thumbnail: `heif-thumbnailer` copies the thumbnail
/// embedded in the file, so a 200MP photo costs about as much as a small JPEG
/// instead of the 1.1 GiB of a full decode. It is also charged for an HEIC
/// whose size the headers do not give, where the decoder has to be trusted.
const HEIF_THUMB_BYTES: u64 = 32 << 20;

pub(super) struct Photo {
    path: PathBuf,
    size: ThumbSize,
    target: (u32, u32),
    scaled: bool,
    heif: bool,
    pub cost: u64,
}

pub(crate) fn is_heif(path: &Path) -> bool {
    let extension = path.extension().and_then(|extension| extension.to_str());
    extension.is_some_and(|extension| {
        ["heic", "heif", "avif"]
            .iter()
            .any(|heif| extension.eq_ignore_ascii_case(heif))
    })
}

impl Photo {
    pub fn open(path: PathBuf, size: ThumbSize) -> Result<Self, String> {
        if is_heif(&path) {
            return Self::open_heif(path, size);
        }
        match open_scaled(&path, size) {
            Some(jpeg) if jpeg.cost <= MAX_DECODE_BYTES => Ok(Self {
                path,
                size,
                target: fit(jpeg.dimensions, size),
                scaled: true,
                heif: false,
                cost: jpeg.cost,
            }),
            _ => Self::open_unscaled(path, size),
        }
    }

    fn open_heif(path: PathBuf, size: ThumbSize) -> Result<Self, String> {
        let (target, cost) = match super::heif::dimensions(&path) {
            Some((width, height)) => {
                let area = pixels(width, height);
                if area > MAX_PIXELS {
                    let reason = format!("{width}x{height} is too large");
                    return Err(cannot_decode(&path, reason));
                }
                let cost = if matches!(size, ThumbSize::Sm) && super::heif::has_thumbnailer() {
                    // The embedded thumbnail is copied out of the file, so four
                    // 200MP grid tiles can be made at once.
                    HEIF_THUMB_BYTES
                } else {
                    let cost = area.saturating_mul(HEIF_BYTES_PER_PIXEL);
                    if cost > MAX_DECODE_BYTES {
                        let reason = format!("{width}x{height} is too large");
                        return Err(cannot_decode(&path, reason));
                    }
                    cost
                };
                (fit((width, height), size), cost)
            }
            // The size is unknown; let the decoder run and check its output.
            None => ((0, 0), HEIF_THUMB_BYTES),
        };
        Ok(Self {
            path,
            size,
            target,
            scaled: false,
            heif: true,
            cost,
        })
    }

    fn open_unscaled(path: PathBuf, size: ThumbSize) -> Result<Self, String> {
        let decoder = reader(&path)?
            .into_decoder()
            .map_err(|err| cannot_decode(&path, err))?;
        let (width, height) = decoder.dimensions();
        let cost = decoder.total_bytes().saturating_mul(2);
        if cost > MAX_DECODE_BYTES || pixels(width, height) > MAX_PIXELS {
            let reason = format!("{width}x{height} is too large");
            return Err(cannot_decode(&path, reason));
        }
        Ok(Self {
            path,
            size,
            target: fit((width, height), size),
            scaled: false,
            heif: false,
            cost,
        })
    }

    pub fn unscaled(self) -> Option<Result<Self, String>> {
        self.scaled
            .then(|| Self::open_unscaled(self.path, self.size))
    }

    pub fn render(&self, orientation: u16, cancel: &AtomicBool) -> Result<Vec<u8>, String> {
        let mut bytes = Vec::new();
        let encoder = JpegEncoder::new_with_quality(&mut bytes, self.size.jpeg_quality());
        self.upright(orientation, cancel)?
            .write_with_encoder(encoder)
            .map_err(|err| format!("cannot encode {}: {err}", self.path.display()))?;
        Ok(bytes)
    }

    pub fn upright(&self, orientation: u16, cancel: &AtomicBool) -> Result<DynamicImage, String> {
        let image = if self.heif {
            super::heif::decode(&self.path, self.size, HEIF_TIMEOUT, cancel)?
        } else if self.scaled {
            self.decode_scaled()?
        } else {
            reader(&self.path)?
                .decode()
                .map_err(|err| cannot_decode(&self.path, err))?
        };
        let target = if self.heif {
            // The decoder may rotate or crop the photo with `irot` or `clap`,
            // so its real size decides the target even when the header gave
            // dimensions.
            let (width, height) = (image.width(), image.height());
            if pixels(width, height) > MAX_PIXELS {
                let reason = format!("{width}x{height} is too large");
                return Err(cannot_decode(&self.path, reason));
            }
            fit((width, height), self.size)
        } else {
            self.target
        };
        let resized = match image {
            DynamicImage::ImageLuma8(gray) => {
                resize::<U8, _>(gray, target, self.size).map(DynamicImage::from)
            }
            image => {
                resize::<U8x3, _>(flatten_to_rgb(image), target, self.size).map(DynamicImage::from)
            }
        };
        let mut image =
            resized.map_err(|err| format!("cannot resize {}: {err}", self.path.display()))?;
        let orientation = u8::try_from(orientation)
            .ok()
            .and_then(Orientation::from_exif)
            .unwrap_or(Orientation::NoTransforms);
        image.apply_orientation(orientation);
        Ok(image)
    }

    fn decode_scaled(&self) -> Result<DynamicImage, String> {
        let changed = || cannot_decode(&self.path, "the file changed");
        let mut decoder = open_scaled(&self.path, self.size)
            .ok_or_else(changed)?
            .decoder;
        let bytes = decoder
            .decode()
            .map_err(|err| cannot_decode(&self.path, err))?;
        let info = decoder.info().ok_or_else(changed)?;
        let (width, height) = (u32::from(info.width), u32::from(info.height));
        match info.pixel_format {
            PixelFormat::L8 => {
                GrayImage::from_raw(width, height, bytes).map(DynamicImage::ImageLuma8)
            }
            _ => RgbImage::from_raw(width, height, bytes).map(DynamicImage::ImageRgb8),
        }
        .ok_or_else(changed)
    }
}

struct ScaledJpeg {
    decoder: jpeg_decoder::Decoder<BufReader<File>>,
    dimensions: (u32, u32),
    cost: u64,
}

fn open_scaled(path: &Path, size: ThumbSize) -> Option<ScaledJpeg> {
    let mut decoder = jpeg_decoder::Decoder::new(BufReader::new(File::open(path).ok()?));
    decoder.read_info().ok()?;
    let info = decoder.info()?;
    let dimensions = (u32::from(info.width), u32::from(info.height));
    let full_size = pixels(dimensions.0, dimensions.1);
    if !matches!(info.pixel_format, PixelFormat::L8 | PixelFormat::RGB24) || full_size > MAX_PIXELS
    {
        return None;
    }

    let edge = size.max_edge() as u16;
    let (width, height) = if info.width >= info.height {
        decoder.scale(edge, u16::MAX)
    } else {
        decoder.scale(u16::MAX, edge)
    }
    .ok()?;

    let mut cost = pixels(width.into(), height.into()) * 6;
    if info.coding_process == CodingProcess::DctProgressive {
        cost += full_size * 6;
    }
    Some(ScaledJpeg {
        decoder,
        dimensions,
        cost,
    })
}

fn pixels(width: u32, height: u32) -> u64 {
    u64::from(width) * u64::from(height)
}

fn fit((width, height): (u32, u32), size: ThumbSize) -> (u32, u32) {
    let edge = size.max_edge();
    let longest = width.max(height);
    if longest <= edge {
        return (width, height);
    }
    let side = |side: u32| {
        let side = f64::from(side) * f64::from(edge) / f64::from(longest);
        (side.round() as u32).max(1)
    };
    (side(width), side(height))
}

fn reader(path: &Path) -> Result<ImageReader<BufReader<File>>, String> {
    let mut reader = ImageReader::open(path)
        .and_then(ImageReader::with_guessed_format)
        .map_err(|err| format!("cannot read {}: {err}", path.display()))?;
    let mut limits = Limits::default();
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    reader.limits(limits);
    Ok(reader)
}

fn cannot_decode(path: &Path, reason: impl std::fmt::Display) -> String {
    format!("cannot decode {}: {reason}", path.display())
}

fn resize<P: PixelTrait, C: Pixel<Subpixel = u8>>(
    image: ImageBuffer<C, Vec<u8>>,
    (width, height): (u32, u32),
    size: ThumbSize,
) -> Result<ImageBuffer<C, Vec<u8>>, Box<dyn Error>> {
    if image.dimensions() == (width, height) {
        return Ok(image);
    }
    let mut resized = ImageBuffer::new(width, height);
    let options = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(size.filter()));
    Resizer::new().resize_typed(
        &TypedImageRef::<P>::from_buffer(image.width(), image.height(), &image)?,
        &mut TypedImage::<P>::from_buffer(width, height, &mut resized)?,
        &options,
    )?;
    Ok(resized)
}

fn flatten_to_rgb(image: DynamicImage) -> RgbImage {
    if !image.color().has_alpha() {
        return image.into_rgb8();
    }
    let mut rgba = image.into_rgba8();
    for pixel in rgba.pixels_mut() {
        let mut flat = Rgba([0x0e, 0x0e, 0x10, 0xff]);
        flat.blend(pixel);
        *pixel = flat;
    }
    DynamicImage::from(rgba).into_rgb8()
}
