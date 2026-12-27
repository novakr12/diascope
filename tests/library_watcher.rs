mod library_support;
use library_support::*;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use diascope::scanner::ScanEvent;
use tokio::sync::broadcast::error::RecvError;

struct Busy {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Busy {
    fn start(mut step: impl FnMut(u32) + Send + 'static) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let thread = std::thread::spawn(move || {
            for round in 0.. {
                if stopped.load(Ordering::SeqCst) {
                    break;
                }
                step(round);
                std::thread::sleep(Duration::from_millis(10));
            }
        });
        Self {
            stop,
            thread: Some(thread),
        }
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[tokio::test]
async fn photos_appear_while_a_backup_is_still_running() {
    let sandbox = Sandbox::new();
    sandbox.write("Phone/old.png", png(1));
    let scanner = watched(&sandbox).await;
    let mut events = scanner.subscribe();

    let folder = sandbox.root.join("Phone");
    let backup = Busy::start(move |round| {
        let part = folder.join(format!(".IMG_{}.png.part", round / 20));
        std::fs::write(&part, png(round)).expect("write part");
        if round % 20 == 19 {
            let done = folder.join(format!("IMG_{}.png", round / 20));
            std::fs::rename(&part, done).expect("finish file");
        }
    });
    let count = || scanner.db().stats().expect("stats").total_photos;
    eventually("three photos of the running backup are shown", || {
        count() >= 4
    })
    .await;
    drop(backup);

    assert_eq!(full_scans(&mut events), 0, "photos are indexed one by one");
}

#[tokio::test]
async fn constant_changes_do_not_postpone_the_update() {
    let sandbox = Sandbox::new();
    let scanner = watched(&sandbox).await;
    let root = sandbox.root.clone();
    let copying = Busy::start(move |round| {
        std::fs::write(root.join(format!("{round}.png")), png(round)).expect("write photo");
    });
    eventually("photos of the running copy are shown", || {
        scanner.db().stats().expect("stats").total_photos > 0
    })
    .await;
    drop(copying);

    let expected = fresh_index(&sandbox.root).await;
    eventually("the whole copy is shown", || {
        index_of(scanner.db()) == expected
    })
    .await;
}

#[tokio::test]
async fn watching_ends_with_the_last_scanner() {
    let sandbox = Sandbox::new();
    let scanner = watched(&sandbox).await;
    let mut events = scanner.subscribe();
    drop(scanner);
    let closed = tokio::time::timeout(Duration::from_secs(60), events.recv()).await;
    assert!(matches!(closed, Ok(Err(RecvError::Closed))), "{closed:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn changes_made_during_scans_are_not_lost() {
    let sandbox = Sandbox::new();
    let scanner = watched(&sandbox).await;
    for seed in 0..60 {
        let running = scanner.clone();
        let scan = tokio::spawn(async move { running.scan_once().await });
        sandbox.write(&format!("{}/{seed}.png", seed % 7), png(seed));
        scan.await.expect("scan task").expect("scan");
    }
    let expected = fresh_index(&sandbox.root).await;
    assert_eq!(expected.len(), 60);
    eventually("every photo is shown", || {
        index_of(scanner.db()) == expected
    })
    .await;
}

#[tokio::test]
async fn a_library_emptied_photo_by_photo_becomes_empty() {
    let sandbox = Sandbox::new();
    let photos = [0, 1, 2, 3, 4].map(|n| sandbox.write(&format!("{n}.png"), png(n)));
    let scanner = watched(&sandbox).await;
    let count = || scanner.db().stats().expect("stats").total_photos;
    assert_eq!(count(), 5);
    for photo in photos {
        std::fs::remove_file(photo).expect("delete photo");
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    eventually("no photo is left", || count() == 0).await;
}

#[tokio::test]
async fn photos_indexed_by_another_process_are_announced() {
    let sandbox = Sandbox::new();
    let scanner = watched(&sandbox).await;
    let other = sandbox.scanner();
    let mut events = scanner.subscribe();
    sandbox.write("new.png", png(1));
    other.scan_once().await.expect("scan of the other process");

    let event = tokio::time::timeout(Duration::from_secs(60), events.recv()).await;
    let Ok(Ok(ScanEvent::Finished { added, stats, .. })) = event else {
        panic!("not announced: {event:?}");
    };
    assert!(added > 0);
    assert_eq!(stats.total_photos, 1);
}

#[tokio::test]
#[cfg(target_os = "linux")]
async fn a_folder_that_becomes_readable_is_picked_up() {
    let sandbox = Sandbox::new();
    sandbox.write("locked/deep/1.png", png(1));
    let Some(locked) = Locked::new(sandbox.root.join("locked")) else {
        return;
    };
    let scanner = watched(&sandbox).await;
    let count = || scanner.db().stats().expect("stats").total_photos;
    assert_eq!(count(), 0);

    sandbox.write("open/2.png", png(2));
    eventually("the other folders are live", || count() == 1).await;
    drop(locked);
    eventually("the photo of the folder is shown", || count() == 2).await;
    sandbox.write("locked/deep/3.png", png(3));
    eventually("the folder is live too", || count() == 3).await;
}

#[tokio::test]
#[cfg(unix)]
async fn a_hard_linked_photo_changes_in_every_folder() {
    let sandbox = Sandbox::new();
    let photo = sandbox.write("phone/1.png", png(1));
    std::fs::create_dir(sandbox.root.join("album")).expect("create album");
    std::fs::hard_link(&photo, sandbox.root.join("album/1.png")).expect("link photo");
    let scanner = watched(&sandbox).await;

    std::fs::write(&photo, png(2)).expect("edit photo");
    let expected = fresh_index(&sandbox.root).await;
    eventually("both folders show the edited photo", || {
        index_of(scanner.db()) == expected
    })
    .await;
}
