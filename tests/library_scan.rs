mod library_support;
use library_support::*;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use diascope::db::{Db, MediaQuery};
use diascope::scanner::{ScanEvent, Scanner};
use diascope::thumbs::{ThumbCache, ThumbSize};
use tokio::sync::broadcast::error::TryRecvError;

fn indexed(scanner: &Scanner) -> BTreeSet<String> {
    index_of(scanner.db()).into_keys().collect()
}

fn names<const N: usize>(paths: [&str; N]) -> BTreeSet<String> {
    paths.map(str::to_owned).into()
}

#[tokio::test]
async fn odd_names_are_indexed_and_get_thumbnails() {
    let sandbox = Sandbox::new();
    let mut expected = names([
        "UPPER.JPG",
        "100% real_photo.png",
        "it's (1) #2 & more.jpeg",
        "Čaša ☕/日本 語.webp",
        "folder.jpg/inside.png",
        "two..dots/a.b.c.png",
    ]);
    if cfg!(unix) {
        expected.extend(names([
            " leading and trailing /photo.png",
            "back\\slash.png",
            "new\nline.png",
            "\"quoted\" <b>?.png",
        ]));
    }
    for (seed, rel_path) in expected.iter().enumerate() {
        sandbox.write(rel_path, png(seed as u32));
    }
    for ignored in [
        ".hidden.jpg",
        ".IMG_1.jpg.part",
        ".thumbnails/a.jpg",
        "deep/.trash/a.jpg",
        "notes.txt",
        "jpg",
        "photo.jpg.part",
    ] {
        sandbox.write(ignored, png(1));
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::ffi::OsStrExt;
        let name = std::ffi::OsStr::from_bytes(b"not-\xff-unicode.jpg");
        std::fs::write(sandbox.root.join(name), png(1)).expect("write odd name");
    }

    let scanner = sandbox.scanner();
    let summary = scanner.scan_once().await.expect("scan");
    assert_eq!(indexed(&scanner), expected);
    assert_eq!((summary.added, summary.removed), (expected.len(), 0));

    let thumbs = ThumbCache::new(sandbox.cache.join("thumbs"));
    for item in query_all(scanner.db(), &MediaQuery::default()) {
        assert!(item.width >= 4 && item.height >= 3, "{item:?}");
        let thumb = thumbs.get_or_generate(&sandbox.root, &item, ThumbSize::Sm);
        let (_, mime) = thumb
            .await
            .unwrap_or_else(|err| panic!("{:?}: {err}", item.rel_path));
        assert_eq!(mime, "image/jpeg");
    }
}

#[tokio::test]
#[cfg(unix)]
async fn links_never_lead_out_of_the_library() {
    use std::os::unix::fs::symlink;

    let sandbox = Sandbox::new();
    let photo = sandbox.write("real/photo.png", png(1));
    let secret = sandbox.outside("secret.png");
    std::fs::write(&secret, png(2)).expect("write secret");
    let private = sandbox.outside("private");
    std::fs::create_dir(&private).expect("create private folder");
    std::fs::write(private.join("hidden.png"), png(3)).expect("write private photo");

    let link = |target: &Path, name: &str| {
        symlink(target, sandbox.root.join(name)).expect("create link");
    };
    link(&photo, "inside.png");
    link(Path::new("real/photo.png"), "relative.png");
    link(&secret, "outside.png");
    link(Path::new("../secret.png"), "relative-outside.png");
    link(&private, "private-folder");
    link(&sandbox.root, "loop");
    link(&sandbox.root.join("missing.png"), "dangling.png");

    let scanner = sandbox.scanner();
    scanner.scan_once().await.expect("scan");
    let expected = names(["inside.png", "real/photo.png", "relative.png"]);
    assert_eq!(indexed(&scanner), expected);

    let thumbs = ThumbCache::new(sandbox.cache.join("thumbs"));
    for escape in ["outside.png", "private-folder/hidden.png"] {
        let item = photo_item(escape);
        let outcome = thumbs.get_or_generate(&sandbox.root, &item, ThumbSize::Sm);
        assert!(outcome.await.is_err(), "{escape}");
    }
}

#[tokio::test]
async fn rescans_follow_every_kind_of_change() {
    let sandbox = Sandbox::new();
    for (seed, path) in ["a.png", "b.png", "trip/c.png", "trip/day 1/d.png"]
        .iter()
        .enumerate()
    {
        sandbox.write(path, png(seed as u32));
    }
    let scanner = sandbox.scanner();
    let rescan = async |what: &str, added: usize, removed: usize, expected| {
        let summary = scanner.scan_once().await.expect("scan");
        assert_eq!((summary.added, summary.removed), (added, removed), "{what}");
        assert_eq!(indexed(&scanner), expected, "{what}");
        assert_eq!(index_of(scanner.db()), fresh_index(&sandbox.root).await);
    };
    let path = |rel_path: &str| sandbox.root.join(rel_path);

    let all = names(["a.png", "b.png", "trip/c.png", "trip/day 1/d.png"]);
    rescan("first scan", 4, 0, all.clone()).await;
    rescan("nothing changed", 0, 0, all.clone()).await;

    sandbox.write("a.png", png(1234));
    rescan("replaced", 1, 0, all).await;

    std::fs::rename(path("b.png"), path("trip/b2.png")).expect("rename");
    let moved = names(["a.png", "trip/b2.png", "trip/c.png", "trip/day 1/d.png"]);
    rescan("renamed", 1, 1, moved).await;

    std::fs::rename(path("trip"), path("Trip 2026")).expect("move folder");
    let moved = names([
        "Trip 2026/b2.png",
        "Trip 2026/c.png",
        "Trip 2026/day 1/d.png",
        "a.png",
    ]);
    rescan("folder moved", 3, 3, moved).await;

    std::fs::remove_dir_all(path("Trip 2026")).expect("delete folder");
    std::fs::remove_file(path("a.png")).expect("delete file");
    rescan("deleted", 0, 4, names([])).await;
}

type Snapshot = Vec<(PathBuf, Option<SystemTime>, Option<Vec<u8>>)>;

fn snapshot(root: &Path) -> Snapshot {
    let mut entries: Snapshot = walkdir::WalkDir::new(root)
        .into_iter()
        .map(|entry| {
            let entry = entry.expect("library entry");
            let metadata = entry.metadata().expect("metadata");
            let content = entry
                .file_type()
                .is_file()
                .then(|| std::fs::read(entry.path()).expect("read file"));
            let is_late = cfg!(windows) && metadata.is_dir();
            let modified = metadata.modified().expect("modified");
            (entry.into_path(), (!is_late).then_some(modified), content)
        })
        .collect();
    entries.sort();
    entries
}

#[tokio::test]
async fn the_library_is_only_ever_read() {
    let sandbox = Sandbox::new();
    sandbox.write("good.png", png(1));
    sandbox.write("deep/er/broken.jpg", b"\xff\xd8\xffbroken");
    sandbox.write("deep/clip.mp4", b"not a video");
    sandbox.write("empty.webp", b"");
    let before = snapshot(&sandbox.root);

    let scanner = sandbox.scanner();
    scanner.spawn_watcher().expect("watch");
    scanner.scan_once().await.expect("scan");
    scanner.scan_once().await.expect("scan again");
    let thumbs = ThumbCache::new(sandbox.cache.join("thumbs"));
    for item in query_all(scanner.db(), &MediaQuery::default()) {
        for size in [ThumbSize::Sm, ThumbSize::Lg] {
            let _ = thumbs.get_or_generate(&sandbox.root, &item, size).await;
        }
    }

    assert_eq!(scanner.db().stats().expect("stats").total_photos, 3);
    assert_eq!(snapshot(&sandbox.root), before);
}

#[tokio::test(flavor = "multi_thread")]
async fn scans_take_turns() {
    let sandbox = Sandbox::new();
    for seed in 0..40 {
        sandbox.write(&format!("{seed}.png"), png(seed));
    }
    let scanner = sandbox.scanner();
    let mut events = scanner.subscribe();
    let scans: Vec<_> = (0..8)
        .map(|_| {
            let scanner = scanner.clone();
            tokio::spawn(async move { scanner.scan_once().await.expect("scan").added })
        })
        .collect();
    let mut added = 0;
    for scan in scans {
        added += scan.await.expect("scan task");
    }
    assert_eq!(added, 40, "every file is indexed by one scan only");

    for _ in 0..8 {
        assert!(matches!(events.try_recv(), Ok(ScanEvent::Started)));
        assert!(matches!(events.try_recv(), Ok(ScanEvent::Finished { .. })));
    }
    assert!(matches!(events.try_recv(), Err(TryRecvError::Empty)));
}

#[tokio::test]
async fn a_failed_scan_ends_and_keeps_the_index() {
    let sandbox = Sandbox::new();
    sandbox.write("photo.png", png(1));
    let scanner = sandbox.scanner();
    scanner.scan_once().await.expect("scan");

    std::fs::rename(&sandbox.root, sandbox.outside("unplugged")).expect("move library away");
    let mut events = scanner.subscribe();
    assert!(scanner.begin_scan());
    assert!(scanner.scan_once().await.is_err());

    assert!(!scanner.is_scanning());
    assert!(matches!(events.try_recv(), Ok(ScanEvent::Started)));
    match events.try_recv() {
        Ok(ScanEvent::Finished {
            added: 0,
            removed: 0,
            stats,
        }) => assert_eq!(stats.total_photos, 1),
        other => panic!("{other:?}"),
    }
    assert_eq!(indexed(&scanner), names(["photo.png"]));
}

#[tokio::test]
async fn an_unwritable_index_fails_the_scan_instead_of_hanging() {
    let sandbox = Sandbox::new();
    for seed in 0..600 {
        sandbox.write(&format!("{seed}.png"), png(seed));
    }
    let path = sandbox.cache.join("library.sqlite");
    let scanner = Scanner::new(Db::open(&path).expect("open index"), &sandbox.root);
    let conn = rusqlite::Connection::open(&path).expect("open index directly");
    conn.execute_batch(
        "CREATE TRIGGER refuse BEFORE INSERT ON media BEGIN SELECT RAISE(ABORT, 'disk full'); END",
    )
    .expect("create trigger");

    let err = scanner.scan_once().await.expect_err("scan must fail");
    assert!(err.contains("disk full"), "{err}");
    assert!(!scanner.is_scanning());
}

#[tokio::test]
#[cfg(unix)]
async fn unreadable_folders_keep_their_photos() {
    let sandbox = Sandbox::new();
    let paths = [
        "open/1.png",
        "open/2.png",
        "locked/3.png",
        "locked/deep/4.png",
    ];
    for path in paths {
        sandbox.write(path, png(1));
    }
    let scanner = sandbox.scanner();
    scanner.scan_once().await.expect("first scan");

    std::fs::remove_file(sandbox.root.join("open/2.png")).expect("delete photo");
    let Some(locked) = Locked::new(sandbox.root.join("locked")) else {
        return;
    };
    let summary = scanner.scan_once().await.expect("scan");
    assert_eq!((summary.added, summary.removed), (0, 1));
    drop(locked);
    let expected = fresh_index(&sandbox.root).await;
    assert_eq!(index_of(scanner.db()), expected);

    let locked = Locked::new(sandbox.root.clone());
    let err = scanner.scan_once().await.expect_err("unreadable library");
    assert!(err.contains("cannot read"), "{err}");
    drop(locked);
    assert_eq!(index_of(scanner.db()), expected);
}

#[tokio::test]
#[cfg(unix)]
async fn an_unmounted_library_keeps_its_photos_but_an_emptied_one_does_not() {
    let sandbox = Sandbox::new();
    let photos = ["1.png", "trip/2.png"].map(|path| sandbox.write(path, png(1)));
    let scanner = sandbox.scanner();
    scanner.scan_once().await.expect("first scan");
    let before = index_of(scanner.db());

    let drive = sandbox.outside("drive");
    std::fs::rename(&sandbox.root, &drive).expect("unmount");
    std::fs::create_dir(&sandbox.root).expect("empty mount point");
    for scanner in [&scanner, &sandbox.scanner()] {
        let err = scanner.scan_once().await.expect_err("no library");
        assert!(err.contains("unmounted drive, 2 photos"), "{err}");
        assert_eq!(index_of(scanner.db()), before);
    }

    std::fs::remove_dir(&sandbox.root).expect("remove mount point");
    std::fs::rename(&drive, &sandbox.root).expect("mount");
    let summary = scanner.scan_once().await.expect("scan");
    assert_eq!((summary.added, summary.removed), (0, 0));

    for photo in photos {
        std::fs::remove_file(photo).expect("delete photo");
    }
    std::fs::remove_dir(sandbox.root.join("trip")).expect("delete folder");
    let summary = scanner.scan_once().await.expect("scan");
    assert_eq!((summary.removed, summary.stats.total_photos), (2, 0));
}

#[tokio::test]
#[cfg(unix)]
async fn a_photo_that_was_unreadable_is_read_again() {
    let sandbox = Sandbox::new();
    let Some(locked) = Locked::new(sandbox.write("photo.png", png(1))) else {
        return;
    };
    let scanner = sandbox.scanner();
    scanner.scan_once().await.expect("first scan");
    drop(locked);
    scanner.scan_once().await.expect("second scan");
    assert_eq!(
        index_of(scanner.db()),
        fresh_index(&sandbox.root).await,
        "size and date are filled in"
    );
}

#[tokio::test]
async fn dates_of_an_older_index_are_corrected_once_and_nothing_is_lost() {
    let sandbox = Sandbox::new();
    sandbox.write("a.png", png(1));
    sandbox.write("trip/b.png", png(2));
    sandbox.write("trip/clip.mp4", b"not a video");
    sandbox.write("empty.webp", b"");
    let scanner = sandbox.scanner();
    scanner.scan_once().await.expect("first scan");
    let correct = index_of(scanner.db());
    let photo = query_all(scanner.db(), &MediaQuery::default())
        .into_iter()
        .find(|item| item.filename == "a.png")
        .expect("photo");
    let thumbs = ThumbCache::new(sandbox.cache.join("thumbs"));
    let thumb = thumbs.get_or_generate(&sandbox.root, &photo, ThumbSize::Sm);
    thumb.await.expect("thumbnail");
    drop(scanner);

    let older = rusqlite::Connection::open(sandbox.cache.join("library.sqlite"));
    older
        .expect("open index directly")
        .execute_batch("UPDATE media SET taken_at = taken_at - 3600; PRAGMA user_version = 0;")
        .expect("make an older index");

    let scanner = sandbox.scanner();
    let drive = sandbox.outside("drive");
    std::fs::rename(&sandbox.root, &drive).expect("unplug");
    assert!(scanner.scan_once().await.is_err());
    assert_eq!(indexed(&scanner), correct.keys().cloned().collect());
    std::fs::rename(&drive, &sandbox.root).expect("plug in");

    let summary = scanner.scan_once().await.expect("scan");
    assert_eq!((summary.added, summary.removed), (4, 0));
    assert_eq!(index_of(scanner.db()), correct);
    assert!(thumbs.thumb_path(&photo, ThumbSize::Sm).exists());

    let summary = sandbox.scanner().scan_once().await.expect("scan again");
    assert_eq!((summary.added, summary.removed), (0, 0));
}
