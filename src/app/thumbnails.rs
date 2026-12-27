use std::collections::{HashMap, HashSet};

use diascope::db::TimelineItem;
use diascope::server::ActiveLibrary;
use diascope::thumbs::{JPEG_MIME, ThumbSize};
use fast_image_resize::images::{TypedImage, TypedImageRef};
use fast_image_resize::pixels::U8x3;
use fast_image_resize::{FilterType, ResizeAlg, ResizeOptions, Resizer};
use iced::widget::image::Handle;
use image::RgbImage;

use super::timeline::{Tile, Timeline};

pub type Pixels = (u32, u32);

#[derive(Debug, Clone)]
pub struct Thumbnail {
    pub mtime_ns: i64,
    pub size: Pixels,
    pub handle: Handle,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Request {
    pub item: TimelineItem,
    pub size: Pixels,
}

#[derive(Debug)]
pub struct Thumbnails {
    ready: HashMap<u64, Thumbnail>,
    failed: HashMap<u64, i64>,
    loading: HashSet<u64>,
    at_once: usize,
}

impl Default for Thumbnails {
    fn default() -> Self {
        let cores = std::thread::available_parallelism().map_or(2, usize::from);
        Self {
            ready: HashMap::new(),
            failed: HashMap::new(),
            loading: HashSet::new(),
            at_once: cores.clamp(2, 8),
        }
    }
}

pub fn size_in_pixels(tile: &Tile, scale: f32) -> Pixels {
    let pixels = |side: f32| (side * scale).round().max(1.0) as u32;
    (pixels(tile.width), pixels(tile.height))
}

impl Thumbnails {
    pub fn get(&self, id: u64) -> Option<&Thumbnail> {
        self.ready.get(&id)
    }

    pub fn retry_failed(&mut self) {
        self.failed.clear();
    }

    pub fn next(
        &mut self,
        timeline: &Timeline,
        (from, to): (f64, f64),
        scale: f32,
        is_resizing: bool,
    ) -> Vec<Request> {
        let middle = (from + to) / 2.0;
        let mut rows: Vec<_> = timeline.rows_between(from, to).iter().collect();
        let near: HashSet<u64> = rows
            .iter()
            .flat_map(|row| &timeline.items[row.items.clone()])
            .map(|item| item.id)
            .collect();
        self.ready.retain(|id, _| near.contains(id));

        rows.sort_by(|a, b| (a.top - middle).abs().total_cmp(&(b.top - middle).abs()));
        let free = self.at_once.saturating_sub(self.loading.len());
        let requests: Vec<Request> = rows
            .into_iter()
            .flat_map(|row| timeline.tiles(row))
            .map(|tile| Request {
                item: timeline.items[tile.index],
                size: size_in_pixels(&tile, scale),
            })
            .filter(|request| self.is_missing(request, is_resizing))
            .take(free)
            .collect();
        self.loading
            .extend(requests.iter().map(|request| request.item.id));
        requests
    }

    fn is_missing(&self, Request { item, size }: &Request, is_resizing: bool) -> bool {
        if self.loading.contains(&item.id) || self.failed.get(&item.id) == Some(&item.mtime_ns) {
            return false;
        }
        self.ready.get(&item.id).is_none_or(|thumbnail| {
            thumbnail.mtime_ns != item.mtime_ns || (thumbnail.size != *size && !is_resizing)
        })
    }

    pub fn finish(&mut self, Request { item, size }: Request, handle: Option<Handle>) {
        self.loading.remove(&item.id);
        match handle {
            Some(handle) => {
                let thumbnail = Thumbnail {
                    mtime_ns: item.mtime_ns,
                    size,
                    handle,
                };
                self.ready.insert(item.id, thumbnail);
            }
            None => {
                self.failed.insert(item.id, item.mtime_ns);
            }
        }
    }
}

pub async fn load(
    library: ActiveLibrary,
    Request { item, size }: Request,
) -> Result<Handle, String> {
    let image = load_picture(&library, item, ThumbSize::Sm).await?;
    super::blocking(move || {
        let crop = ResizeOptions::new().fit_into_destination(None);
        let image = resized(&image, size, crop, FilterType::Bilinear)?;
        Ok(handle_of(&image))
    })
    .await
}

pub async fn load_picture(
    library: &ActiveLibrary,
    item: TimelineItem,
    size: ThumbSize,
) -> Result<RgbImage, String> {
    let db = library.db.clone();
    let media = super::blocking(move || db.get_by_id(&item.media_id()))
        .await?
        .ok_or("the file is gone")?;
    if let ThumbSize::Original(edge) = size {
        return library
            .thumbs
            .original(&library.root_dir, &media, edge)
            .await;
    }
    let (bytes, mime) = library
        .thumbs
        .get_or_generate(&library.root_dir, &media, size)
        .await?;
    if mime != JPEG_MIME {
        return Err("no picture".to_owned());
    }
    super::blocking(move || {
        image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg)
            .map(image::DynamicImage::into_rgb8)
            .map_err(|err| err.to_string())
    })
    .await
}

pub fn resized(
    image: &RgbImage,
    (width, height): Pixels,
    options: ResizeOptions,
    filter: FilterType,
) -> Result<RgbImage, String> {
    let mut target = RgbImage::new(width, height);
    let options = options.resize_alg(ResizeAlg::Convolution(filter));
    let source = TypedImageRef::<U8x3>::from_buffer(image.width(), image.height(), image)
        .map_err(|err| err.to_string())?;
    let mut view = TypedImage::<U8x3>::from_buffer(width, height, &mut target)
        .map_err(|err| err.to_string())?;
    Resizer::new()
        .resize_typed(&source, &mut view, &options)
        .map_err(|err| err.to_string())?;
    Ok(target)
}

fn handle_of(image: &RgbImage) -> Handle {
    let pixels: Vec<u8> = image
        .as_raw()
        .as_chunks::<3>()
        .0
        .iter()
        .flat_map(|[r, g, b]| [*r, *g, *b, 255])
        .collect();
    Handle::from_rgba(image.width(), image.height(), pixels)
}
