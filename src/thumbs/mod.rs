//! JPEG thumbnail cache.
//!
//! Thumbnails live in the private cache directory (never inside the library)
//! and are keyed by `id`, `mtime_ns` and the requested size, so an edited file
//! gets a fresh thumbnail automatically.

mod heif;
mod photo;
mod video;

use std::collections::{HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Once, Weak};

use fast_image_resize::FilterType;
use image::RgbImage;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::db::{MediaItem, MediaKind};
use crate::scanner::lock_unpoisoned;
pub(crate) use heif::dimensions as heif_dimensions;
use photo::Photo;
pub(crate) use photo::is_heif;
pub use video::SQUARE_PIXELS;

/// MIME type of generated thumbnails.
pub const JPEG_MIME: &str = "image/jpeg";
/// MIME type of the placeholder card used when a video frame cannot be read.
pub const SVG_MIME: &str = "image/svg+xml";

const BUDGET_MIB: u32 = 256;
const VIDEO_COST: u64 = 64 << 20;

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

type Outcome = Result<(Vec<u8>, &'static str), String>;
type Job = tokio::sync::Mutex<Option<Outcome>>;

/// The longest edge of a decoded photo.
pub const LARGEST_EDGE: u32 = 8192;

/// Thumbnail sizes exposed by the HTTP API.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ThumbSize {
    /// Grid thumbnail, at most 480 px on the long edge.
    Sm,
    /// Lightbox thumbnail, at most 1600 px on the long edge.
    Lg,
    /// The photo itself for [`ThumbCache::original`], at most this many pixels
    /// on the long edge, never saved.
    Original(u32),
}

impl ThumbSize {
    /// Longest edge in pixels.
    pub const fn max_edge(self) -> u32 {
        match self {
            Self::Sm => 480,
            Self::Lg => 1600,
            Self::Original(edge) => edge,
        }
    }

    /// Short suffix used in cache file names and URLs.
    pub const fn suffix(self) -> &'static str {
        match self {
            Self::Sm => "sm",
            Self::Lg => "lg",
            Self::Original(_) => "original",
        }
    }

    /// Resampling filter: cheap for grids, sharper for the lightbox.
    pub const fn filter(self) -> FilterType {
        match self {
            Self::Sm => FilterType::Bilinear,
            Self::Lg | Self::Original(_) => FilterType::CatmullRom,
        }
    }

    /// JPEG quality used when encoding this size.
    ///
    /// Grid tiles are encoded slightly cheaper than lightbox images; both stay
    /// well below the size of the lossless WebP files they replace.
    pub const fn jpeg_quality(self) -> u8 {
        match self {
            Self::Sm => 82,
            Self::Lg | Self::Original(_) => 86,
        }
    }
}

/// Bounded thumbnail cache and generator.
pub struct ThumbCache {
    cache_dir: PathBuf,
    budget: Budget,
    jobs: Mutex<HashMap<PathBuf, Weak<Job>>>,
    frameless: Arc<Mutex<HashSet<PathBuf>>>,
}

impl ThumbCache {
    /// Create a cache rooted at `cache_dir`.
    pub fn new(cache_dir: impl Into<PathBuf>) -> Self {
        Self {
            cache_dir: cache_dir.into(),
            budget: Budget::new(),
            jobs: Mutex::default(),
            frameless: Arc::default(),
        }
    }

    /// Cache file path for `item` at `size` (the file may not exist yet).
    pub fn thumb_path(&self, item: &MediaItem, size: ThumbSize) -> PathBuf {
        self.cache_dir.join(format!(
            "{}_{}_{}.jpg",
            item.id,
            item.mtime_ns,
            size.suffix()
        ))
    }

    /// Return the cached thumbnail, generating it on first request.
    ///
    /// Photos yield JPEG bytes. Videos yield a JPEG frame when `ffmpeg` is
    /// available and a small inline SVG card otherwise.
    pub async fn get_or_generate(
        &self,
        root_dir: &Path,
        item: &MediaItem,
        size: ThumbSize,
    ) -> Result<(Vec<u8>, &'static str), String> {
        let dest = self.thumb_path(item, size);
        if let Some(thumb) = read_cached(&dest).await {
            return Ok(thumb);
        }

        let mut job = self.job(&dest).lock_owned().await;
        if let Some(outcome) = job.as_ref() {
            return outcome.clone();
        }
        if let Some(thumb) = read_cached(&dest).await {
            return Ok(thumb);
        }

        let mut source = {
            let (root, item) = (root_dir.to_path_buf(), item.clone());
            blocking(move || Source::open(&root, &item, size)).await?
        };
        loop {
            let permit = self.budget.reserve(source.cost()).await?;
            let task = Task {
                source,
                item: item.clone(),
                size,
                dest: dest.clone(),
                frameless: Arc::clone(&self.frameless),
            };
            let (same_job, step) = blocking(move || {
                let step = task.run();
                drop(permit);
                if let Step::Finished(outcome) = &step {
                    *job = Some(outcome.clone());
                }
                Ok((job, step))
            })
            .await?;
            match step {
                Step::Finished(outcome) => return outcome,
                Step::Unscaled(photo) => (job, source) = (same_job, Source::Photo(photo)),
            }
        }
    }

    /// The photo itself, turned upright, for looking at it closely.
    pub async fn original(
        &self,
        root_dir: &Path,
        item: &MediaItem,
        edge: u32,
    ) -> Result<RgbImage, String> {
        let size = ThumbSize::Original(edge.min(LARGEST_EDGE));
        let (root, rel_path) = (root_dir.to_path_buf(), item.rel_path.clone());
        let orientation = item.orientation;
        let mut photo =
            blocking(move || Photo::open(safe_resolve_original(&root, &rel_path)?, size)).await?;
        loop {
            let permit = self.budget.reserve(photo.cost).await?;
            let decoded = blocking(move || {
                let image = photo.upright(orientation);
                drop(permit);
                match image {
                    Ok(image) => Ok(Ok(image.into_rgb8())),
                    Err(err) => photo.unscaled().unwrap_or(Err(err)).map(Err),
                }
            })
            .await?;
            match decoded {
                Ok(image) => return Ok(image),
                Err(unscaled) => photo = unscaled,
            }
        }
    }

    fn job(&self, dest: &Path) -> Arc<Job> {
        let mut jobs = lock_unpoisoned(&self.jobs);
        jobs.retain(|_, job| job.strong_count() > 0);
        if let Some(job) = jobs.get(dest).and_then(Weak::upgrade) {
            return job;
        }
        let job = Arc::default();
        jobs.insert(dest.to_path_buf(), Arc::downgrade(&job));
        job
    }

    /// Every media id that currently has a cached thumbnail.
    pub fn cached_ids(&self) -> Vec<String> {
        let ids: HashSet<String> = self.cached_files().map(|(id, _)| id).collect();
        ids.into_iter().collect()
    }

    /// Delete every cached thumbnail belonging to the given media ids.
    pub fn remove_for_ids(&self, ids: &[String]) {
        if ids.is_empty() {
            return;
        }
        let targets: HashSet<&str> = ids.iter().map(String::as_str).collect();
        for (id, path) in self.cached_files() {
            if targets.contains(id.as_str()) {
                let _ = std::fs::remove_file(path);
            }
        }
    }

    fn cached_files(&self) -> impl Iterator<Item = (String, PathBuf)> {
        let entries = std::fs::read_dir(&self.cache_dir).into_iter().flatten();
        entries.flatten().filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let (id, rest) = name.split_once('_')?;
            let is_thumb = rest.ends_with(".jpg") || rest.ends_with(".webp");
            (is_thumb && !id.is_empty()).then(|| (id.to_owned(), entry.path()))
        })
    }
}

struct Budget {
    free: Arc<Semaphore>,
    smallest: u32,
}

impl Budget {
    fn new() -> Self {
        let jobs = std::thread::available_parallelism().map_or(2, |cores| cores.get().clamp(2, 8));
        Self {
            free: Arc::new(Semaphore::new(BUDGET_MIB as usize)),
            smallest: BUDGET_MIB / jobs as u32,
        }
    }

    fn share(&self, cost: u64) -> u32 {
        let mib = u32::try_from(cost >> 20).unwrap_or(u32::MAX);
        mib.clamp(self.smallest, BUDGET_MIB)
    }

    async fn reserve(&self, cost: u64) -> Result<OwnedSemaphorePermit, String> {
        Arc::clone(&self.free)
            .acquire_many_owned(self.share(cost))
            .await
            .map_err(|err| format!("thumbnail queue is closed: {err}"))
    }
}

enum Source {
    Photo(Photo),
    Video(PathBuf),
}

impl Source {
    fn open(root_dir: &Path, item: &MediaItem, size: ThumbSize) -> Result<Self, String> {
        let path = safe_resolve_original(root_dir, &item.rel_path)?;
        match item.kind {
            MediaKind::Photo => Photo::open(path, size).map(Self::Photo),
            MediaKind::Video => Ok(Self::Video(path)),
        }
    }

    fn cost(&self) -> u64 {
        match self {
            Self::Photo(photo) => photo.cost,
            Self::Video(_) => VIDEO_COST,
        }
    }
}

struct Task {
    source: Source,
    item: MediaItem,
    size: ThumbSize,
    dest: PathBuf,
    frameless: Arc<Mutex<HashSet<PathBuf>>>,
}

enum Step {
    Finished(Outcome),
    Unscaled(Photo),
}

impl Task {
    fn run(self) -> Step {
        let bytes = match self.source {
            Source::Photo(photo) => match photo.render(self.item.orientation) {
                Ok(bytes) => bytes,
                Err(err) => {
                    return match photo.unscaled().unwrap_or(Err(err)) {
                        Ok(photo) => Step::Unscaled(photo),
                        Err(err) => Step::Finished(Err(err)),
                    };
                }
            },
            Source::Video(ref path) => match self.video_frame(path) {
                Some(bytes) => bytes,
                None => {
                    let card = video::card(&self.item.filename, self.item.duration_ms);
                    return Step::Finished(Ok((card.into_bytes(), SVG_MIME)));
                }
            },
        };
        if let Err(err) = write_private_atomic(&self.dest, &bytes) {
            static REPORTED: Once = Once::new();
            REPORTED.call_once(|| eprintln!("diascope: thumbnails are not saved: {err}"));
        }
        Step::Finished(Ok((bytes, JPEG_MIME)))
    }

    fn video_frame(&self, path: &Path) -> Option<Vec<u8>> {
        if lock_unpoisoned(&self.frameless).contains(&self.dest) {
            return None;
        }
        let frame = video::frame(path, self.size);
        if matches!(frame, Ok(None)) && File::open(path).is_ok() {
            lock_unpoisoned(&self.frameless).insert(self.dest.clone());
        }
        frame.ok().flatten()
    }
}

async fn read_cached(path: &Path) -> Option<(Vec<u8>, &'static str)> {
    let bytes = tokio::fs::read(path).await.ok()?;
    (!bytes.is_empty()).then_some((bytes, JPEG_MIME))
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|err| format!("thumbnail task failed: {err}"))?
}

/// Resolve a library-relative path to an absolute path inside `root_dir`.
///
/// Rejects absolute paths, `..`/`.` components, NUL bytes and anything that
/// resolves (via symlinks) outside the canonical library root.
pub fn safe_resolve_original(root_dir: &Path, rel_path: &str) -> Result<PathBuf, String> {
    if rel_path.is_empty() {
        return Err("empty media path".to_owned());
    }
    if rel_path.contains('\0') {
        return Err("media path contains a NUL byte".to_owned());
    }
    if rel_path.starts_with('/') || rel_path.starts_with('\\') {
        return Err(format!("media path must be relative: {rel_path}"));
    }

    let relative = Path::new(rel_path);
    if relative.is_absolute() {
        return Err(format!("media path must be relative: {rel_path}"));
    }
    for component in relative.components() {
        match component {
            Component::Normal(_) => {}
            _ => return Err(format!("media path escapes the library: {rel_path}")),
        }
    }

    let root_canon = std::fs::canonicalize(root_dir)
        .map_err(|err| format!("cannot resolve {}: {err}", root_dir.display()))?;
    let candidate = root_canon.join(relative);
    let resolved = std::fs::canonicalize(&candidate)
        .map_err(|err| format!("cannot resolve {}: {err}", candidate.display()))?;
    if !resolved.starts_with(&root_canon) {
        return Err(format!("media path escapes the library: {rel_path}"));
    }
    Ok(resolved)
}

/// Write `bytes` to `dest` atomically, readable only by the current user.
fn write_private_atomic(dest: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|err| format!("cannot create {}: {err}", parent.display()))?;
    }

    let ticket = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp = dest.with_extension(format!("tmp{}-{ticket}", std::process::id()));

    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }

    let mut file = options
        .open(&tmp)
        .map_err(|err| format!("cannot create {}: {err}", tmp.display()))?;
    let write_result = file.write_all(bytes).and_then(|()| file.flush());
    drop(file);

    if let Err(err) = write_result {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("cannot write {}: {err}", tmp.display()));
    }

    std::fs::rename(&tmp, dest).map_err(|err| {
        let _ = std::fs::remove_file(&tmp);
        format!("cannot finalize {}: {err}", dest.display())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumb_size_limits() {
        assert_eq!(ThumbSize::Sm.max_edge(), 480);
        assert_eq!(ThumbSize::Lg.max_edge(), 1600);
        assert_eq!(ThumbSize::Sm.suffix(), "sm");
    }

    #[test]
    fn rejects_escaping_paths() {
        let root = Path::new("/tmp");
        assert!(safe_resolve_original(root, "../etc/passwd").is_err());
        assert!(safe_resolve_original(root, "/etc/passwd").is_err());
        assert!(safe_resolve_original(root, "").is_err());
        assert!(safe_resolve_original(root, "a\0b").is_err());
    }

    #[tokio::test]
    async fn huge_photos_are_decoded_alone_and_small_ones_together() {
        let budget = Budget::new();
        let free = || budget.free.available_permits();

        let huge = budget.reserve(u64::MAX).await.expect("huge photo");
        assert_eq!(free(), 0);
        drop(huge);

        let small = budget.reserve(1).await.expect("small photo");
        let used = BUDGET_MIB as usize - free();
        assert!((32..=128).contains(&used), "2 to 8 small ones, not {used}");
        drop(small);
        assert_eq!(free(), BUDGET_MIB as usize);
    }

    #[tokio::test]
    async fn a_request_cancelled_while_queued_frees_its_job() {
        let dir = std::env::temp_dir().join(format!("diascope-queued-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create folder");
        let photo = image::GrayImage::new(3, 2);
        photo.save(dir.join("photo.png")).expect("write photo");
        let item: MediaItem = serde_json::from_value(serde_json::json!({
            "id": "photo", "rel_path": "photo.png", "folder": "", "filename": "photo.png",
            "kind": "photo", "size_bytes": 1, "mtime_ns": 1, "taken_at": 1,
            "width": 3, "height": 2, "orientation": 1,
        }))
        .expect("item");

        let cache = Arc::new(ThumbCache::new(dir.join("cache")));
        let request = || {
            let (cache, dir, item) = (Arc::clone(&cache), dir.clone(), item.clone());
            tokio::spawn(async move { cache.get_or_generate(&dir, &item, ThumbSize::Sm).await })
        };
        let all_memory = cache.budget.reserve(u64::MAX).await.expect("budget");
        let queued = request();
        let job = cache.job(&cache.thumb_path(&item, ThumbSize::Sm));
        while job.try_lock().is_ok() {
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
        }
        queued.abort();
        assert!(queued.await.expect_err("aborted").is_cancelled());
        assert!(job.try_lock().is_ok(), "the job is still taken");

        drop(all_memory);
        let answer = request().await.expect("request");
        assert_eq!(answer.expect("thumbnail").1, JPEG_MIME);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
