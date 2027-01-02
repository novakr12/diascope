//! Library scanner and filesystem watcher.
//!
//! The scanner is strictly read-only with respect to the library root: it only
//! ever opens files for reading and never creates, modifies or deletes anything
//! inside it. All derived data goes to the cache directory via [`crate::db::Db`].

mod command;
mod metadata;
mod walk;
mod watcher;

use std::collections::{HashMap, HashSet};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, sync_channel};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use notify::RecommendedWatcher;
use serde::Serialize;
use tokio::sync::broadcast;

pub use command::{run_command_cancellable, run_command_with_timeout};
use metadata::build_item;
pub use metadata::{video_length, video_rotation};
use walk::{
    FolderId, FoundFile, Listings, folder_id, is_hard_linked, is_listed, outermost, rel_path_of,
    walk,
};

use crate::db::{Db, LibraryStats, MediaItem, MediaKind, ScanFingerprints, media_id};

/// File extensions treated as photos (case-insensitive, without the dot).
pub const PHOTO_EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "png", "webp", "gif", "bmp", "tif", "tiff", "avif", "heic", "heif",
];
/// File extensions treated as videos (case-insensitive, without the dot).
pub const VIDEO_EXTENSIONS: &[&str] = &["mp4", "m4v", "mov", "webm", "mkv"];

const STORE_INTERVAL: Duration = Duration::from_millis(250);
const STORE_BATCH: usize = 20_000;

/// Lifecycle events broadcast while scans run.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum ScanEvent {
    /// A scan has started.
    Started,
    /// The first photos of a longer scan can be shown, this many more.
    Stored { added: usize },
    /// A scan finished with the given number of changes.
    Finished {
        added: usize,
        removed: usize,
        /// Library counters after the scan.
        stats: LibraryStats,
    },
}

/// Result of a single [`Scanner::scan_once`] run.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct ScanSummary {
    /// Number of added or refreshed items.
    pub added: usize,
    /// Number of removed items.
    pub removed: usize,
    /// Library counters after the scan.
    pub stats: LibraryStats,
}

/// Media kind for a path, based on its extension.
pub fn kind_for_path(path: &Path) -> Option<MediaKind> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    if PHOTO_EXTENSIONS.contains(&extension.as_str()) {
        Some(MediaKind::Photo)
    } else if VIDEO_EXTENSIONS.contains(&extension.as_str()) {
        Some(MediaKind::Video)
    } else {
        None
    }
}

/// Incremental scanner plus watcher factory. Cheap to clone.
#[derive(Clone)]
pub struct Scanner {
    shared: Arc<Shared>,
}

struct Shared {
    db: Db,
    root_dir: PathBuf,
    excluded_dirs: Vec<PathBuf>,
    events: broadcast::Sender<ScanEvent>,
    scanning: AtomicBool,
    turn: Mutex<()>,
    has_links: AtomicBool,
    filled_root: Mutex<Option<FolderId>>,
    foreign_version: Mutex<i64>,
    watcher: Mutex<Option<RecommendedWatcher>>,
    watched_root: Mutex<Option<(PathBuf, FolderId)>>,
    event_root: Arc<Mutex<Option<PathBuf>>>,
}

impl Scanner {
    /// Create a scanner for `root_dir` writing into `db`.
    pub fn new(db: Db, root_dir: impl Into<PathBuf>) -> Self {
        Self::with_excluded_dirs(db, root_dir, std::iter::empty())
    }

    /// Create a scanner for `root_dir`, skipping any paths inside `excluded`
    /// (typically Diascope's own cache directory if it happens to sit inside the
    /// library tree).
    pub fn with_excluded_dirs(
        db: Db,
        root_dir: impl Into<PathBuf>,
        excluded: impl IntoIterator<Item = PathBuf>,
    ) -> Self {
        let (events, _) = broadcast::channel(64);
        let foreign_version = Mutex::new(db.foreign_version().unwrap_or_default());
        let excluded_dirs = excluded
            .into_iter()
            .map(|dir| std::fs::canonicalize(&dir).unwrap_or(dir))
            .collect();
        Self {
            shared: Arc::new(Shared {
                db,
                root_dir: root_dir.into(),
                excluded_dirs,
                events,
                scanning: AtomicBool::new(false),
                turn: Mutex::new(()),
                has_links: AtomicBool::new(false),
                filled_root: Mutex::default(),
                foreign_version,
                watcher: Mutex::new(None),
                watched_root: Mutex::new(None),
                event_root: Arc::new(Mutex::new(None)),
            }),
        }
    }

    /// The underlying database handle.
    pub fn db(&self) -> &Db {
        &self.shared.db
    }

    /// The library root being scanned.
    pub fn root_dir(&self) -> &Path {
        &self.shared.root_dir
    }

    /// Subscribe to scan events.
    pub fn subscribe(&self) -> broadcast::Receiver<ScanEvent> {
        self.shared.events.subscribe()
    }

    /// Whether a scan is currently running.
    pub fn is_scanning(&self) -> bool {
        self.shared.scanning.load(Ordering::SeqCst)
    }

    /// Claim the scan slot, returning `true` when no scan was running.
    ///
    /// Used by the API so a burst of "rescan" clicks only starts one scan.
    pub fn begin_scan(&self) -> bool {
        self.shared
            .scanning
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    }

    /// Scan the library once, incrementally.
    ///
    /// Files whose `(size_bytes, mtime_ns)` already match the index are skipped
    /// without opening them, so repeated scans are cheap.
    pub async fn scan_once(&self) -> Result<ScanSummary, String> {
        let shared = Arc::clone(&self.shared);
        tokio::task::spawn_blocking(move || shared.scan_library(lock_unpoisoned(&shared.turn)))
            .await
            .map_err(|err| format!("scan task failed: {err}"))?
    }
}

impl Shared {
    fn canonical_root(&self) -> Result<PathBuf, String> {
        std::fs::canonicalize(&self.root_dir)
            .map_err(|err| format!("cannot resolve {}: {err}", self.root_dir.display()))
    }

    fn scan_changes(&self, paths: Option<Vec<PathBuf>>) -> Result<(), String> {
        let turn = lock_unpoisoned(&self.turn);
        let root = self.canonical_root()?;
        self.ensure_watched(&root, false);
        let paths = paths.map_or_else(|| vec![root.clone()], outermost);
        self.watch_again(&paths);
        if paths.contains(&root)
            || self.has_links.load(Ordering::SeqCst)
            || paths.iter().any(|path| is_hard_linked(path))
        {
            return self.scan_library(turn).map(drop);
        }

        let mut listings = Listings::new();
        let mut starts = Vec::new();
        let mut known = ScanFingerprints::new();
        for path in paths {
            let Some(rel_path) = rel_path_of(&root, &path) else {
                continue;
            };
            let rows = self.db.scan_fingerprints_under(&rel_path)?;
            if rows.is_empty() || is_listed(&path, &mut listings) {
                starts.push(path);
            }
            known.extend(rows);
        }
        let (added, removed) = self.reindex(&root, &starts, known)?;
        self.finish(added, removed, false).map(drop)
    }

    fn scan_library(&self, _turn: MutexGuard<'_, ()>) -> Result<ScanSummary, String> {
        let busy = ScanFlagGuard::raise(&self.scanning);
        let _ = self.events.send(ScanEvent::Started);
        let changed = self.canonical_root().and_then(|root| {
            self.ensure_watched(&root, true);
            self.has_links.store(false, Ordering::SeqCst);
            let known = self.db.scan_fingerprints()?;
            self.reindex(&root, std::slice::from_ref(&root), known)
        });
        drop(busy);

        let (added, removed) = *changed.as_ref().unwrap_or(&(0, 0));
        let stats = self.finish(added, removed, true)?;
        changed.map(|_| ScanSummary {
            added,
            removed,
            stats,
        })
    }

    fn finish(&self, added: usize, removed: usize, always: bool) -> Result<LibraryStats, String> {
        let version = self.db.foreign_version()?;
        let known = std::mem::replace(&mut *lock_unpoisoned(&self.foreign_version), version);
        let stats = self.db.stats()?;
        let (added, removed) = if known == version {
            (added, removed)
        } else {
            (usize::MAX, usize::MAX)
        };
        if always || added.max(removed) > 0 {
            let _ = self.events.send(ScanEvent::Finished {
                added,
                removed,
                stats,
            });
        }
        Ok(stats)
    }

    fn reindex(
        &self,
        root: &Path,
        starts: &[PathBuf],
        mut known: ScanFingerprints,
    ) -> Result<(usize, usize), String> {
        let folder = root_id(root)?;
        let mut found = false;
        let mut changed = Vec::new();
        let mut added_indices = Vec::new();
        let mut unreadable = HashSet::new();
        for start in starts {
            let has_links = walk(root, start, &self.excluded_dirs, &mut unreadable, |file| {
                found = true;
                let fingerprint = (file.size_bytes, file.mtime_ns, true);
                match known.remove(&file.rel_path) {
                    Some(existing) if existing == fingerprint => {}
                    Some(_) => changed.push(file),
                    None => {
                        added_indices.push(changed.len());
                        changed.push(file);
                    }
                }
            });
            self.has_links.fetch_or(has_links, Ordering::SeqCst);
        }
        let gone: Vec<(String, u64, i64)> = known
            .into_iter()
            .filter(|(rel_path, _)| {
                let mut paths = Path::new(rel_path).ancestors();
                !paths.any(|path| unreadable.contains(path))
            })
            .map(|(rel_path, (size_bytes, mtime_ns, _))| (rel_path, size_bytes, mtime_ns))
            .collect();
        if !self.has_library(root, folder, found)? && !gone.is_empty() {
            return Err(format!(
                "{} looks like an unmounted drive, {} photos and videos missing there stay indexed",
                root.display(),
                gone.len()
            ));
        }

        let renames = match_renames(&gone, &changed, &added_indices);
        // Once stored, a renamed file no longer counts as added and its star could not follow.
        self.db.move_stars(&renames)?;
        self.store(root, &changed)?;
        let gone_paths: Vec<String> = gone.into_iter().map(|(rel_path, _, _)| rel_path).collect();
        self.db.remove_paths(&gone_paths)?;
        Ok((changed.len(), gone_paths.len()))
    }

    fn has_library(&self, root: &Path, folder: FolderId, found: bool) -> Result<bool, String> {
        let is_empty = std::fs::read_dir(root)
            .map_err(|err| format!("cannot read {}: {err}", root.display()))?
            .next()
            .is_none();
        if root_id(root)? != folder {
            return Ok(false);
        }
        let mut filled_root = lock_unpoisoned(&self.filled_root);
        if found || !is_empty {
            *filled_root = Some(folder);
        }
        Ok(*filled_root == Some(folder))
    }

    fn store(&self, root: &Path, files: &[FoundFile]) -> Result<(), String> {
        let workers = std::thread::available_parallelism()
            .map_or(2, NonZeroUsize::get)
            .clamp(2, 8)
            .min(files.len());
        let next = AtomicUsize::new(0);
        let (tx, items) = sync_channel(256);

        std::thread::scope(|scope| {
            for _ in 0..workers {
                let (tx, next) = (tx.clone(), &next);
                scope.spawn(move || {
                    while let Some(file) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
                        if tx.send(build_item(root, file)).is_err() {
                            break;
                        }
                    }
                });
            }
            drop(tx);
            self.store_batches(items)
        })
    }

    fn store_batches(&self, items: Receiver<(MediaItem, bool)>) -> Result<(), String> {
        let mut batch = Vec::new();
        let mut interval = STORE_INTERVAL;
        let mut stored_at = Instant::now();
        for item in items {
            batch.push(item);
            if batch.len() >= STORE_BATCH || stored_at.elapsed() >= interval {
                let started = Instant::now();
                self.db.upsert_scanned_batch(&batch)?;
                let _ = self.events.send(ScanEvent::Stored { added: batch.len() });
                batch.clear();
                stored_at = Instant::now();
                interval = STORE_INTERVAL.max((stored_at - started) * 4);
            }
        }
        self.db.upsert_scanned_batch(&batch)
    }
}

/// Match removed rows to newly added files that share a unique
/// `(size_bytes, mtime_ns)` fingerprint so favorites survive renames and moves.
fn match_renames(
    gone: &[(String, u64, i64)],
    changed: &[FoundFile],
    added_indices: &[usize],
) -> Vec<(String, String)> {
    if gone.is_empty() || added_indices.is_empty() {
        return Vec::new();
    }
    let mut removed_by_fp: HashMap<(u64, i64), Option<&str>> = HashMap::new();
    for (rel_path, size_bytes, mtime_ns) in gone {
        if *mtime_ns == 0 {
            continue;
        }
        removed_by_fp
            .entry((*size_bytes, *mtime_ns))
            .and_modify(|slot| *slot = None)
            .or_insert(Some(rel_path.as_str()));
    }
    let mut added_by_fp: HashMap<(u64, i64), Option<&str>> = HashMap::new();
    for &idx in added_indices {
        let file = &changed[idx];
        if file.mtime_ns == 0 {
            continue;
        }
        added_by_fp
            .entry((file.size_bytes, file.mtime_ns))
            .and_modify(|slot| *slot = None)
            .or_insert(Some(file.rel_path.as_str()));
    }
    let mut renames = Vec::new();
    for (fp, old_slot) in removed_by_fp {
        if let (Some(old_rel), Some(Some(new_rel))) = (old_slot, added_by_fp.get(&fp)) {
            renames.push((media_id(old_rel), media_id(new_rel)));
        }
    }
    renames
}

fn root_id(root: &Path) -> Result<FolderId, String> {
    folder_id(root).map_err(|err| format!("cannot read {}: {err}", root.display()))
}

struct ScanFlagGuard<'a>(&'a AtomicBool);

impl<'a> ScanFlagGuard<'a> {
    fn raise(flag: &'a AtomicBool) -> Self {
        flag.store(true, Ordering::SeqCst);
        Self(flag)
    }
}

impl Drop for ScanFlagGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

pub(crate) fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_extensions_case_insensitively() {
        assert_eq!(
            kind_for_path(Path::new("a/b/IMG.JPG")),
            Some(MediaKind::Photo)
        );
        assert_eq!(
            kind_for_path(Path::new("a/b/IMG.heic")),
            Some(MediaKind::Photo)
        );
        assert_eq!(
            kind_for_path(Path::new("a/b/IMG.HEIF")),
            Some(MediaKind::Photo)
        );
        assert_eq!(
            kind_for_path(Path::new("a/b/IMG.avif")),
            Some(MediaKind::Photo)
        );
        assert_eq!(kind_for_path(Path::new("clip.MoV")), Some(MediaKind::Video));
        assert_eq!(kind_for_path(Path::new("notes.txt")), None);
        assert_eq!(kind_for_path(Path::new("noext")), None);
    }
}
