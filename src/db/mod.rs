//! SQLite metadata index.
//!
//! The database lives in the cache directory, never inside the library folder,
//! and stores one row per media file. `id` is derived from the normalized
//! relative path so it is stable across rescans without any external state.

mod query;
mod summary;

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use rusqlite::functions::FunctionFlags;
use rusqlite::{Connection, OptionalExtension, Params, Row, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::config::ensure_private_dir;
pub use query::{MediaPage, MediaQuery, TimelineItem};
use summary::CachedSummary;
pub use summary::{FolderEntry, LibraryStats};

const COLUMNS: &str = "id, rel_path, folder, filename, kind, size_bytes, mtime_ns, taken_at, \
                       width, height, orientation, camera_make, camera_model, lens_model, \
                       focal_length, aperture, exposure, iso, duration_ms, blur_hex";

const SCHEMA: &str = r"
CREATE TABLE IF NOT EXISTS media (
    id            TEXT    PRIMARY KEY,
    rel_path      TEXT    NOT NULL UNIQUE,
    folder        TEXT    NOT NULL,
    filename      TEXT    NOT NULL,
    kind          TEXT    NOT NULL,
    size_bytes    INTEGER NOT NULL,
    mtime_ns      INTEGER NOT NULL,
    taken_at      INTEGER NOT NULL,
    width         INTEGER NOT NULL,
    height        INTEGER NOT NULL,
    orientation   INTEGER NOT NULL,
    camera_make   TEXT,
    camera_model  TEXT,
    lens_model    TEXT,
    focal_length  TEXT,
    aperture      TEXT,
    exposure      TEXT,
    iso           INTEGER,
    duration_ms   INTEGER,
    blur_hex      TEXT,
    probed        INTEGER NOT NULL DEFAULT 1
);
DROP INDEX IF EXISTS media_taken_idx;
DROP INDEX IF EXISTS media_folder_taken_idx;
CREATE INDEX IF NOT EXISTS media_by_date ON media (taken_at DESC, id DESC, folder);
CREATE INDEX IF NOT EXISTS media_by_kind ON media (kind, taken_at DESC, id DESC, folder);
CREATE INDEX IF NOT EXISTS media_by_folder
    ON media (folder, taken_at DESC, id DESC, kind, size_bytes);
CREATE TABLE IF NOT EXISTS starred (
    id          TEXT    PRIMARY KEY,
    starred_at  INTEGER NOT NULL
);
";

const WALL_CLOCK_DATES: i64 = 1;
const HEIF_ORIENTATION: i64 = 2;
const METADATA_REREAD: i64 = 3;

/// Kind of a media file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MediaKind {
    /// A still image.
    Photo,
    /// A video clip.
    Video,
}

impl MediaKind {
    /// Stable string representation used in the database and the API.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Photo => "photo",
            Self::Video => "video",
        }
    }

    /// Parse a kind coming from the database or a query string.
    pub fn from_label(label: &str) -> Option<Self> {
        match label.trim().to_ascii_lowercase().as_str() {
            "photo" | "photos" | "image" | "img" => Some(Self::Photo),
            "video" | "videos" | "vid" | "movie" => Some(Self::Video),
            _ => None,
        }
    }
}

/// One indexed media file.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaItem {
    /// 16 hex characters of the SHA-256 of `rel_path`.
    pub id: String,
    /// Path relative to the library root, always using `/` separators.
    pub rel_path: String,
    /// Directory of `rel_path`, `""` for files in the library root.
    pub folder: String,
    /// File name including extension.
    pub filename: String,
    /// Photo or video.
    pub kind: MediaKind,
    /// File size in bytes.
    pub size_bytes: u64,
    /// Modification time in nanoseconds since the Unix epoch.
    pub mtime_ns: i64,
    /// Local wall-clock time of capture (falls back to `mtime`), in seconds
    /// since 1970 as if that clock ran on UTC.
    pub taken_at: i64,
    /// Display width in pixels, honouring EXIF orientation.
    pub width: u32,
    /// Display height in pixels, honouring EXIF orientation.
    pub height: u32,
    /// EXIF orientation, `1..=8`.
    pub orientation: u16,
    /// Camera manufacturer.
    pub camera_make: Option<String>,
    /// Camera model.
    pub camera_model: Option<String>,
    /// Lens model.
    pub lens_model: Option<String>,
    /// Focal length, e.g. `"35 mm"`.
    pub focal_length: Option<String>,
    /// Aperture, e.g. `"f/1.8"`.
    pub aperture: Option<String>,
    /// Exposure time, e.g. `"1/250 s"`.
    pub exposure: Option<String>,
    /// ISO sensitivity.
    pub iso: Option<u32>,
    /// Video duration in milliseconds.
    pub duration_ms: Option<u64>,
    /// Reserved for a low-resolution placeholder colour/hash.
    pub blur_hex: Option<String>,
}

const FINGERPRINTS_UNDER: &str = "SELECT rel_path, size_bytes, mtime_ns FROM media \
     WHERE rel_path = ?1 OR (rel_path >= ?2 AND rel_path < ?3)";
const SCAN_FINGERPRINTS_UNDER: &str = "SELECT rel_path, size_bytes, mtime_ns, probed FROM media \
     WHERE rel_path = ?1 OR (rel_path >= ?2 AND rel_path < ?3)";

pub type Fingerprints = HashMap<String, (u64, i64)>;
pub(crate) type ScanFingerprints = HashMap<String, (u64, i64, bool)>;

/// Handle to the SQLite index. Cheap to clone.
#[derive(Clone)]
pub struct Db {
    reader: Arc<Mutex<Connection>>,
    writer: Arc<Mutex<Connection>>,
    /// When `Some`, favorites are stored in the attached `fav.favorites` table
    /// keyed by this library hash instead of `main.starred`.
    favorites_key: Option<Arc<str>>,
    summary: Arc<Mutex<Option<CachedSummary>>>,
}

/// Stable identifier for a normalized relative path.
pub fn media_id(rel_path: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(rel_path.as_bytes());
    let digest = hasher.finalize();

    let mut out = String::with_capacity(16);
    for byte in digest.iter().take(8) {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

impl Db {
    /// Open (and create if needed) the database at `path`.
    pub fn open(path: &Path) -> Result<Self, String> {
        Self::open_internal(path, None)
    }

    /// Open the index at `path`, keeping favorites in a separate database at
    /// `favorites_path` keyed by `library_key` so clearing the cache preserves
    /// all starred items.
    pub fn open_with_favorites(
        path: &Path,
        favorites_path: &Path,
        library_key: &str,
    ) -> Result<Self, String> {
        Self::open_internal(path, Some((favorites_path, library_key)))
    }

    fn open_internal(path: &Path, favorites: Option<(&Path, &str)>) -> Result<Self, String> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)
                .map_err(|err| format!("cannot create {}: {err}", parent.display()))?;
        }
        let connect = || {
            Connection::open(path).map_err(|err| format!("cannot open {}: {err}", path.display()))
        };
        let mut writer = prepare_writer(connect()?)?;
        let mut reader = prepare_reader(connect()?)?;
        let favorites_key = match favorites {
            Some((fav_path, library_key)) => {
                match attach_favorites(&mut writer, &mut reader, fav_path, library_key) {
                    Ok(()) => Some(Arc::from(library_key)),
                    Err(err) => {
                        eprintln!("diascope: keeping favorites in cache database ({err})");
                        None
                    }
                }
            }
            None => None,
        };
        Ok(Self::new(
            Arc::new(Mutex::new(reader)),
            Arc::new(Mutex::new(writer)),
            favorites_key,
        ))
    }

    /// Open a throwaway in-memory database (used by tests).
    pub fn open_in_memory() -> Result<Self, String> {
        let conn = Connection::open_in_memory().map_err(sql_err)?;
        let conn = Arc::new(Mutex::new(prepare_writer(conn)?));
        Ok(Self::new(conn.clone(), conn, None))
    }

    fn new(
        reader: Arc<Mutex<Connection>>,
        writer: Arc<Mutex<Connection>>,
        favorites_key: Option<Arc<str>>,
    ) -> Self {
        Self {
            reader,
            writer,
            favorites_key,
            summary: Arc::default(),
        }
    }

    /// Fingerprints (`rel_path -> (size_bytes, mtime_ns)`) of indexed files.
    ///
    /// Used by the scanner to skip unchanged files without touching them.
    pub fn existing_fingerprints(&self) -> Result<Fingerprints, String> {
        self.fingerprints("SELECT rel_path, size_bytes, mtime_ns FROM media", [])
    }

    pub fn fingerprints_under(&self, rel_path: &str) -> Result<Fingerprints, String> {
        let (first, last) = descendants(rel_path);
        self.fingerprints(FINGERPRINTS_UNDER, params![rel_path, first, last])
    }

    pub(crate) fn scan_fingerprints(&self) -> Result<ScanFingerprints, String> {
        self.scan_fingerprints_sql(
            "SELECT rel_path, size_bytes, mtime_ns, probed FROM media",
            [],
        )
    }

    pub(crate) fn scan_fingerprints_under(
        &self,
        rel_path: &str,
    ) -> Result<ScanFingerprints, String> {
        let (first, last) = descendants(rel_path);
        self.scan_fingerprints_sql(SCAN_FINGERPRINTS_UNDER, params![rel_path, first, last])
    }

    fn fingerprints(&self, sql: &str, params: impl Params) -> Result<Fingerprints, String> {
        let reader = lock(&self.reader)?;
        let mut stmt = reader.prepare_cached(sql).map_err(sql_err)?;
        let rows = stmt
            .query_map(params, |row| {
                Ok((row.get(0)?, (row.get::<_, i64>(1)? as u64, row.get(2)?)))
            })
            .map_err(sql_err)?;
        rows.collect::<Result<_, _>>().map_err(sql_err)
    }

    fn scan_fingerprints_sql(
        &self,
        sql: &str,
        params: impl Params,
    ) -> Result<ScanFingerprints, String> {
        let reader = lock(&self.reader)?;
        let mut stmt = reader.prepare_cached(sql).map_err(sql_err)?;
        let rows = stmt
            .query_map(params, |row| {
                Ok((
                    row.get(0)?,
                    (
                        row.get::<_, i64>(1)? as u64,
                        row.get(2)?,
                        row.get::<_, i64>(3)? != 0,
                    ),
                ))
            })
            .map_err(sql_err)?;
        rows.collect::<Result<_, _>>().map_err(sql_err)
    }

    /// Insert or replace a batch of items inside a single transaction.
    pub fn upsert_batch(&self, items: &[MediaItem]) -> Result<(), String> {
        self.upsert_iter(items.iter().map(|item| (item, true)))
    }

    /// Insert or replace a batch of scanned items along with whether metadata
    /// probing succeeded or was definitively rejected.
    pub(crate) fn upsert_scanned_batch(&self, items: &[(MediaItem, bool)]) -> Result<(), String> {
        self.upsert_iter(items.iter().map(|(item, probed)| (item, *probed)))
    }

    fn upsert_iter<'a>(
        &self,
        items: impl ExactSizeIterator<Item = (&'a MediaItem, bool)>,
    ) -> Result<(), String> {
        if items.len() == 0 {
            return Ok(());
        }
        let mut writer = lock(&self.writer)?;
        let tx = writer.transaction().map_err(sql_err)?;
        {
            let mut stmt = tx
                .prepare_cached(
                    "INSERT OR REPLACE INTO media (
                        id, rel_path, folder, filename, kind, size_bytes, mtime_ns, taken_at,
                        width, height, orientation, camera_make, camera_model, lens_model,
                        focal_length, aperture, exposure, iso, duration_ms, blur_hex, probed
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15,
                               ?16, ?17, ?18, ?19, ?20, ?21)",
                )
                .map_err(sql_err)?;

            for (item, probed) in items {
                let size_bytes = i64::try_from(item.size_bytes).unwrap_or(i64::MAX);
                let duration_ms = item
                    .duration_ms
                    .map(|v| i64::try_from(v).unwrap_or(i64::MAX));
                let iso = item.iso.map(i64::from);
                let width = i64::from(item.width);
                let height = i64::from(item.height);
                let orientation = i64::from(item.orientation);
                let probed = i64::from(probed);

                stmt.execute(params![
                    item.id,
                    item.rel_path,
                    item.folder,
                    item.filename,
                    item.kind.as_str(),
                    size_bytes,
                    item.mtime_ns,
                    item.taken_at,
                    width,
                    height,
                    orientation,
                    item.camera_make,
                    item.camera_model,
                    item.lens_model,
                    item.focal_length,
                    item.aperture,
                    item.exposure,
                    iso,
                    duration_ms,
                    item.blur_hex,
                    probed,
                ])
                .map_err(sql_err)?;
            }
        }
        tx.commit().map_err(sql_err)
    }

    /// Delete rows whose `rel_path` is no longer present in the library.
    ///
    /// Returns the removed ids so that orphaned thumbnails can be cleaned up.
    pub fn remove_missing(&self, live_rel_paths: &HashSet<String>) -> Result<Vec<String>, String> {
        let missing: Vec<String> = self
            .existing_fingerprints()?
            .into_keys()
            .filter(|rel_path| !live_rel_paths.contains(rel_path))
            .collect();
        self.remove_paths(&missing)?;
        Ok(missing.iter().map(|rel_path| media_id(rel_path)).collect())
    }

    pub fn remove_paths(&self, rel_paths: &[String]) -> Result<(), String> {
        if rel_paths.is_empty() {
            return Ok(());
        }
        let mut writer = lock(&self.writer)?;
        let tx = writer.transaction().map_err(sql_err)?;
        {
            let mut delete = tx
                .prepare_cached("DELETE FROM media WHERE rel_path = ?1")
                .map_err(sql_err)?;
            for rel_path in rel_paths {
                delete.execute(params![rel_path]).map_err(sql_err)?;
            }
        }
        tx.commit().map_err(sql_err)
    }

    pub fn foreign_version(&self) -> Result<i64, String> {
        data_version(&*lock(&self.writer)?)
    }

    /// Fetch a single item by id.
    pub fn get_by_id(&self, id: &str) -> Result<Option<MediaItem>, String> {
        let reader = lock(&self.reader)?;
        let mut stmt = reader
            .prepare_cached(&format!("SELECT {COLUMNS} FROM media WHERE id = ?1"))
            .map_err(sql_err)?;
        stmt.query_row(params![id], row_to_item)
            .optional()
            .map_err(sql_err)
    }

    /// All starred media ids (as parsed `u64` timeline ids) stored in Diascope's favorites store.
    pub fn starred_ids(&self) -> Result<HashSet<u64>, String> {
        let reader = lock(&self.reader)?;
        let mut out = HashSet::new();
        if let Some(key) = self.favorites_key.as_deref() {
            let mut stmt = reader
                .prepare_cached("SELECT id FROM fav.favorites WHERE library_key = ?1")
                .map_err(sql_err)?;
            let rows = stmt
                .query_map(params![key], |row| row.get::<_, String>(0))
                .map_err(sql_err)?;
            for row in rows {
                let id = row.map_err(sql_err)?;
                if let Ok(parsed) = u64::from_str_radix(&id, 16) {
                    out.insert(parsed);
                }
            }
        } else {
            let mut stmt = reader
                .prepare_cached("SELECT id FROM starred")
                .map_err(sql_err)?;
            let rows = stmt
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(sql_err)?;
            for row in rows {
                let id = row.map_err(sql_err)?;
                if let Ok(parsed) = u64::from_str_radix(&id, 16) {
                    out.insert(parsed);
                }
            }
        }
        Ok(out)
    }

    /// Toggle whether `id` is starred. Returns the new starred state.
    pub fn toggle_star(&self, id: &str) -> Result<bool, String> {
        let writer = lock(&self.writer)?;
        let now = unix_now_secs();
        if let Some(key) = self.favorites_key.as_deref() {
            let exists: bool = writer
                .prepare_cached("SELECT 1 FROM fav.favorites WHERE library_key = ?1 AND id = ?2")
                .map_err(sql_err)?
                .query_row(params![key, id], |_| Ok(true))
                .optional()
                .map_err(sql_err)?
                .unwrap_or(false);
            if exists {
                writer
                    .execute(
                        "DELETE FROM fav.favorites WHERE library_key = ?1 AND id = ?2",
                        params![key, id],
                    )
                    .map_err(sql_err)?;
                Ok(false)
            } else {
                writer
                    .execute(
                        "INSERT OR REPLACE INTO fav.favorites (library_key, id, starred_at) \
                         VALUES (?1, ?2, ?3)",
                        params![key, id, now],
                    )
                    .map_err(sql_err)?;
                Ok(true)
            }
        } else {
            let exists: bool = writer
                .prepare_cached("SELECT 1 FROM starred WHERE id = ?1")
                .map_err(sql_err)?
                .query_row(params![id], |_| Ok(true))
                .optional()
                .map_err(sql_err)?
                .unwrap_or(false);
            if exists {
                writer
                    .execute("DELETE FROM starred WHERE id = ?1", params![id])
                    .map_err(sql_err)?;
                Ok(false)
            } else {
                writer
                    .execute(
                        "INSERT OR REPLACE INTO starred (id, starred_at) VALUES (?1, ?2)",
                        params![id, now],
                    )
                    .map_err(sql_err)?;
                Ok(true)
            }
        }
    }

    /// Batch-star or unstar a list of media ids.
    pub fn set_starred(&self, ids: &[String], starred: bool) -> Result<(), String> {
        if ids.is_empty() {
            return Ok(());
        }
        let mut writer = lock(&self.writer)?;
        let tx = writer.transaction().map_err(sql_err)?;
        let now = unix_now_secs();
        if let Some(key) = self.favorites_key.as_deref() {
            if starred {
                let mut stmt = tx
                    .prepare_cached(
                        "INSERT OR REPLACE INTO fav.favorites (library_key, id, starred_at) \
                         VALUES (?1, ?2, ?3)",
                    )
                    .map_err(sql_err)?;
                for id in ids {
                    stmt.execute(params![key, id, now]).map_err(sql_err)?;
                }
            } else {
                let mut stmt = tx
                    .prepare_cached("DELETE FROM fav.favorites WHERE library_key = ?1 AND id = ?2")
                    .map_err(sql_err)?;
                for id in ids {
                    stmt.execute(params![key, id]).map_err(sql_err)?;
                }
            }
        } else if starred {
            let mut stmt = tx
                .prepare_cached("INSERT OR REPLACE INTO starred (id, starred_at) VALUES (?1, ?2)")
                .map_err(sql_err)?;
            for id in ids {
                stmt.execute(params![id, now]).map_err(sql_err)?;
            }
        } else {
            let mut stmt = tx
                .prepare_cached("DELETE FROM starred WHERE id = ?1")
                .map_err(sql_err)?;
            for id in ids {
                stmt.execute(params![id]).map_err(sql_err)?;
            }
        }
        tx.commit().map_err(sql_err)
    }

    /// Move stars from old media ids to new media ids after files or folders
    /// were renamed or moved.
    pub fn move_stars(&self, renames: &[(String, String)]) -> Result<(), String> {
        if renames.is_empty() {
            return Ok(());
        }
        let mut writer = lock(&self.writer)?;
        let tx = writer.transaction().map_err(sql_err)?;
        if let Some(key) = self.favorites_key.as_deref() {
            let mut find = tx
                .prepare_cached(
                    "SELECT starred_at FROM fav.favorites WHERE library_key = ?1 AND id = ?2",
                )
                .map_err(sql_err)?;
            let mut insert = tx
                .prepare_cached(
                    "INSERT OR REPLACE INTO fav.favorites (library_key, id, starred_at) \
                     VALUES (?1, ?2, ?3)",
                )
                .map_err(sql_err)?;
            let mut delete = tx
                .prepare_cached("DELETE FROM fav.favorites WHERE library_key = ?1 AND id = ?2")
                .map_err(sql_err)?;
            for (old_id, new_id) in renames {
                if old_id == new_id {
                    continue;
                }
                if let Some(starred_at) = find
                    .query_row(params![key, old_id], |row| row.get::<_, i64>(0))
                    .optional()
                    .map_err(sql_err)?
                {
                    insert
                        .execute(params![key, new_id, starred_at])
                        .map_err(sql_err)?;
                    delete.execute(params![key, old_id]).map_err(sql_err)?;
                }
            }
        } else {
            let mut find = tx
                .prepare_cached("SELECT starred_at FROM starred WHERE id = ?1")
                .map_err(sql_err)?;
            let mut insert = tx
                .prepare_cached("INSERT OR REPLACE INTO starred (id, starred_at) VALUES (?1, ?2)")
                .map_err(sql_err)?;
            let mut delete = tx
                .prepare_cached("DELETE FROM starred WHERE id = ?1")
                .map_err(sql_err)?;
            for (old_id, new_id) in renames {
                if old_id == new_id {
                    continue;
                }
                if let Some(starred_at) = find
                    .query_row(params![old_id], |row| row.get::<_, i64>(0))
                    .optional()
                    .map_err(sql_err)?
                {
                    insert
                        .execute(params![new_id, starred_at])
                        .map_err(sql_err)?;
                    delete.execute(params![old_id]).map_err(sql_err)?;
                }
            }
        }
        tx.commit().map_err(sql_err)
    }
}

fn unix_now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn prepare_reader(conn: Connection) -> Result<Connection, String> {
    conn.busy_timeout(Duration::from_secs(5)).map_err(sql_err)?;
    conn.pragma_update(None, "cache_size", -8000)
        .map_err(sql_err)?;
    register_functions(&conn)?;
    Ok(conn)
}

fn prepare_writer(mut conn: Connection) -> Result<Connection, String> {
    conn.busy_timeout(Duration::from_secs(5)).map_err(sql_err)?;
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA temp_store = MEMORY;
         PRAGMA wal_autocheckpoint = 8000;
         PRAGMA journal_size_limit = 16777216;",
    )
    .map_err(sql_err)?;
    conn.execute_batch(SCHEMA).map_err(sql_err)?;
    ensure_media_columns(&conn).map_err(sql_err)?;
    if let Err(err) = let_next_scan_correct_the_dates(&mut conn) {
        eprintln!("diascope: old dates are not corrected yet: {err}");
    }
    register_functions(&conn)?;
    Ok(conn)
}

fn ensure_media_columns(conn: &Connection) -> rusqlite::Result<()> {
    let mut stmt = conn.prepare("PRAGMA table_info(media)")?;
    let has_probed = stmt
        .query_map([], |row| row.get::<_, String>(1))?
        .any(|name| name.is_ok_and(|col| col == "probed"));
    if !has_probed {
        conn.execute(
            "ALTER TABLE media ADD COLUMN probed INTEGER NOT NULL DEFAULT 1",
            [],
        )?;
    }
    Ok(())
}

fn attach_favorites(
    writer: &mut Connection,
    reader: &mut Connection,
    favorites_path: &Path,
    library_key: &str,
) -> Result<(), String> {
    if let Some(parent) = favorites_path.parent()
        && !parent.as_os_str().is_empty()
    {
        ensure_private_dir(parent)
            .map_err(|err| format!("cannot create {}: {err}", parent.display()))?;
    }
    let fav_str = favorites_path
        .to_str()
        .ok_or_else(|| format!("non-UTF-8 favorites path: {}", favorites_path.display()))?;

    writer
        .execute("ATTACH DATABASE ?1 AS fav", params![fav_str])
        .map_err(sql_err)?;
    writer
        .execute_batch(
            "PRAGMA fav.journal_mode = WAL;
             PRAGMA fav.synchronous = NORMAL;
             CREATE TABLE IF NOT EXISTS fav.favorites (
                 library_key TEXT    NOT NULL,
                 id          TEXT    NOT NULL,
                 starred_at  INTEGER NOT NULL,
                 PRIMARY KEY (library_key, id)
             );",
        )
        .map_err(sql_err)?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(favorites_path, std::fs::Permissions::from_mode(0o600));
    }

    // Migrate any legacy favorites stored inside the cache database so they
    // survive cache deletion from now on.
    let legacy_count: i64 = writer
        .query_row("SELECT COUNT(*) FROM main.starred", [], |row| row.get(0))
        .unwrap_or(0);
    if legacy_count > 0 {
        writer
            .execute(
                "INSERT OR IGNORE INTO fav.favorites (library_key, id, starred_at) \
                 SELECT ?1, id, starred_at FROM main.starred",
                params![library_key],
            )
            .map_err(sql_err)?;
        writer
            .execute("DELETE FROM main.starred", [])
            .map_err(sql_err)?;
    }

    reader
        .execute("ATTACH DATABASE ?1 AS fav", params![fav_str])
        .map_err(sql_err)?;
    Ok(())
}

/// Register Unicode-aware case-insensitive substring matching for search.
fn register_functions(conn: &Connection) -> Result<(), String> {
    let flags = FunctionFlags::SQLITE_UTF8
        | FunctionFlags::SQLITE_DETERMINISTIC
        | FunctionFlags::SQLITE_INNOCUOUS;
    conn.create_scalar_function("contains_ci", 2, flags, |ctx| {
        let rusqlite::types::ValueRef::Text(haystack) = ctx.get_raw(0) else {
            return Ok(false);
        };
        let rusqlite::types::ValueRef::Text(needle_lower) = ctx.get_raw(1) else {
            return Ok(false);
        };
        if haystack.is_ascii() && needle_lower.is_ascii() {
            return Ok(contains_ascii_ci(haystack, needle_lower));
        }
        let (Ok(haystack), Ok(needle_lower)) = (
            std::str::from_utf8(haystack),
            std::str::from_utf8(needle_lower),
        ) else {
            return Ok(false);
        };
        Ok(haystack.to_lowercase().contains(needle_lower))
    })
    .map_err(sql_err)
}

fn contains_ascii_ci(haystack: &[u8], needle_lower: &[u8]) -> bool {
    if needle_lower.is_empty() {
        return true;
    }
    if needle_lower.len() > haystack.len() {
        return false;
    }
    let first = needle_lower[0];
    let limit = haystack.len() - needle_lower.len();
    for start in 0..=limit {
        if haystack[start].to_ascii_lowercase() == first
            && haystack[start + 1..start + needle_lower.len()]
                .iter()
                .zip(&needle_lower[1..])
                .all(|(a, b)| a.to_ascii_lowercase() == *b)
        {
            return true;
        }
    }
    false
}

fn let_next_scan_correct_the_dates(conn: &mut Connection) -> rusqlite::Result<()> {
    let tx = conn.transaction()?;
    let version: i64 = tx.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version < WALL_CLOCK_DATES {
        tx.execute("UPDATE media SET size_bytes = size_bytes + 1", [])?;
        tx.pragma_update(None, "user_version", WALL_CLOCK_DATES)?;
    }
    if version < HEIF_ORIENTATION {
        tx.execute(
            "UPDATE media SET size_bytes = size_bytes + 1 \
             WHERE kind = 'photo' AND (lower(filename) LIKE '%.heic' \
             OR lower(filename) LIKE '%.heif' OR lower(filename) LIKE '%.avif')",
            [],
        )?;
        tx.pragma_update(None, "user_version", HEIF_ORIENTATION)?;
    }
    if version < METADATA_REREAD {
        tx.execute(
            "UPDATE media SET probed = 0 \
             WHERE kind = 'photo' OR (width = 0 AND duration_ms IS NULL)",
            [],
        )?;
        tx.pragma_update(None, "user_version", METADATA_REREAD)?;
    }
    tx.commit()
}

fn lock(conn: &Mutex<Connection>) -> Result<MutexGuard<'_, Connection>, String> {
    conn.lock()
        .map_err(|_| "database lock poisoned".to_string())
}

fn data_version(conn: &Connection) -> Result<i64, String> {
    conn.prepare_cached("PRAGMA data_version")
        .and_then(|mut stmt| stmt.query_row([], |row| row.get(0)))
        .map_err(sql_err)
}

fn descendants(path: &str) -> (String, String) {
    (format!("{path}/"), format!("{path}0"))
}

fn row_to_item(row: &Row<'_>) -> rusqlite::Result<MediaItem> {
    let kind: String = row.get(4)?;
    Ok(MediaItem {
        id: row.get(0)?,
        rel_path: row.get(1)?,
        folder: row.get(2)?,
        filename: row.get(3)?,
        kind: MediaKind::from_label(&kind).unwrap_or(MediaKind::Photo),
        size_bytes: u64::try_from(row.get::<_, i64>(5)?).unwrap_or(0),
        mtime_ns: row.get(6)?,
        taken_at: row.get(7)?,
        width: u32::try_from(row.get::<_, i64>(8)?).unwrap_or(0),
        height: u32::try_from(row.get::<_, i64>(9)?).unwrap_or(0),
        orientation: u16::try_from(row.get::<_, i64>(10)?).unwrap_or(1),
        camera_make: row.get(11)?,
        camera_model: row.get(12)?,
        lens_model: row.get(13)?,
        focal_length: row.get(14)?,
        aperture: row.get(15)?,
        exposure: row.get(16)?,
        iso: row
            .get::<_, Option<i64>>(17)?
            .map(|value| u32::try_from(value).unwrap_or(0)),
        duration_ms: row
            .get::<_, Option<i64>>(18)?
            .map(|value| u64::try_from(value).unwrap_or(0)),
        blur_hex: row.get(19)?,
    })
}

fn sql_err(err: rusqlite::Error) -> String {
    format!("sqlite error: {err}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_item(rel_path: &str, taken_at: i64) -> MediaItem {
        let (folder, filename) = rel_path.rsplit_once('/').unwrap_or(("", rel_path));
        MediaItem {
            id: media_id(rel_path),
            rel_path: rel_path.to_owned(),
            folder: folder.to_owned(),
            filename: filename.to_owned(),
            kind: MediaKind::Photo,
            size_bytes: 512,
            mtime_ns: 1,
            taken_at,
            width: 400,
            height: 300,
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
        }
    }

    /// Two indexed rows: `sub/b.jpg` is the newer one.
    fn two_items(db: &Db) -> [MediaItem; 2] {
        let items = [
            sample_item("a.jpg", 1_749_771_000),
            sample_item("sub/b.jpg", 1_749_771_600),
        ];
        db.upsert_batch(&items).expect("upsert");
        items
    }

    fn timeline_id(id: &str) -> u64 {
        u64::from_str_radix(id, 16).expect("hex id")
    }

    #[test]
    fn toggling_and_batching_stars_is_remembered() {
        let db = Db::open_in_memory().expect("in-memory db");
        let items = two_items(&db);
        let (first, second) = (timeline_id(&items[0].id), timeline_id(&items[1].id));

        assert!(db.starred_ids().expect("starred").is_empty());

        assert!(
            db.toggle_star(&items[0].id).expect("toggle"),
            "an unstarred id becomes starred"
        );
        assert_eq!(db.starred_ids().expect("starred"), HashSet::from([first]));

        assert!(
            !db.toggle_star(&items[0].id).expect("toggle"),
            "a starred id becomes unstarred"
        );
        assert!(db.starred_ids().expect("starred").is_empty());

        db.set_starred(&[items[0].id.clone(), items[1].id.clone()], true)
            .expect("star both");
        assert_eq!(
            db.starred_ids().expect("starred"),
            HashSet::from([first, second])
        );

        db.set_starred(std::slice::from_ref(&items[0].id), false)
            .expect("unstar one");
        assert_eq!(db.starred_ids().expect("starred"), HashSet::from([second]));

        db.set_starred(&[], true).expect("empty batch");
        assert_eq!(db.starred_ids().expect("starred"), HashSet::from([second]));
    }

    #[test]
    fn only_starred_media_is_listed_with_the_starred_filter() {
        let db = Db::open_in_memory().expect("in-memory db");
        let items = two_items(&db);
        let starred_only = MediaQuery {
            starred_only: true,
            ..Default::default()
        };

        let page = db.query_media(&starred_only).expect("query");
        assert!(page.items.is_empty(), "nothing is starred yet");
        assert_eq!(
            db.query_media(&MediaQuery::default())
                .expect("query")
                .items
                .len(),
            2
        );

        db.set_starred(std::slice::from_ref(&items[1].id), true)
            .expect("star");
        let page = db.query_media(&starred_only).expect("query");
        assert_eq!(page.items.len(), 1, "only the starred item is listed");
        assert_eq!(page.items[0].id, items[1].id);
        assert!(!page.has_more);

        let timeline = db.timeline(&starred_only).expect("timeline");
        assert_eq!(timeline.len(), 1);
        assert_eq!(timeline[0].media_id(), items[1].id);
    }

    pub(super) fn explain(sql: &str, params: impl Params) -> String {
        let db = Db::open_in_memory().expect("in-memory db");
        let reader = lock(&db.reader).expect("reader");
        let mut stmt = reader
            .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
            .expect("explain");
        let steps = stmt.query_map(params, |row| row.get(3)).expect("plan");
        let steps: Vec<String> = steps.collect::<Result<_, _>>().expect("plan rows");
        steps.join("; ")
    }

    #[test]
    fn counters_and_fingerprints_never_read_the_whole_table() {
        assert_eq!(
            explain(summary::SUMMARY, []),
            "SCAN media USING COVERING INDEX media_by_folder"
        );
        let plan = explain(FINGERPRINTS_UNDER, params!["a", "a/", "a0"]);
        assert_eq!(
            plan.matches("SEARCH media USING INDEX").count(),
            2,
            "{plan}"
        );
        assert!(!plan.contains("SCAN"), "{plan}");
        let scan_plan = explain(SCAN_FINGERPRINTS_UNDER, params!["a", "a/", "a0"]);
        assert_eq!(
            scan_plan.matches("SEARCH media USING INDEX").count(),
            2,
            "{scan_plan}"
        );
        assert!(!scan_plan.contains("SCAN"), "{scan_plan}");
    }

    #[test]
    fn search_is_case_insensitive_for_unicode_letters() {
        let db = Db::open_in_memory().expect("in-memory db");
        let items = [
            sample_item("Šuma/Čaša.png", 1_749_771_000),
            sample_item("Žaba.jpg", 1_749_771_100),
            sample_item("plain.jpg", 1_749_771_200),
        ];
        db.upsert_batch(&items).expect("upsert");

        for (query, expected_rel) in [
            ("čaša", "Šuma/Čaša.png"),
            ("ČAŠA", "Šuma/Čaša.png"),
            ("šuma", "Šuma/Čaša.png"),
            ("žaba", "Žaba.jpg"),
            ("PLAIN", "plain.jpg"),
        ] {
            let page = db
                .query_media(&MediaQuery {
                    q: Some(query.to_owned()),
                    ..Default::default()
                })
                .expect("query");
            assert_eq!(page.items.len(), 1, "query={query}");
            assert_eq!(page.items[0].rel_path, expected_rel, "query={query}");
        }
    }

    #[test]
    fn favorites_survive_cache_deletion_and_migrate_from_legacy_table() {
        let dir = std::env::temp_dir().join(format!("diascope-fav-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cache = dir.join("cache");
        let favs = dir.join("data/favorites.sqlite");

        // Legacy DB has a star inside library.sqlite.
        let legacy_path = cache.join("library.sqlite");
        let legacy = Db::open(&legacy_path).expect("open legacy");
        let items = two_items(&legacy);
        legacy.toggle_star(&items[0].id).expect("star legacy");
        drop(legacy);

        // Opening with external favorites migrates the star and keeps libraries apart.
        let db_a = Db::open_with_favorites(&legacy_path, &favs, "lib_a").expect("open a");
        let first = timeline_id(&items[0].id);
        let second = timeline_id(&items[1].id);
        assert_eq!(
            db_a.starred_ids().expect("migrated"),
            HashSet::from([first])
        );
        db_a.toggle_star(&items[1].id).expect("star second");
        assert_eq!(
            db_a.starred_ids().expect("both"),
            HashSet::from([first, second])
        );
        drop(db_a);

        // Deleting the entire cache dir leaves favorites intact on reopen.
        std::fs::remove_dir_all(&cache).expect("delete cache");
        let reopened = Db::open_with_favorites(&legacy_path, &favs, "lib_a").expect("reopen a");
        reopened.upsert_batch(&items).expect("reindex");
        assert_eq!(
            reopened.starred_ids().expect("persisted"),
            HashSet::from([first, second])
        );
        let starred_page = reopened
            .query_media(&MediaQuery {
                starred_only: true,
                ..Default::default()
            })
            .expect("query starred");
        assert_eq!(starred_page.items.len(), 2);

        // A second library sharing favorites.sqlite does not see lib_a's stars.
        let cache_b = dir.join("cache-b");
        let db_b = Db::open_with_favorites(&cache_b.join("library.sqlite"), &favs, "lib_b")
            .expect("open b");
        assert!(db_b.starred_ids().expect("b empty").is_empty());

        drop(reopened);
        drop(db_b);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn moving_stars_transfers_favorites_and_clears_old_id() {
        let db = Db::open_in_memory().expect("in-memory db");
        let old_id = media_id("trip/a.jpg");
        let new_id = media_id("Trip 2026/a.jpg");
        db.toggle_star(&old_id).expect("star");
        db.move_stars(&[(old_id.clone(), new_id.clone())])
            .expect("move");
        assert_eq!(
            db.starred_ids().expect("starred"),
            HashSet::from([timeline_id(&new_id)])
        );
    }
}
