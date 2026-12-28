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

use super::walk::rel_path_of;
use super::{Scanner, Shared, kind_for_path, lock_unpoisoned};

const QUIET: Duration = Duration::from_millis(300);
const MAX_WAIT: Duration = Duration::from_millis(1500);
const SETTLE: Duration = Duration::from_millis(50);
const MAX_PATHS: usize = 5_000;
/// How long to wait before trying a scan that failed again.
const RETRY: Duration = Duration::from_secs(5);
/// How many times a failing scan is retried before waiting for the next event.
const MAX_RETRIES: u32 = 3;

#[derive(Default)]
struct Pending {
    paths: HashSet<PathBuf>,
    everything: bool,
}

impl Pending {
    fn record(&mut self, root: &Path, event: notify::Result<notify::Event>) -> bool {
        let event = match event {
            Ok(event) if !event.need_rescan() => event,
            _ => {
                self.everything = true;
                return true;
            }
        };

        let mut relevant = false;
        for path in event.paths {
            if !may_hold_media(&event.kind, &path) || rel_path_of(root, &path).is_none() {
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

fn watch_readable(watcher: &mut RecommendedWatcher, start: &Path) -> notify::Result<()> {
    match watcher.watch(start, RecursiveMode::Recursive) {
        Err(notify::Error {
            kind: ErrorKind::Io(err),
            ..
        }) if err.kind() == io::ErrorKind::PermissionDenied => {}
        watched => return watched,
    }
    let entries = WalkDir::new(start).min_depth(1).into_iter().flatten();
    for folder in entries.filter(|entry| entry.file_type().is_dir()) {
        let watched = watcher.watch(folder.path(), RecursiveMode::Recursive);
        if matches!(&watched, Err(err) if matches!(err.kind, ErrorKind::MaxFilesWatch)) {
            return watched;
        }
    }
    Ok(())
}

impl Shared {
    pub(super) fn watch_again(&self, paths: &[PathBuf]) {
        if !cfg!(target_os = "linux") {
            return;
        }
        if let Some(watcher) = lock_unpoisoned(&self.watcher).as_mut() {
            let is_folder = |path: &&PathBuf| path.symlink_metadata().is_ok_and(|it| it.is_dir());
            for folder in paths.iter().filter(is_folder) {
                let _ = watch_readable(watcher, folder);
            }
        }
    }
}

impl Scanner {
    pub fn spawn_watcher(&self) -> Result<(), String> {
        let runtime = tokio::runtime::Handle::try_current()
            .map_err(|_| "the filesystem watcher needs a Tokio runtime".to_string())?;
        let root = self.shared.canonical_root()?;
        let pending = Arc::new(Mutex::new(Pending::default()));
        let (wake, woken) = mpsc::channel(1);

        let on_event = {
            let (root, pending) = (root.clone(), Arc::clone(&pending));
            move |event| {
                if lock_unpoisoned(&pending).record(&root, event) {
                    let _ = wake.try_send(());
                }
            }
        };
        let config = notify::Config::default().with_follow_symlinks(false);
        let mut watcher = RecommendedWatcher::new(on_event, config)
            .map_err(|err| format!("cannot create filesystem watcher: {err}"))?;
        std::fs::read_dir(&root)
            .map_err(notify::Error::io)
            .and_then(|_| watch_readable(&mut watcher, &root))
            .map_err(|err| format!("cannot watch {}: {err}", root.display()))?;

        *lock_unpoisoned(&self.shared.watcher) = Some(watcher);
        runtime.spawn(apply_changes(Arc::downgrade(&self.shared), pending, woken));
        Ok(())
    }
}

async fn apply_changes(
    shared: Weak<Shared>,
    pending: Arc<Mutex<Pending>>,
    mut woken: mpsc::Receiver<()>,
) {
    // Consecutive failed scans, and when the next attempt is due. A failure is
    // usually transient (the index is busy, a drive is spinning up), so it is
    // retried a few times; after that only a new event wakes the watcher again.
    let mut failures: u32 = 0;
    let mut retry_at: Option<Instant> = None;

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
                if woken.recv().await.is_none() {
                    return;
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
        let scan = tokio::task::spawn_blocking(move || shared.scan_changes(paths)).await;
        match scan.unwrap_or_else(|err| Err(err.to_string())) {
            Ok(()) => failures = 0,
            Err(err) => {
                eprintln!("diascope: watcher scan failed: {err}");
                lock_unpoisoned(&pending).everything = true;
                failures = failures.saturating_add(1);
                if failures <= MAX_RETRIES {
                    eprintln!("diascope: watching again in {} seconds", RETRY.as_secs());
                    retry_at = Some(Instant::now() + RETRY);
                } else {
                    eprintln!("diascope: giving up on the scan until the folder changes");
                    failures = 0;
                }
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
        let relevant = pending.record(Path::new("/library"), Ok(event));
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

    #[test]
    fn unclear_changes_ask_for_a_full_scan() {
        let gone = EventKind::Remove(RemoveKind::Folder);
        let (woken, pending) = recorded(gone, "/library");
        assert!(woken && pending.everything && pending.paths.is_empty());

        let root = Path::new("/library");
        let lost = Event::new(EventKind::Other).set_flag(Flag::Rescan);
        for event in [Ok(lost), Err(notify::Error::generic("watch limit"))] {
            let mut pending = Pending::default();
            assert!(pending.record(root, event) && pending.everything);
        }

        let mut pending = Pending::default();
        for number in 0..=MAX_PATHS {
            assert!(!pending.everything);
            let path = root.join(format!("{number}.jpg"));
            let event = Event::new(EventKind::Create(CreateKind::File)).add_path(path);
            assert!(pending.record(root, Ok(event)));
        }
        assert!(pending.everything && pending.paths.is_empty());
    }
}
