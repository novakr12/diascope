use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use notify::event::{CreateKind, ModifyKind, RemoveKind};
use notify::{ErrorKind, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use tokio::sync::mpsc;
use tokio::time::{Instant, sleep, sleep_until, timeout_at};
use walkdir::WalkDir;

use super::walk::{FolderId, folder_id, is_excluded, rel_path_of};
use super::{Scanner, Shared, kind_for_path, lock_unpoisoned};

const QUIET: Duration = Duration::from_millis(300);
const MAX_WAIT: Duration = Duration::from_millis(1500);
const SETTLE: Duration = Duration::from_millis(50);
const MAX_PATHS: usize = 5_000;
/// Initial delay before retrying a failed watcher scan.
const RETRY: Duration = Duration::from_secs(5);
/// Maximum delay between retries while the library root is unavailable.
const MAX_RETRY: Duration = Duration::from_secs(30);
/// How often an idle watcher looks whether the library root was replaced.
/// shortcut: a drive back within this time under the same device number, and on Windows any
/// drive back within it, goes unnoticed; needs mount notifications if that ever matters.
const ROOT_CHECK: Duration = Duration::from_secs(5);

fn retry_delay(failures: u32) -> Duration {
    let factor = 1u64 << failures.saturating_sub(1).min(3);
    Duration::from_secs(
        RETRY
            .as_secs()
            .saturating_mul(factor)
            .min(MAX_RETRY.as_secs()),
    )
}

#[derive(Default)]
struct Pending {
    paths: HashSet<PathBuf>,
    everything: bool,
}

impl Pending {
    fn record(
        &mut self,
        root: &Path,
        excluded: &[PathBuf],
        event: notify::Result<notify::Event>,
    ) -> bool {
        let event = match event {
            Ok(event) if !event.need_rescan() => event,
            _ => {
                self.everything = true;
                return true;
            }
        };

        let mut relevant = false;
        for path in event.paths {
            if is_excluded(root, &path, excluded)
                || !may_hold_media(&event.kind, &path)
                || rel_path_of(root, &path).is_none()
            {
                continue;
            }
            relevant = true;
            if path == root {
                self.everything = true;
            } else {
                self.paths.insert(path);
            }
        }
        if self.paths.len() > MAX_PATHS {
            self.everything = true;
        }
        if self.everything {
            self.paths.clear();
        }
        relevant
    }
}

fn may_hold_media(kind: &EventKind, path: &Path) -> bool {
    match kind {
        EventKind::Access(_) => false,
        _ if kind_for_path(path).is_some() => true,
        EventKind::Create(CreateKind::File) | EventKind::Remove(RemoveKind::File) => false,
        EventKind::Modify(ModifyKind::Metadata(_)) => path.is_dir(),
        EventKind::Modify(kind) => matches!(kind, ModifyKind::Name(_)),
        _ => true,
    }
}

fn watch_readable(
    watcher: &mut RecommendedWatcher,
    start: &Path,
    excluded: &[PathBuf],
) -> notify::Result<()> {
    match watcher.watch(start, RecursiveMode::Recursive) {
        Err(notify::Error {
            kind: ErrorKind::Io(err),
            ..
        }) if err.kind() == io::ErrorKind::PermissionDenied => {}
        watched => return watched,
    }
    let entries = WalkDir::new(start)
        .min_depth(1)
        .into_iter()
        .filter_entry(|entry| !is_excluded(start, entry.path(), excluded))
        .flatten();
    for folder in entries.filter(|entry| entry.file_type().is_dir()) {
        let watched = watcher.watch(folder.path(), RecursiveMode::Recursive);
        if matches!(&watched, Err(err) if matches!(err.kind, ErrorKind::MaxFilesWatch)) {
            return watched;
        }
    }
    Ok(())
}

impl Shared {
    pub(super) fn ensure_watched(&self, root: &Path, force: bool) {
        let mut watcher_slot = lock_unpoisoned(&self.watcher);
        let Some(watcher) = watcher_slot.as_mut() else {
            return;
        };
        let current_id = folder_id(root).ok();
        if !force {
            let watched = lock_unpoisoned(&self.watched_root);
            if watched
                .as_ref()
                .is_some_and(|(path, id)| path == root && Some(*id) == current_id)
            {
                return;
            }
        }
        let old_root = lock_unpoisoned(&self.event_root).replace(root.to_path_buf());
        // Only inotify replaces a watch that is added twice, Windows would leak the old one.
        if !cfg!(target_os = "linux")
            && let Some(old_root) = old_root
        {
            let _ = watcher.unwatch(&old_root);
        }
        if watch_readable(watcher, root, &self.excluded_dirs).is_ok() {
            *lock_unpoisoned(&self.watched_root) = current_id.map(|id| (root.to_path_buf(), id));
        }
    }

    fn current_root(&self) -> Option<FolderId> {
        folder_id(&self.root_dir).ok()
    }

    pub(super) fn clear_watched_root(&self) {
        *lock_unpoisoned(&self.watched_root) = None;
    }

    pub(super) fn watch_again(&self, paths: &[PathBuf]) {
        if !cfg!(target_os = "linux") {
            return;
        }
        if let Some(watcher) = lock_unpoisoned(&self.watcher).as_mut() {
            let is_folder = |path: &&PathBuf| path.symlink_metadata().is_ok_and(|it| it.is_dir());
            for folder in paths.iter().filter(is_folder) {
                let _ = watch_readable(watcher, folder, &self.excluded_dirs);
            }
        }
    }
}

impl Scanner {
    pub fn spawn_watcher(&self) -> Result<(), String> {
        let runtime = tokio::runtime::Handle::try_current()
            .map_err(|_| "the filesystem watcher needs a Tokio runtime".to_string())?;
        let pending = Arc::new(Mutex::new(Pending::default()));
        let (wake, woken) = mpsc::channel(1);

        let on_event = {
            let event_root = Arc::clone(&self.shared.event_root);
            let excluded = self.shared.excluded_dirs.clone();
            let pending = Arc::clone(&pending);
            move |event| {
                let root = lock_unpoisoned(&event_root).clone();
                let relevant = match root.as_deref() {
                    Some(root) => lock_unpoisoned(&pending).record(root, &excluded, event),
                    None => {
                        lock_unpoisoned(&pending).everything = true;
                        true
                    }
                };
                if relevant {
                    let _ = wake.try_send(());
                }
            }
        };
        let config = notify::Config::default().with_follow_symlinks(false);
        let mut watcher = RecommendedWatcher::new(on_event, config)
            .map_err(|err| format!("cannot create filesystem watcher: {err}"))?;

        let root_seen = self.shared.current_root();
        let mut initial_retry = false;
        match self.shared.canonical_root() {
            Ok(root) => {
                *lock_unpoisoned(&self.shared.event_root) = Some(root.clone());
                let watched = std::fs::read_dir(&root)
                    .map_err(notify::Error::io)
                    .and_then(|_| watch_readable(&mut watcher, &root, &self.shared.excluded_dirs));
                match watched {
                    Ok(()) => {
                        let id = folder_id(&root).ok();
                        *lock_unpoisoned(&self.shared.watched_root) =
                            id.map(|id| (root.clone(), id));
                    }
                    Err(notify::Error {
                        kind: ErrorKind::Io(err),
                        ..
                    }) if err.kind() == io::ErrorKind::NotFound => {
                        *lock_unpoisoned(&self.shared.event_root) = None;
                        lock_unpoisoned(&pending).everything = true;
                        initial_retry = true;
                    }
                    Err(err) => return Err(format!("cannot watch {}: {err}", root.display())),
                }
            }
            Err(_) => {
                // Root drive is not mounted yet; keep retrying slowly until it appears.
                lock_unpoisoned(&pending).everything = true;
                initial_retry = true;
            }
        }

        *lock_unpoisoned(&self.shared.watcher) = Some(watcher);
        runtime.spawn(apply_changes(
            Arc::downgrade(&self.shared),
            pending,
            woken,
            root_seen,
            initial_retry,
        ));
        Ok(())
    }
}

/// Wait until the library root is another folder than `seen`, or gone. Unmounting a
/// drive ends its watches without any event.
async fn root_replaced(shared: &Weak<Shared>, seen: Option<FolderId>) {
    loop {
        sleep(ROOT_CHECK).await;
        let shared = shared.clone();
        let root = tokio::task::spawn_blocking(move || Some(shared.upgrade()?.current_root()));
        if matches!(root.await, Ok(Some(root)) if root != seen) {
            return;
        }
    }
}

async fn apply_changes(
    shared: Weak<Shared>,
    pending: Arc<Mutex<Pending>>,
    mut woken: mpsc::Receiver<()>,
    mut root_seen: Option<FolderId>,
    initial_retry: bool,
) {
    // Consecutive failed scans, and when the next attempt is due. When a drive
    // disconnects or starts unmounted, keep retrying slowly so watching resumes
    // automatically once the folder returns.
    let mut failures: u32 = 0;
    let mut retry_at: Option<Instant> = initial_retry.then(|| Instant::now() + RETRY);

    loop {
        // Either a change arrives, or a scan that failed is due again.
        match retry_at.take() {
            Some(due) => {
                tokio::select! {
                    event = woken.recv() => {
                        if event.is_none() {
                            return;
                        }
                        failures = 0;
                    }
                    () = sleep_until(due) => {}
                }
            }
            None => {
                tokio::select! {
                    event = woken.recv() => {
                        if event.is_none() {
                            return;
                        }
                    }
                    () = root_replaced(&shared, root_seen) => {
                        lock_unpoisoned(&pending).everything = true;
                    }
                }
                failures = 0;
            }
        }

        let deadline = Instant::now() + MAX_WAIT;
        while Instant::now() < deadline
            && let quiet = deadline.min(Instant::now() + QUIET)
            && let Ok(Some(())) = timeout_at(quiet, woken.recv()).await
        {}
        let changes = std::mem::take(&mut *lock_unpoisoned(&pending));
        sleep(SETTLE).await;

        let Some(shared) = shared.upgrade() else {
            return;
        };
        let paths = (!changes.everything).then(|| changes.paths.into_iter().collect());
        let scan_shared = Arc::clone(&shared);
        let scan = tokio::task::spawn_blocking(move || {
            let root = scan_shared.current_root();
            scan_shared.scan_changes(paths).map(|()| root)
        })
        .await;
        match scan.unwrap_or_else(|err| Err(err.to_string())) {
            Ok(root) => {
                failures = 0;
                root_seen = root;
            }
            Err(err) => {
                shared.clear_watched_root();
                lock_unpoisoned(&pending).everything = true;
                failures = failures.saturating_add(1);
                let delay = retry_delay(failures);
                if failures <= 3 || failures.is_multiple_of(20) {
                    eprintln!(
                        "diascope: watcher scan failed ({err}); retrying in {}s",
                        delay.as_secs()
                    );
                }
                retry_at = Some(Instant::now() + delay);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use notify::Event;
    use notify::event::{AccessKind, DataChange, Flag, MetadataKind, RenameMode};

    use super::*;

    fn recorded(kind: EventKind, path: &str) -> (bool, Pending) {
        let mut pending = Pending::default();
        let event = Event::new(kind).add_path(PathBuf::from(path));
        let relevant = pending.record(Path::new("/library"), &[], Ok(event));
        (relevant, pending)
    }

    #[test]
    fn only_changes_that_can_matter_wake_the_scanner() {
        let created = EventKind::Create(CreateKind::File);
        let written = EventKind::Modify(ModifyKind::Data(DataChange::Any));
        let touched = EventKind::Modify(ModifyKind::Metadata(MetadataKind::Any));
        let renamed = EventKind::Modify(ModifyKind::Name(RenameMode::From));
        let new_folder = EventKind::Create(CreateKind::Folder);
        let no_folder = EventKind::Remove(RemoveKind::Folder);

        for (kind, path, relevant) in [
            (created, "/library/a.jpg", true),
            (written, "/library/a/b.MP4", true),
            (touched, "/library/a.jpg", true),
            (renamed, "/library/a.jpg", true),
            (new_folder, "/library/a", true),
            (no_folder, "/library/a", true),
            (renamed, "/library/a", true),
            (EventKind::Remove(RemoveKind::Any), "/library/a", true),
            (EventKind::Access(AccessKind::Any), "/library/a.jpg", false),
            (written, "/library/.a.jpg.part", false),
            (renamed, "/library/.a.jpg.part", false),
            (new_folder, "/library/.thumbnails", false),
            (created, "/library/.trash/a.jpg", false),
            (created, "/library/notes.txt", false),
            (written, "/library/notes.txt", false),
            (touched, "/library/a", false),
            (created, "/elsewhere/a.jpg", false),
        ] {
            let (woken, pending) = recorded(kind, path);
            assert_eq!(woken, relevant, "{kind:?} {path}");
            assert_eq!(pending.paths.len(), usize::from(relevant), "{path}");
            assert!(!pending.everything);
        }
    }

    #[tokio::test]
    #[cfg(target_os = "linux")]
    async fn folders_that_lost_their_watch_are_watched_again() {
        let name = format!("diascope-lost-watch-{}", std::process::id());
        let root = std::env::temp_dir().join(name);
        std::fs::create_dir_all(root.join("new/album")).expect("create folders");
        let root = std::fs::canonicalize(root).expect("canonical root");
        let album = root.join("new/album");
        let index = crate::db::Db::open_in_memory().expect("in-memory index");
        let scanner = Scanner::new(index, &root);
        scanner.spawn_watcher().expect("watch");
        if let Some(watcher) = lock_unpoisoned(&scanner.shared.watcher).as_mut() {
            watcher.unwatch(&album).expect("lose the watch");
        }

        let changes = Some(vec![root.join("new")]);
        scanner.shared.scan_changes(changes).expect("scan");
        let mut events = scanner.subscribe();
        std::fs::write(album.join("photo.jpg"), "photo").expect("write photo");
        let event = tokio::time::timeout(Duration::from_secs(60), events.recv()).await;
        let _ = std::fs::remove_dir_all(&root);
        assert!(event.is_ok(), "the new photo is not noticed");
    }

    #[tokio::test]
    #[cfg(target_os = "linux")]
    async fn a_root_replaced_without_any_event_is_noticed() {
        let base = std::env::temp_dir().join(format!("diascope-silent-{}", std::process::id()));
        let root = base.join("library");
        std::fs::create_dir_all(&root).expect("create root");
        let root = std::fs::canonicalize(root).expect("canonical root");
        let index = crate::db::Db::open_in_memory().expect("in-memory index");
        let scanner = Scanner::new(index, &root);
        scanner.spawn_watcher().expect("watch");
        // An unmount drops the watch and sends no event.
        if let Some(watcher) = lock_unpoisoned(&scanner.shared.watcher).as_mut() {
            watcher.unwatch(&root).expect("lose the watch");
        }

        let mut events = scanner.subscribe();
        std::fs::rename(&root, base.join("unplugged")).expect("unplug");
        std::fs::create_dir(&root).expect("plug in another drive");
        for name in ["first.jpg", "second.jpg"] {
            std::fs::write(root.join(name), "photo").expect("write photo");
            let found = async {
                while !matches!(
                    events.recv().await.expect("events"),
                    super::super::ScanEvent::Finished { added: 1, .. }
                ) {}
            };
            let found = tokio::time::timeout(Duration::from_secs(60), found).await;
            assert!(found.is_ok(), "{name} is not noticed");
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn unclear_changes_ask_for_a_full_scan() {
        let gone = EventKind::Remove(RemoveKind::Folder);
        let (woken, pending) = recorded(gone, "/library");
        assert!(woken && pending.everything && pending.paths.is_empty());

        let root = Path::new("/library");
        let lost = Event::new(EventKind::Other).set_flag(Flag::Rescan);
        for event in [Ok(lost), Err(notify::Error::generic("watch limit"))] {
            let mut pending = Pending::default();
            assert!(pending.record(root, &[], event) && pending.everything);
        }

        let mut pending = Pending::default();
        for number in 0..=MAX_PATHS {
            assert!(!pending.everything);
            let path = root.join(format!("{number}.jpg"));
            let event = Event::new(EventKind::Create(CreateKind::File)).add_path(path);
            assert!(pending.record(root, &[], Ok(event)));
        }
        assert!(pending.everything && pending.paths.is_empty());
    }

    #[test]
    fn excluded_cache_paths_do_not_wake_the_watcher() {
        let root = Path::new("/library");
        let excluded = [PathBuf::from("/library/cache")];
        let mut pending = Pending::default();
        let thumb = Event::new(EventKind::Create(CreateKind::File))
            .add_path(PathBuf::from("/library/cache/thumbs/abc_1_sm.jpg"));
        assert!(!pending.record(root, &excluded, Ok(thumb)));
        let real = Event::new(EventKind::Create(CreateKind::File))
            .add_path(PathBuf::from("/library/photo.jpg"));
        assert!(pending.record(root, &excluded, Ok(real)));
    }

    #[tokio::test]
    #[cfg(target_os = "linux")]
    async fn rescan_reattaches_watcher_after_root_is_recreated() {
        let name = format!("diascope-recreate-watch-{}", std::process::id());
        let root = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("create root");
        let index = crate::db::Db::open_in_memory().expect("in-memory index");
        let scanner = Scanner::new(index, &root);
        scanner.spawn_watcher().expect("watch");

        // Remove and recreate the root directory (simulates drive disconnect/reconnect).
        std::fs::remove_dir_all(&root).expect("remove root");
        std::fs::create_dir_all(&root).expect("recreate root");

        // Rescan re-registers the watch on the recreated root.
        scanner.scan_once().await.expect("rescan");
        let mut events = scanner.subscribe();
        std::fs::write(root.join("fresh.jpg"), "photo").expect("write photo");
        let event = tokio::time::timeout(Duration::from_secs(10), events.recv()).await;
        let _ = std::fs::remove_dir_all(&root);
        assert!(event.is_ok(), "new photo after recreate was not noticed");
    }
}
