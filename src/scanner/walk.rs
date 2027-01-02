use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs::{self, Metadata};
use std::io::{self, ErrorKind};
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

use walkdir::WalkDir;

use super::kind_for_path;
use crate::db::MediaKind;

pub(super) struct FoundFile {
    pub rel_path: String,
    pub kind: MediaKind,
    pub size_bytes: u64,
    pub mtime_ns: i64,
}

pub(super) fn is_excluded(root: &Path, path: &Path, excluded: &[PathBuf]) -> bool {
    path != root
        && excluded
            .iter()
            .any(|dir| dir != root && dir.starts_with(root) && path.starts_with(dir))
}

pub(super) fn walk(
    root: &Path,
    start: &Path,
    excluded: &[PathBuf],
    unreadable: &mut HashSet<PathBuf>,
    mut visit: impl FnMut(FoundFile),
) -> bool {
    let mut has_links = false;
    let mut failed = |path: &Path, err: io::Error| {
        if !matches!(err.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) {
            unreadable.insert(path.strip_prefix(root).unwrap_or(path).to_path_buf());
        }
    };
    let entries = WalkDir::new(start)
        .follow_links(false)
        .follow_root_links(false)
        .into_iter()
        .filter_entry(|entry| {
            let path = entry.path();
            if is_excluded(root, path, excluded) {
                return false;
            }
            path == root || !is_hidden(entry.file_name())
        });

    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(err) => {
                let path = err.path().unwrap_or(start).to_path_buf();
                failed(&path, err.into());
                continue;
            }
        };
        let path = entry.path();
        let Some(kind) = kind_for_path(path) else {
            continue;
        };
        // Don't traverse directory symlinks, and ignore file symlinks pointing outside the library root.
        let metadata = if entry.path_is_symlink() {
            let target = fs::canonicalize(path);
            if target.as_ref().is_ok_and(|target| {
                !target.starts_with(root) || is_excluded(root, target, excluded)
            }) {
                continue;
            }
            has_links = true;
            match fs::metadata(path) {
                Err(err) if err.kind() != ErrorKind::PermissionDenied => continue,
                metadata => metadata,
            }
        } else {
            entry.metadata().map_err(io::Error::from)
        };
        let metadata = match metadata {
            Ok(metadata) => metadata,
            Err(err) => {
                failed(path, err);
                continue;
            }
        };
        if metadata.is_file()
            && let Some(rel_path) = rel_path_of(root, path)
        {
            visit(FoundFile {
                rel_path,
                kind,
                size_bytes: metadata.len(),
                mtime_ns: mtime_ns(&metadata),
            });
        }
    }
    has_links
}

pub(super) fn is_hidden(name: &OsStr) -> bool {
    name.to_str().is_none_or(|name| name.starts_with('.'))
}

pub(super) fn rel_path_of(root: &Path, path: &Path) -> Option<String> {
    let relative = path.strip_prefix(root).ok()?;
    let mut segments = Vec::new();
    for component in relative.components() {
        match component {
            Component::Normal(name) if !is_hidden(name) => segments.push(name.to_str()?),
            _ => return None,
        }
    }
    Some(segments.join("/"))
}

fn mtime_ns(metadata: &Metadata) -> i64 {
    let Ok(modified) = metadata.modified() else {
        return 0;
    };
    match modified.duration_since(UNIX_EPOCH) {
        Ok(duration) => i64::try_from(duration.as_nanos()).unwrap_or(i64::MAX),
        Err(err) => i64::try_from(err.duration().as_nanos()).map_or(i64::MIN, |value| -value),
    }
}

pub(super) type Listings = HashMap<PathBuf, Option<HashSet<OsString>>>;

pub(super) fn is_listed(path: &Path, listings: &mut Listings) -> bool {
    let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
        return true;
    };
    let names = listings.entry(folder.to_path_buf()).or_insert_with(|| {
        let entries = fs::read_dir(folder).ok()?;
        entries.map(|entry| Some(entry.ok()?.file_name())).collect()
    });
    names.as_ref().is_none_or(|names| names.contains(name))
}

pub(super) type FolderId = (u64, u64);

#[cfg(unix)]
pub(super) fn folder_id(path: &Path) -> io::Result<FolderId> {
    use std::os::unix::fs::MetadataExt;
    fs::metadata(path).map(|metadata| (metadata.dev(), metadata.ino()))
}

#[cfg(not(unix))]
pub(super) fn folder_id(path: &Path) -> io::Result<FolderId> {
    fs::metadata(path).map(|_| (0, 0))
}

#[cfg(unix)]
pub(super) fn is_hard_linked(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    fs::symlink_metadata(path).is_ok_and(|file| file.is_file() && file.nlink() > 1)
}

#[cfg(not(unix))]
pub(super) fn is_hard_linked(_path: &Path) -> bool {
    false
}

pub(super) fn outermost(mut paths: Vec<PathBuf>) -> Vec<PathBuf> {
    paths.sort();
    paths.dedup_by(|path, kept| path.starts_with(kept));
    paths
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_paths_stay_inside_and_visible() {
        let root = Path::new("/library");
        let rel = |path: &str| rel_path_of(root, Path::new(path));
        assert_eq!(rel("/library/trips/a.jpg").as_deref(), Some("trips/a.jpg"));
        assert_eq!(rel("/library").as_deref(), Some(""));
        assert_eq!(rel("/other/a.jpg"), None);
        assert_eq!(rel("/library/trips/.a.jpg.part"), None);
        assert_eq!(rel("/library/.trash/a.jpg"), None);
    }

    #[test]
    fn paths_in_another_spelling_are_not_listed() {
        let listing = |names: &[&str]| Some(names.iter().map(OsString::from).collect());
        let mut listings = Listings::from([
            (PathBuf::from("/library"), listing(&["trip", "b.jpg"])),
            (PathBuf::from("/library/trip"), listing(&["img_0.jpg"])),
            (PathBuf::from("/library/locked"), None),
        ]);
        for (path, listed) in [
            ("/library/trip", true),
            ("/library/Trip", false),
            ("/library/trip/img_0.jpg", true),
            ("/library/trip/IMG_0.JPG", false),
            ("/library/deleted.jpg", false),
            ("/library/locked/a.jpg", true),
        ] {
            assert_eq!(is_listed(Path::new(path), &mut listings), listed, "{path}");
        }
    }

    #[test]
    fn nested_changes_are_walked_once() {
        let paths = [
            "a/b.jpg",
            "a",
            "a b",
            "a/c/d.jpg",
            "z.jpg",
            "a",
            "a-b/x.jpg",
        ];
        let kept = outermost(paths.iter().map(PathBuf::from).collect());
        let expected = ["a", "a b", "a-b/x.jpg", "z.jpg"];
        assert_eq!(kept, expected.map(PathBuf::from));
    }
}
