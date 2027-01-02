use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use super::error::{ApiError, run_blocking};
use crate::config::{APP_NAME, ensure_private_dir, favorites_db_path, root_hash_prefix};
use crate::db::{Db, LibraryStats, MediaItem, media_id};
use crate::scanner::Scanner;
use crate::thumbs::{ThumbCache, safe_resolve_from_canonical};

/// Everything that belongs to one library folder.
///
/// Swapping this whole struct is what makes folders hot-swappable, and
/// in-flight requests keep using the snapshot they started with.
#[derive(Clone)]
pub struct ActiveLibrary {
    /// Library root as configured; originals are resolved against it.
    pub root_dir: PathBuf,
    /// Canonicalized root, populated lazily once `root_dir` exists so a drive
    /// that was missing at startup recovers automatically without extra syscalls
    /// on the hot path.
    canonical_root: Arc<OnceLock<PathBuf>>,
    pub db: Db,
    pub thumbs: Arc<ThumbCache>,
    pub scanner: Scanner,
}

impl ActiveLibrary {
    pub(super) fn from_parts(root_dir: PathBuf, scanner: Scanner, thumbs: Arc<ThumbCache>) -> Self {
        let canonical_root = Arc::new(OnceLock::new());
        if let Ok(canon) = std::fs::canonicalize(&root_dir) {
            let _ = canonical_root.set(canon);
        }
        Self {
            db: scanner.db().clone(),
            root_dir,
            canonical_root,
            thumbs,
            scanner,
        }
    }

    pub(super) fn open(
        root_dir: PathBuf,
        cache_dir: &Path,
        cache_base: Option<&Path>,
    ) -> Result<Self, String> {
        Self::open_with_favorites(root_dir, cache_dir, cache_base, &favorites_db_path())
    }

    pub(super) fn open_with_favorites(
        root_dir: PathBuf,
        cache_dir: &Path,
        cache_base: Option<&Path>,
        favorites_path: &Path,
    ) -> Result<Self, String> {
        let thumbs_dir = cache_dir.join("thumbs");
        for dir in [cache_dir, &thumbs_dir] {
            ensure_private_dir(dir)
                .map_err(|err| format!("cannot prepare {}: {err}", dir.display()))?;
        }
        let library_key = root_hash_prefix(&root_dir);
        let db = Db::open_with_favorites(
            &cache_dir.join("library.sqlite"),
            favorites_path,
            &library_key,
        )?;
        let mut excluded = vec![cache_dir.to_path_buf(), thumbs_dir.clone()];
        if let Some(base) = cache_base {
            excluded.push(base.to_path_buf());
        }
        if let Some(default_cache) = dirs::cache_dir() {
            excluded.push(default_cache.join(APP_NAME));
        }
        let canonical_root = Arc::new(OnceLock::new());
        if let Ok(canon) = std::fs::canonicalize(&root_dir) {
            let _ = canonical_root.set(canon);
        }
        Ok(Self {
            scanner: Scanner::with_excluded_dirs(db.clone(), root_dir.clone(), excluded),
            thumbs: Arc::new(ThumbCache::new(thumbs_dir)),
            canonical_root,
            root_dir,
            db,
        })
    }

    /// Resolve a library-relative path to an absolute path inside the canonical
    /// library root, lazily canonicalizing the root if it was unavailable at start.
    pub fn resolve_original(&self, rel_path: &str) -> Result<PathBuf, String> {
        if let Some(root_canon) = self.canonical_root.get() {
            return safe_resolve_from_canonical(root_canon, rel_path);
        }
        let root_canon = std::fs::canonicalize(&self.root_dir)
            .map_err(|err| format!("cannot resolve {}: {err}", self.root_dir.display()))?;
        let resolved = safe_resolve_from_canonical(&root_canon, rel_path)?;
        let _ = self.canonical_root.set(root_canon);
        Ok(resolved)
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
    let live: HashMap<String, (u64, i64)> = known
        .into_iter()
        .map(|(rel_path, fp)| (media_id(&rel_path), fp))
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
        let favs = cache_dir.join("favorites.sqlite");
        let thumb = cache_dir.join("thumbs/0123456789abcdef_1_5_sm.jpg");
        let _ = std::fs::remove_dir_all(&cache_dir);
        std::fs::create_dir_all(&root_dir).expect("create folders");
        std::fs::write(root_dir.join("a.jpg"), "photo").expect("write photo");
        let library = ActiveLibrary::open_with_favorites(root_dir.clone(), &cache_dir, None, &favs)
            .expect("open library");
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

        let library = ActiveLibrary::open_with_favorites(root_dir, &cache_dir, None, &favs)
            .expect("open library");
        assert_eq!(library.db.stats().expect("stats").total_photos, 1);
        prune_thumbs(&library.db, &library.thumbs);
        let kept = thumb.exists();
        drop(library);
        let _ = std::fs::remove_dir_all(&cache_dir);
        assert!(kept, "the thumbnail is deleted");
    }

    #[cfg(unix)]
    #[test]
    fn symlink_root_missing_at_start_resolves_once_target_appears() {
        let base =
            std::env::temp_dir().join(format!("diascope-symlink-root-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let target = base.join("nas/photos");
        let link = base.join("photos");
        let cache = base.join("cache");
        let favs = base.join("favorites.sqlite");
        std::fs::create_dir_all(&base).expect("create base");
        std::os::unix::fs::symlink(&target, &link).expect("create dangling symlink");

        let library = ActiveLibrary::open_with_favorites(link.clone(), &cache, None, &favs)
            .expect("open missing symlink library");
        assert!(library.resolve_original("a.jpg").is_err());

        // Now the NAS target appears.
        std::fs::create_dir_all(&target).expect("create target");
        std::fs::write(target.join("a.jpg"), b"photo").expect("write photo");
        let resolved = library
            .resolve_original("a.jpg")
            .expect("resolve after mount");
        assert_eq!(
            resolved,
            std::fs::canonicalize(target.join("a.jpg")).expect("canon")
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn cache_inside_library_is_not_indexed() {
        let base =
            std::env::temp_dir().join(format!("diascope-nested-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("photos");
        let cache = root.join("cache");
        let favs = base.join("favorites.sqlite");
        std::fs::create_dir_all(&root).expect("create root");
        std::fs::write(root.join("real.jpg"), b"photo").expect("write photo");

        let library = ActiveLibrary::open_with_favorites(root.clone(), &cache, Some(&cache), &favs)
            .expect("open library");
        // Write a thumbnail inside the cache directory inside the library root.
        std::fs::write(cache.join("thumbs/fake_1_1_sm.jpg"), b"thumb").expect("write thumb");
        let summary = library.scanner.scan_once().await.expect("scan");
        assert_eq!(
            summary.stats.total_photos, 1,
            "cache thumbnails must be skipped"
        );

        let _ = std::fs::remove_dir_all(&base);
    }
}
