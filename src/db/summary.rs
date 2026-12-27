use std::collections::BTreeMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::{Db, data_version, lock, sql_err};

pub(super) const SUMMARY: &str = "SELECT folder, COUNT(*), SUM(kind = 'video'), SUM(size_bytes) \
     FROM media GROUP BY folder";

/// A folder in the library with a recursive media count.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FolderEntry {
    /// Folder path relative to the library root (`""` for the root itself).
    pub path: String,
    /// Display name: the last path segment, or `"/"` for the root.
    pub name: String,
    /// Number of media files in this folder and all of its descendants.
    pub count: usize,
}

/// Aggregate library counters.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct LibraryStats {
    /// Number of indexed photos.
    pub total_photos: usize,
    /// Number of indexed videos.
    pub total_videos: usize,
    /// Sum of all indexed file sizes.
    pub total_bytes: u64,
}

pub(super) struct FolderSummary {
    folder: String,
    files: usize,
    videos: usize,
    bytes: u64,
}

pub(super) type CachedSummary = ((i64, u64), Arc<Vec<FolderSummary>>);

impl Db {
    /// Every folder that contains media (directly or in a subfolder), with
    /// recursive media counts. Sorted by path.
    pub fn list_folders(&self) -> Result<Vec<FolderEntry>, String> {
        let summary = self.summary()?;
        let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
        for entry in summary.iter() {
            let mut path = entry.folder.as_str();
            loop {
                *counts.entry(path).or_default() += entry.files;
                if path.is_empty() {
                    break;
                }
                path = path.rsplit_once('/').map_or("", |(parent, _)| parent);
            }
        }

        Ok(counts
            .into_iter()
            .map(|(path, count)| {
                let name = match path.rsplit('/').next() {
                    None | Some("") => "/",
                    Some(name) => name,
                };
                FolderEntry {
                    path: path.to_owned(),
                    name: name.to_owned(),
                    count,
                }
            })
            .collect())
    }

    /// Aggregate counters for the whole library.
    pub fn stats(&self) -> Result<LibraryStats, String> {
        let mut stats = LibraryStats::default();
        for entry in self.summary()?.iter() {
            stats.total_photos += entry.files - entry.videos;
            stats.total_videos += entry.videos;
            stats.total_bytes = stats.total_bytes.saturating_add(entry.bytes);
        }
        Ok(stats)
    }

    pub(super) fn folder_size(&self, folder: &str) -> Result<usize, String> {
        Ok(self
            .summary()?
            .iter()
            .filter(|entry| {
                entry
                    .folder
                    .strip_prefix(folder)
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
            })
            .map(|entry| entry.files)
            .sum())
    }

    fn summary(&self) -> Result<Arc<Vec<FolderSummary>>, String> {
        let mut cached = self
            .summary
            .lock()
            .map_err(|_| "folder summary lock poisoned".to_string())?;
        let version = {
            let reader = lock(&self.reader)?;
            (data_version(&reader)?, reader.total_changes())
        };
        if let Some((known, summary)) = cached.as_ref()
            && *known == version
        {
            return Ok(Arc::clone(summary));
        }

        let summary = Arc::new(self.read_summary()?);
        *cached = Some((version, Arc::clone(&summary)));
        Ok(summary)
    }

    fn read_summary(&self) -> Result<Vec<FolderSummary>, String> {
        let reader = lock(&self.reader)?;
        let mut stmt = reader.prepare_cached(SUMMARY).map_err(sql_err)?;
        let rows = stmt
            .query_map([], |row| {
                Ok(FolderSummary {
                    folder: row.get(0)?,
                    files: row.get::<_, i64>(1)? as usize,
                    videos: row.get::<_, i64>(2)? as usize,
                    bytes: row.get::<_, i64>(3)? as u64,
                })
            })
            .map_err(sql_err)?;
        rows.collect::<Result<_, _>>().map_err(sql_err)
    }
}
