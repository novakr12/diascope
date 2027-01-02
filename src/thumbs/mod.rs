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
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Once, Weak};
use std::time::{Duration, SystemTime};

use fast_image_resize::FilterType;
use image::RgbImage;
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore};

use crate::db::{MediaItem, MediaKind};
use crate::scanner::lock_unpoisoned;
pub(crate) use heif::dimensions as heif_dimensions;
use photo::Photo;
pub(crate) use photo::is_heif;
pub use video::SQUARE_PIXELS;
pub use video::{
    VideoHwAccel, auto_hw_accel, set_hw_accel_enabled, skip_broken_hw_accel, video_hw_accel,
};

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
            "{}_{}_{}_{}.jpg",
            item.id,
            item.mtime_ns,
            item.size_bytes,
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

        let cancel = CancelOnDrop(Arc::new(AtomicBool::new(false)));
        let mut job = self.job(&dest).lock_owned().await;
        if let Some(outcome) = job.as_ref() {
            return outcome.clone();
        }
        if let Some(thumb) = read_cached(&dest).await {
            return Ok(thumb);
        }

        // `lg.jpg` is already upright and quick to decode, so a grid thumbnail
        // does not need to open the slow HEIC or 8K video original at all.
        let large_path = (size == ThumbSize::Sm).then(|| self.thumb_path(item, ThumbSize::Lg));
        let (mut source, orientation) = {
            let (root, item) = (root_dir.to_path_buf(), item.clone());
            blocking(move || open_source(&root, &item, size, large_path)).await?
        };
        let is_urgent = !matches!(size, ThumbSize::Sm);
        loop {
            let permit = self
                .budget
                .reserve_priority(source.cost(), is_urgent)
                .await?;
            let task = Task {
                source,
                item: item.clone(),
                size,
                dest: dest.clone(),
                frameless: Arc::clone(&self.frameless),
                cancel: Arc::clone(&cancel.0),
                orientation,
            };
            let cancelled = Arc::clone(&cancel.0);
            let (same_job, step) = blocking(move || {
                let step = task.run();
                drop(permit);
                if let Step::Finished(outcome) = &step {
                    store_outcome(&mut job, outcome, &cancelled);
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
        let cancel = CancelOnDrop(Arc::new(AtomicBool::new(false)));
        let mut photo =
            blocking(move || Photo::open(safe_resolve_original(&root, &rel_path)?, size)).await?;
        loop {
            let permit = self.budget.reserve_priority(photo.cost, true).await?;
            let cancel_flag = Arc::clone(&cancel.0);
            let decoded = blocking(move || {
                let image = photo.upright(orientation, &cancel_flag);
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

    /// Delete every cached file that the index no longer asks for.
    ///
    /// `live` maps each indexed media id to its current `(size_bytes, mtime_ns)`:
    /// thumbnails of edited files, of deleted files, legacy WebP/mtime-only
    /// files go, and temporary files left behind by an interrupted write are
    /// swept once they are an hour old.
    pub fn prune(&self, live: &HashMap<String, (u64, i64)>) {
        let entries = std::fs::read_dir(&self.cache_dir).into_iter().flatten();
        for entry in entries.flatten() {
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            let path = entry.path();
            let doomed = if name.ends_with(".webp") {
                true
            } else if name.ends_with(".jpg") {
                match thumb_key(&name) {
                    Some((id, size_bytes, mtime)) => live.get(id) != Some(&(size_bytes, mtime)),
                    None => is_legacy_thumb_name(&name),
                }
            } else if name.contains(".tmp") {
                is_stale_temp(&path)
            } else {
                false
            };
            if doomed {
                let _ = std::fs::remove_file(&path);
            }
        }
    }

    /// How many bytes the thumbnails kept in the cache folder take up.
    pub fn disk_usage(&self) -> u64 {
        let entries = std::fs::read_dir(&self.cache_dir).into_iter().flatten();
        entries
            .flatten()
            .filter_map(|entry| entry.metadata().ok())
            .filter(|metadata| metadata.is_file())
            .map(|metadata| metadata.len())
            .sum()
    }

    /// Delete every thumbnail kept in the cache folder.
    ///
    /// The index stays: the thumbnails are simply generated again on the next
    /// request. Returns how many bytes were freed.
    pub fn clear_disk_cache(&self) -> u64 {
        let mut freed = 0_u64;
        let entries = std::fs::read_dir(&self.cache_dir).into_iter().flatten();
        for entry in entries.flatten() {
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            let doomed = name.ends_with(".jpg") || name.ends_with(".webp") || name.contains(".tmp");
            if !doomed {
                continue;
            }
            let size = entry.metadata().map_or(0, |metadata| metadata.len());
            if std::fs::remove_file(entry.path()).is_ok() {
                freed += size;
            }
        }
        lock_unpoisoned(&self.frameless).clear();
        freed
    }
}

/// How long a temporary thumbnail file may survive an interrupted write.
const TEMP_MAX_AGE: Duration = Duration::from_secs(3600);

/// The media id, `size_bytes` and `mtime_ns` of a `{id}_{mtime}_{size_bytes}_{suffix}.jpg`
/// cache file.
fn thumb_key(name: &str) -> Option<(&str, u64, i64)> {
    let stem = name.strip_suffix(".jpg")?;
    let (rest, _) = stem.rsplit_once('_')?;
    let (rest, size_bytes) = rest.rsplit_once('_')?;
    let (id, mtime) = rest.rsplit_once('_')?;
    if id.is_empty() {
        return None;
    }
    Some((id, size_bytes.parse().ok()?, mtime.parse().ok()?))
}

/// Whether `name` matches the older `{id}_{mtime}_{suffix}.jpg` format.
fn is_legacy_thumb_name(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".jpg") else {
        return false;
    };
    let Some((rest, _)) = stem.rsplit_once('_') else {
        return false;
    };
    let Some((id, mtime)) = rest.rsplit_once('_') else {
        return false;
    };
    !id.is_empty() && mtime.parse::<i64>().is_ok()
}

/// Whether a leftover temporary file is old enough to be swept.
fn is_stale_temp(path: &Path) -> bool {
    std::fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .ok()
        .and_then(|modified| SystemTime::now().duration_since(modified).ok())
        .is_some_and(|age| age > TEMP_MAX_AGE)
}

/// Sets a flag when dropped, so a decode whose request went away kills the
/// `ffmpeg` or `heif-dec` child process it is waiting on.
struct CancelOnDrop(Arc<AtomicBool>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

struct Budget {
    free: Arc<Semaphore>,
    smallest: u32,
    /// How many urgent requests (the viewer, the lightbox) are being served or
    /// are still waiting for room. Grid thumbnails queue behind them.
    urgent: Arc<AtomicUsize>,
    notify: Arc<Notify>,
}

/// Keeps `Budget::urgent` up to date and wakes the queued grid thumbnails once
/// the last urgent request is done.
struct UrgentGuard {
    urgent: Arc<AtomicUsize>,
    notify: Arc<Notify>,
}

impl Drop for UrgentGuard {
    fn drop(&mut self) {
        if self.urgent.fetch_sub(1, Ordering::Release) == 1 {
            self.notify.notify_waiters();
        }
    }
}

impl Budget {
    fn new() -> Self {
        let jobs = std::thread::available_parallelism().map_or(2, |cores| cores.get().clamp(2, 8));
        Self {
            free: Arc::new(Semaphore::new(BUDGET_MIB as usize)),
            smallest: BUDGET_MIB / jobs as u32,
            urgent: Arc::default(),
            notify: Arc::default(),
        }
    }

    fn share(&self, cost: u64) -> u32 {
        let mib = u32::try_from(cost >> 20).unwrap_or(u32::MAX);
        mib.clamp(self.smallest, BUDGET_MIB)
    }

    /// Reserve room for one decode, letting urgent requests go first.
    ///
    /// An urgent request keeps its claim on the budget until it actually holds
    /// a permit, so no grid thumbnail can slip in between.
    async fn reserve_priority(
        &self,
        cost: u64,
        is_urgent: bool,
    ) -> Result<OwnedSemaphorePermit, String> {
        if is_urgent {
            self.urgent.fetch_add(1, Ordering::Acquire);
            let _guard = UrgentGuard {
                urgent: Arc::clone(&self.urgent),
                notify: Arc::clone(&self.notify),
            };
            return self.acquire(cost).await;
        }
        loop {
            // Registered before the check, so a wakeup cannot be missed.
            let notified = self.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.urgent.load(Ordering::Acquire) == 0 {
                break;
            }
            notified.await;
        }
        self.acquire(cost).await
    }

    #[cfg(test)]
    async fn reserve(&self, cost: u64) -> Result<OwnedSemaphorePermit, String> {
        self.reserve_priority(cost, false).await
    }

    async fn acquire(&self, cost: u64) -> Result<OwnedSemaphorePermit, String> {
        Arc::clone(&self.free)
            .acquire_many_owned(self.share(cost))
            .await
            .map_err(|err| format!("thumbnail queue is closed: {err}"))
    }
}

/// Open `item` for `size`, preferring the cached and already upright `lg.jpg`
/// when a grid thumbnail is asked for.
///
/// Returns the source and the EXIF orientation still to apply to it.
fn open_source(
    root_dir: &Path,
    item: &MediaItem,
    size: ThumbSize,
    large_path: Option<PathBuf>,
) -> Result<(Source, u16), String> {
    if let Some(path) = large_path
        && path.is_file()
        && let Ok(photo) = Photo::open(path, ThumbSize::Sm)
    {
        return Ok((Source::Photo(photo), 1));
    }
    Ok((Source::open(root_dir, item, size)?, item.orientation))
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
    cancel: Arc<AtomicBool>,
    /// EXIF orientation still to apply; `1` when the source is already upright.
    orientation: u16,
}

enum Step {
    Finished(Outcome),
    Unscaled(Photo),
}

impl Task {
    fn run(self) -> Step {
        let bytes = match self.source {
            Source::Photo(photo) => match photo.render(self.orientation, &self.cancel) {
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
        let frame = video::frame(path, self.size, &self.cancel);
        if matches!(frame, Ok(None))
            && !self.cancel.load(Ordering::Relaxed)
            && File::open(path).is_ok()
        {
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

/// Remember the outcome of a job for the requests waiting behind it.
///
/// A request that was cancelled while its decode ran must not hand its
/// cancellation to the waiters: they ask for the same thumbnail and are still
/// there, so they get to try again.
fn store_outcome(job: &mut Option<Outcome>, outcome: &Outcome, cancel: &AtomicBool) {
    if !cancel.load(Ordering::Relaxed) {
        *job = Some(outcome.clone());
    }
}

/// Resolve a library-relative path to an absolute path inside `root_dir`.
///
/// Rejects absolute paths, `..`/`.` components, NUL bytes and anything that
/// resolves (via symlinks) outside the canonical library root.
pub fn safe_resolve_original(root_dir: &Path, rel_path: &str) -> Result<PathBuf, String> {
    let root_canon = std::fs::canonicalize(root_dir)
        .map_err(|err| format!("cannot resolve {}: {err}", root_dir.display()))?;
    safe_resolve_from_canonical(&root_canon, rel_path)
}

/// Resolve a library-relative path against an already canonical library root.
///
/// Identical to [`safe_resolve_original`] but spares the `canonicalize` of the
/// library root, which a ranged original resolves once per request.
pub fn safe_resolve_from_canonical(root_canon: &Path, rel_path: &str) -> Result<PathBuf, String> {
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

    let candidate = root_canon.join(relative);
    let resolved = std::fs::canonicalize(&candidate)
        .map_err(|err| format!("cannot resolve {}: {err}", candidate.display()))?;
    if !resolved.starts_with(root_canon) {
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

    #[test]
    fn a_cancelled_request_is_not_remembered_for_the_waiters() {
        let job: Job = tokio::sync::Mutex::new(None);
        let mut slot = job.try_lock().expect("the job is free");
        let failure = Err("cancelled".to_owned());

        store_outcome(&mut slot, &failure, &AtomicBool::new(true));
        assert!(
            slot.is_none(),
            "the cancellation was stored for every waiter"
        );

        store_outcome(&mut slot, &failure, &AtomicBool::new(false));
        assert!(slot.is_some(), "a real failure is remembered");
    }

    #[test]
    fn prune_keeps_only_the_current_thumbnails() {
        let dir = std::env::temp_dir().join(format!("diascope-prune-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create cache");
        let cache = ThumbCache::new(&dir);
        let write = |name: &str| std::fs::write(dir.join(name), "thumb").expect("write thumb");
        for name in [
            "kept_7_100_sm.jpg",
            "kept_7_100_lg.jpg",
            "kept_7_sm.jpg",
            "edited_1_100_sm.jpg",
            "resized_7_50_sm.jpg",
            "deleted_1_100_sm.jpg",
            "kept_7_sm.webp",
            "kept_7_100_sm.jpg.tmp12-0",
            "edited_1_100_sm.jpg.tmp12-1",
        ] {
            write(name);
        }
        let old = SystemTime::now() - 2 * TEMP_MAX_AGE;
        let backdated = File::options()
            .write(true)
            .open(dir.join("edited_1_100_sm.jpg.tmp12-1"))
            .expect("open temp file");
        backdated.set_modified(old).expect("backdate temp file");
        drop(backdated);

        let live = HashMap::from([
            ("kept".to_owned(), (100, 7)),
            ("edited".to_owned(), (100, 2)),
            ("resized".to_owned(), (200, 7)),
        ]);
        cache.prune(&live);

        assert!(
            dir.join("kept_7_100_sm.jpg").exists(),
            "current grid thumbnail"
        );
        assert!(
            dir.join("kept_7_100_lg.jpg").exists(),
            "current lightbox thumbnail"
        );
        assert!(!dir.join("kept_7_sm.jpg").exists(), "legacy mtime-only");
        assert!(!dir.join("edited_1_100_sm.jpg").exists(), "stale mtime");
        assert!(
            !dir.join("resized_7_50_sm.jpg").exists(),
            "stale size with preserved mtime"
        );
        assert!(!dir.join("deleted_1_100_sm.jpg").exists(), "deleted media");
        assert!(!dir.join("kept_7_sm.webp").exists(), "legacy webp");
        assert!(
            dir.join("kept_7_100_sm.jpg.tmp12-0").exists(),
            "fresh temp file"
        );
        assert!(
            !dir.join("edited_1_100_sm.jpg.tmp12-1").exists(),
            "abandoned temp file"
        );
        let _ = std::fs::remove_dir_all(&dir);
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
