use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::error::{ApiError, run_blocking};
use crate::config::ensure_private_dir;
use crate::db::{Db, LibraryStats, MediaItem, media_id};
use crate::scanner::Scanner;
use crate::thumbs::ThumbCache;

/// Everything that belongs to one library folder.
///
/// Swapping this whole struct is what makes folders hot-swappable, and
/// in-flight requests keep using the snapshot they started with.
#[derive(Clone)]
pub struct ActiveLibrary {
    /// Library root as configured; originals are resolved against it.
    pub root_dir: PathBuf,
    /// The same root, canonicalized once so ranged requests need no syscall.
    pub canonical_root: PathBuf,
    pub db: Db,
    pub thumbs: Arc<ThumbCache>,
    pub scanner: Scanner,
}

impl ActiveLibrary {
    pub(super) fn open(root_dir: PathBuf, cache_dir: &Path) -> Result<Self, String> {
        let thumbs_dir = cache_dir.join("thumbs");
        for dir in [cache_dir, &thumbs_dir] {
            ensure_private_dir(dir)
                .map_err(|err| format!("cannot prepare {}: {err}", dir.display()))?;
        }
        let db = Db::open(&cache_dir.join("library.sqlite"))?;
        Ok(Self {
            scanner: Scanner::new(db.clone(), root_dir.clone()),
            thumbs: Arc::new(ThumbCache::new(thumbs_dir)),
            canonical_root: std::fs::canonicalize(&root_dir).unwrap_or_else(|_| root_dir.clone()),
            root_dir,
            db,
        })
    }

    /// Library root rendered for the status endpoint and the startup banner.
    pub(super) fn root_display(&self) -> String {
        self.root_dir.display().to_string()
    }

    /// Just the folder name, for pages on other devices: the host's full
    /// filesystem path is none of their business.
    pub(super) fn root_name(&self) -> String {
        self.root_dir
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Library".to_owned())
    }

    /// Load one indexed item, mapping "missing" onto a `404`.
    pub(super) async fn item(&self, id: String) -> Result<MediaItem, ApiError> {
        let db = self.db.clone();
        run_blocking(move || db.get_by_id(&id))
            .await?
            .ok_or_else(|| ApiError::not_found("media not found"))
    }

    pub(super) async fn stats(&self) -> Result<LibraryStats, ApiError> {
        let db = self.db.clone();
        run_blocking(move || db.stats()).await
    }

    /// Scan the folder again, unless a scan is running already.
    pub fn rescan(&self) -> bool {
        let scanner = self.scanner.clone();
        let started = scanner.begin_scan();
        if started {
            tokio::spawn(async move {
                if let Err(err) = scanner.scan_once().await {
                    eprintln!("diascope: rescan failed: {err}");
                }
            });
        }
        started
    }

    pub(super) fn start_indexing(&self, watch: bool) {
        let scanner = self.scanner.clone();
        scanner.begin_scan();
        tokio::spawn(async move {
            if watch {
                let watched = scanner.clone();
                let started = tokio::task::spawn_blocking(move || watched.spawn_watcher()).await;
                if let Err(err) = started.unwrap_or_else(|err| Err(err.to_string())) {
                    eprintln!("diascope: new files only show up after a rescan: {err}");
                }
            }
            match scanner.scan_once().await {
                Ok(summary) => println!(
                    "diascope: indexed {} new, {} removed ({} photos, {} videos)",
                    summary.added,
                    summary.removed,
                    summary.stats.total_photos,
                    summary.stats.total_videos,
                ),
                Err(err) => eprintln!("diascope: scan failed: {err}"),
            }
        });
    }
}

/// Drop every cached thumbnail the index no longer asks for.
///
/// A damaged index yields no fingerprints at all, and then nothing is deleted:
/// losing thumbnails is worse than keeping a few stale ones.
pub(super) fn prune_thumbs(db: &Db, thumbs: &ThumbCache) {
    let Ok(known) = db.existing_fingerprints() else {
        return;
    };
    let live: HashMap<String, i64> = known
        .into_iter()
        .map(|(rel_path, (_, mtime_ns))| (media_id(&rel_path), mtime_ns))
        .collect();
    thumbs.prune(&live);
}

#[cfg(test)]
mod tests {
    use std::io::{Seek, SeekFrom, Write};

    use super::*;

    #[tokio::test]
    async fn a_damaged_index_deletes_no_thumbnails() {
        let name = format!("diascope-damaged-index-{}", std::process::id());
        let cache_dir = std::env::temp_dir().join(name);
        let root_dir = cache_dir.join("photos");
        let thumb = cache_dir.join("thumbs/0123456789abcdef_1_sm.jpg");
        let _ = std::fs::remove_dir_all(&cache_dir);
        std::fs::create_dir_all(&root_dir).expect("create folders");
        std::fs::write(root_dir.join("a.jpg"), "photo").expect("write photo");
        let library = ActiveLibrary::open(root_dir.clone(), &cache_dir).expect("open library");
        library.scanner.scan_once().await.expect("scan");
        std::fs::write(&thumb, "thumbnail").expect("write thumbnail");
        drop(library);

        let path = cache_dir.join("library.sqlite");
        let sql = "SELECT (rootpage - 1) * page_size FROM sqlite_master, pragma_page_size \
                   WHERE name = 'media'";
        let index = rusqlite::Connection::open(&path).expect("open index");
        let table: i64 = index.query_row(sql, [], |row| row.get(0)).expect("page");
        drop(index);
        let mut file = std::fs::File::options()
            .write(true)
            .open(&path)
            .expect("open index file");
        file.seek(SeekFrom::Start(table as u64))
            .and_then(|_| file.write_all(&[0xFF; 100]))
            .expect("damage the table");

        let library = ActiveLibrary::open(root_dir, &cache_dir).expect("open library");
        assert_eq!(library.db.stats().expect("stats").total_photos, 1);
        prune_thumbs(&library.db, &library.thumbs);
        let kept = thumb.exists();
        drop(library);
        let _ = std::fs::remove_dir_all(&cache_dir);
        assert!(kept, "the thumbnail is deleted");
    }
}
