use std::collections::{HashMap, HashSet};

use diascope::db::TimelineItem;
use diascope::server::ActiveLibrary;
use diascope::thumbs::{JPEG_MIME, ThumbSize};
use fast_image_resize::images::{TypedImage, TypedImageRef};
use fast_image_resize::pixels::U8x3;
use fast_image_resize::{FilterType, ResizeAlg, ResizeOptions, Resizer};
use iced::task;
use iced::widget::image::Handle;
use image::RgbImage;

use super::timeline::{Tile, Timeline};

pub type Pixels = (u32, u32);

const READY_BUDGET_BYTES: usize = 64 << 20;

#[derive(Debug, Clone)]
pub struct Thumbnail {
    pub mtime_ns: i64,
    pub size_bytes: u64,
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
    ready: HashMap<u64, (Thumbnail, u64)>,
    failed: HashMap<u64, (i64, u64)>,
    loading: HashMap<u64, task::Handle>,
    at_once: usize,
    clock: u64,
    budget: usize,
}

impl Default for Thumbnails {
    fn default() -> Self {
        let cores = std::thread::available_parallelism().map_or(2, usize::from);
        Self {
            ready: HashMap::new(),
            failed: HashMap::new(),
            loading: HashMap::new(),
            at_once: cores.clamp(2, 4),
            clock: 0,
            budget: READY_BUDGET_BYTES,
        }
    }
}

pub fn size_in_pixels(tile: &Tile, scale: f32) -> Pixels {
    let pixels = |side: f32| (side * scale).round().max(1.0) as u32;
    (pixels(tile.width), pixels(tile.height))
}

fn tile_bytes((width, height): Pixels) -> usize {
    (width as usize)
        .saturating_mul(height as usize)
        .saturating_mul(4)
}

impl Thumbnails {
    pub fn get(&self, id: u64) -> Option<&Thumbnail> {
        self.ready.get(&id).map(|(thumb, _)| thumb)
    }

    pub fn retry_failed(&mut self) {
        self.failed.clear();
    }

    #[cfg(test)]
    pub fn budget(&self) -> usize {
        self.budget
    }

    /// How many bytes of decoded grid thumbnails may be kept in memory.
    pub fn set_budget(&mut self, budget: usize) {
        self.budget = budget;
        self.evict_to(&HashSet::new(), budget);
    }

    /// Forget every decoded thumbnail, ready or not.
    pub fn clear_ready(&mut self) {
        self.ready.clear();
        self.failed.clear();
    }

    pub fn started(&mut self, id: u64, load: task::Handle) {
        self.loading.insert(id, load.abort_on_drop());
    }

    pub fn cancel_loading(&mut self) {
        self.loading.clear();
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
        self.clock = self.clock.wrapping_add(1);
        for id in &near {
            if let Some((_, stamp)) = self.ready.get_mut(id) {
                *stamp = self.clock;
            }
        }
        self.loading.retain(|id, _| near.contains(id));
        self.evict_ready(&near);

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
        requests
    }

    fn is_missing(&self, Request { item, size }: &Request, is_resizing: bool) -> bool {
        let version = (item.mtime_ns, item.size_bytes);
        if self.loading.contains_key(&item.id) || self.failed.get(&item.id) == Some(&version) {
            return false;
        }
        self.ready
            .get(&item.id)
            .map(|(thumb, _)| thumb)
            .is_none_or(|thumbnail| {
                (thumbnail.mtime_ns, thumbnail.size_bytes) != version
                    || (thumbnail.size != *size && !is_resizing)
            })
    }

    fn evict_ready(&mut self, protected: &HashSet<u64>) {
        self.evict_to(protected, self.budget);
    }

    fn evict_to(&mut self, protected: &HashSet<u64>, budget: usize) {
        let mut total: usize = self
            .ready
            .values()
            .map(|(thumbnail, _)| tile_bytes(thumbnail.size))
            .sum();
        while total > budget {
            let oldest = self
                .ready
                .iter()
                .filter(|(id, _)| !protected.contains(*id))
                .min_by_key(|(_, (_, stamp))| *stamp)
                .map(|(id, (thumbnail, _))| (*id, tile_bytes(thumbnail.size)));
            let Some((id, bytes)) = oldest else {
                break;
            };
            self.ready.remove(&id);
            total = total.saturating_sub(bytes);
        }
    }

    pub fn finish(&mut self, Request { item, size }: Request, handle: Option<Handle>) {
        self.loading.remove(&item.id);
        match handle {
            Some(handle) => {
                let thumbnail = Thumbnail {
                    mtime_ns: item.mtime_ns,
                    size_bytes: item.size_bytes,
                    size,
                    handle,
                };
                self.clock = self.clock.wrapping_add(1);
                self.ready.insert(item.id, (thumbnail, self.clock));
            }
            None => {
                self.failed
                    .insert(item.id, (item.mtime_ns, item.size_bytes));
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

#[cfg(test)]
mod tests {
    use super::*;

    const TILE: Pixels = (1024, 1024);

    fn cached(ids: &[(u64, u64)]) -> Thumbnails {
        let mut thumbnails = Thumbnails::default();
        for &(id, stamp) in ids {
            let handle = Handle::from_rgba(TILE.0, TILE.1, Vec::new());
            let thumbnail = Thumbnail {
                mtime_ns: 1,
                size_bytes: 1,
                size: TILE,
                handle,
            };
            thumbnails.ready.insert(id, (thumbnail, stamp));
        }
        thumbnails
    }

    fn protected(ids: &[u64]) -> HashSet<u64> {
        ids.iter().copied().collect()
    }

    #[test]
    fn off_screen_tiles_are_kept_while_the_budget_holds() {
        let mut thumbnails = cached(&[(1, 1), (2, 2), (3, 3)]);
        thumbnails.evict_to(&protected(&[3]), READY_BUDGET_BYTES);
        assert_eq!(thumbnails.ready.len(), 3);
        assert!(thumbnails.get(1).is_some());
    }

    #[test]
    fn the_oldest_off_screen_tiles_are_evicted_first() {
        let mut thumbnails = cached(&[(1, 1), (2, 2), (3, 3), (4, 4)]);
        let budget = tile_bytes(TILE) * 2;
        thumbnails.evict_to(&protected(&[4]), budget);
        assert_eq!(thumbnails.ready.len(), 2);
        assert!(!thumbnails.ready.contains_key(&1));
        assert!(!thumbnails.ready.contains_key(&2));
        assert!(thumbnails.get(3).is_some() && thumbnails.get(4).is_some());

        // The protected tile survives even when it is the oldest of all.
        thumbnails.evict_to(&protected(&[3, 4]), 0);
        assert_eq!(thumbnails.ready.len(), 2);
    }
}
