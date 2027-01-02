mod library_support;
use library_support::*;

use std::collections::{BTreeMap, HashSet};

use diascope::db::{Db, FolderEntry, MediaItem, MediaKind, MediaQuery, TimelineItem, media_id};
use rusqlite::{Connection, params};

const FOLDERS: [&str; 16] = [
    "",
    "a",
    "a/b",
    "a/b/c",
    "a b",
    "a-b",
    "a!",
    "A",
    "A/b",
    "100%",
    "100x/y",
    "a_b",
    "aXb",
    "it's \"q\"",
    "Ünï/日本",
    " spaced ",
];

const TERMS: [Option<&str>; 9] = [
    None,
    Some("img_1"),
    Some("%"),
    Some("_"),
    Some("\\"),
    Some("'"),
    Some(" fuji "),
    Some("35MM_"),
    Some("nothing at all"),
];

fn random_items(rng: &mut Rng, count: usize) -> Vec<MediaItem> {
    (0..count)
        .map(|i| {
            let folder = FOLDERS[rng.below(FOLDERS.len() as u64)];
            let name = match rng.below(4) {
                0 => format!("IMG_{i}.jpg"),
                1 => format!("50%_{i}.jpg"),
                2 => format!("back\\slash{i}.jpg"),
                _ => format!("Čaša {i}.jpg"),
            };
            let rel_path = match folder {
                "" => name,
                _ => format!("{folder}/{name}"),
            };
            let mut item = photo_item(&rel_path);
            if i % 3 == 0 {
                item.kind = MediaKind::Video;
            }
            item.taken_at = rng.below(5) as i64 * 10;
            item.size_bytes = rng.below(1000) as u64;
            if rng.below(2) == 0 {
                item.camera_make = Some("Fujifilm".to_owned());
            }
            if rng.below(2) == 0 {
                item.lens_model = Some("XF 35mm_F1.4".to_owned());
            }
            item
        })
        .collect()
}

fn ids(items: &[MediaItem]) -> Vec<String> {
    items.iter().map(|item| item.id.clone()).collect()
}

fn searchable(item: &MediaItem) -> [&str; 5] {
    [
        item.filename.as_str(),
        item.folder.as_str(),
        item.camera_make.as_deref().unwrap_or(""),
        item.camera_model.as_deref().unwrap_or(""),
        item.lens_model.as_deref().unwrap_or(""),
    ]
}

fn expected(items: &[MediaItem], query: &MediaQuery) -> Vec<String> {
    let folder = query.folder.as_deref().unwrap_or("");
    let prefix = format!("{folder}/");
    let term = query.q.as_deref().unwrap_or("").trim().to_lowercase();
    let mut hits: Vec<&MediaItem> = items
        .iter()
        .filter(|item| {
            if !folder.is_empty() && item.folder != folder && !item.folder.starts_with(&prefix) {
                return false;
            }
            if query.kind.is_some_and(|kind| item.kind != kind) {
                return false;
            }
            if !term.is_empty()
                && !searchable(item)
                    .iter()
                    .any(|field| field.to_lowercase().contains(&term))
            {
                return false;
            }
            match (query.before_taken, &query.before_id) {
                (Some(taken), Some(id)) => (item.taken_at, &item.id) < (taken, id),
                (Some(taken), None) => item.taken_at < taken,
                _ => true,
            }
        })
        .collect();
    hits.sort_by(|a, b| b.taken_at.cmp(&a.taken_at).then_with(|| b.id.cmp(&a.id)));
    hits.iter().map(|item| item.id.clone()).collect()
}

fn queried(db: &Db, query: &MediaQuery) -> Vec<String> {
    ids(&query_all(db, query))
}

fn timeline_ids(db: &Db, query: &MediaQuery) -> Vec<String> {
    let items = db.timeline(query).expect("timeline");
    items.iter().map(TimelineItem::media_id).collect()
}

#[test]
fn every_filter_matches_a_plain_model_page_by_page() {
    let mut rng = Rng(0x5eed_1234);
    let items = random_items(&mut rng, 1500);
    let db = Db::open_in_memory().expect("in-memory index");
    db.upsert_batch(&items).expect("insert items");

    let mut folders: Vec<Option<String>> = vec![None];
    folders.extend(FOLDERS.map(|folder| Some(folder.to_owned())));
    folders.push(Some("missing".to_owned()));
    folders.push(Some("b".to_owned()));

    let limits = [7usize, 120, 1000];
    let mut rotation = 0usize;
    for folder in &folders {
        for kind in [None, Some(MediaKind::Photo), Some(MediaKind::Video)] {
            for q in TERMS {
                let mut query = MediaQuery {
                    folder: folder.clone(),
                    kind,
                    q: q.map(str::to_owned),
                    ..MediaQuery::default()
                };
                let want = expected(&items, &query);
                query.limit = if want.len() < 40 {
                    1
                } else {
                    rotation += 1;
                    limits[rotation % limits.len()]
                };
                assert_eq!(queried(&db, &query), want, "query {query:?}");
                assert_eq!(timeline_ids(&db, &query), want, "timeline {query:?}");
            }
        }
    }
}

#[test]
fn a_timeline_item_has_what_a_grid_needs() {
    let mut video = photo_item("clip.mp4");
    video.kind = MediaKind::Video;
    video.duration_ms = Some(61_000);
    video.mtime_ns = -7;
    let db = Db::open_in_memory().expect("in-memory index");
    db.upsert_batch(&[video.clone(), photo_item("photo.jpg")])
        .expect("insert items");

    let videos = MediaQuery {
        kind: Some(MediaKind::Video),
        ..MediaQuery::default()
    };
    let expected = TimelineItem {
        id: u64::from_str_radix(&video.id, 16).expect("hexadecimal id"),
        taken_at: 100,
        mtime_ns: -7,
        size_bytes: video.size_bytes,
        width: 4000,
        height: 3000,
        is_video: true,
        duration_ms: Some(61_000),
    };
    assert_eq!(db.timeline(&videos), Ok(vec![expected]));
    let all = db.timeline(&MediaQuery::default()).expect("timeline");
    let photo = all.iter().find(|item| !item.is_video).expect("photo");
    assert_eq!(photo.media_id(), media_id("photo.jpg"));
    assert_eq!(photo.duration_ms, None);
}

#[test]
fn big_folders_are_read_through_the_date_index_with_the_same_result() {
    let mut rng = Rng(0xb16_0001);
    let mut items: Vec<MediaItem> = (0..21_000i64)
        .map(|i| {
            let mut item = photo_item(&format!("big/x/IMG_{i}.jpg"));
            item.taken_at = i / 50;
            if i % 3 == 0 {
                item.kind = MediaKind::Video;
            }
            item
        })
        .collect();
    items.extend(random_items(&mut rng, 500));
    let db = Db::open_in_memory().expect("in-memory index");
    db.upsert_batch(&items).expect("insert items");

    for (kind, q) in [
        (None, None),
        (Some(MediaKind::Video), None),
        (None, Some("IMG_77")),
    ] {
        let query = MediaQuery {
            folder: Some("big".to_owned()),
            kind,
            q: q.map(str::to_owned),
            limit: 1000,
            ..MediaQuery::default()
        };
        let want = expected(&items, &query);
        assert_eq!(queried(&db, &query), want, "query {query:?}");
        assert_eq!(timeline_ids(&db, &query), want, "timeline {query:?}");
    }
}

#[test]
fn deep_pages_continue_after_the_cursor_even_without_an_id() {
    let mut rng = Rng(0xc0ffee);
    let items = random_items(&mut rng, 400);
    let db = Db::open_in_memory().expect("in-memory index");
    db.upsert_batch(&items).expect("insert items");

    let query = MediaQuery {
        before_taken: Some(20),
        before_id: None,
        limit: 3,
        ..MediaQuery::default()
    };
    let got = query_all(&db, &query);
    assert!(
        got.iter().all(|item| item.taken_at < 20),
        "every row must be older than the cursor"
    );
    let want = expected(&items, &query);
    assert!(want.len() > 3 && want.len() < items.len());
    assert_eq!(ids(&got), want);
}

fn folder_rows(folders: Vec<FolderEntry>) -> Vec<(String, String, usize)> {
    folders
        .into_iter()
        .map(|entry| (entry.path, entry.name, entry.count))
        .collect()
}

fn folder_model(model: &BTreeMap<String, MediaItem>) -> Vec<(String, String, usize)> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for item in model.values() {
        let mut path = item.folder.as_str();
        loop {
            *counts.entry(path.to_owned()).or_default() += 1;
            if path.is_empty() {
                break;
            }
            path = path.rsplit_once('/').map_or("", |(parent, _)| parent);
        }
    }
    counts
        .into_iter()
        .map(|(path, count)| {
            let last = path.rsplit('/').next().unwrap_or("").to_owned();
            let name = if last.is_empty() {
                "/".to_owned()
            } else {
                last
            };
            (path, name, count)
        })
        .collect()
}

fn stats_model(model: &BTreeMap<String, MediaItem>) -> (usize, usize, u64) {
    let photos = model
        .values()
        .filter(|i| i.kind == MediaKind::Photo)
        .count();
    let bytes = model.values().map(|item| item.size_bytes).sum();
    (photos, model.len() - photos, bytes)
}

#[test]
fn counters_follow_every_change() {
    let sandbox = Sandbox::new();
    let db = Db::open(&sandbox.cache.join("library.sqlite")).expect("open index");
    let mirror = db.clone();

    let mut rng = Rng(0x40d00d);
    let pool = random_items(&mut rng, 300);
    let mut model: BTreeMap<String, MediaItem> = BTreeMap::new();

    for round in 0..40 {
        if model.is_empty() || rng.below(2) == 0 {
            let mut batch = Vec::new();
            for _ in 0..1 + rng.below(30) {
                let mut item = pool[rng.below(pool.len() as u64)].clone();
                item.size_bytes = rng.below(1000) as u64;
                batch.push(item);
            }
            db.upsert_batch(&batch).expect("upsert items");
            for item in batch {
                model.insert(item.rel_path.clone(), item);
            }
        } else {
            let paths: Vec<String> = model.keys().cloned().collect();
            let gone: Vec<String> = (0..1 + rng.below(5))
                .map(|_| paths[rng.below(paths.len() as u64)].clone())
                .collect();
            db.remove_paths(&gone).expect("remove items");
            for rel_path in gone {
                model.remove(&rel_path);
            }
        }

        let want_stats = stats_model(&model);
        let want_folders = folder_model(&model);
        for handle in [&db, &mirror] {
            let stats = handle.stats().expect("stats");
            let got = (stats.total_photos, stats.total_videos, stats.total_bytes);
            assert_eq!(got, want_stats, "stats in round {round}");
            let folders = handle.list_folders().expect("list folders");
            assert_eq!(
                folder_rows(folders),
                want_folders,
                "folders in round {round}"
            );
        }
    }
}

#[test]
fn remove_missing_reports_the_removed_ids() {
    let db = Db::open_in_memory().expect("in-memory index");
    let items = [photo_item("keep.jpg"), photo_item("gone.jpg")];
    db.upsert_batch(&items).expect("insert items");
    let live: HashSet<String> = ["keep.jpg".to_owned()].into_iter().collect();

    let removed = db.remove_missing(&live).expect("remove missing");
    assert_eq!(removed, [media_id("gone.jpg")]);
    assert!(
        db.get_by_id(&media_id("gone.jpg"))
            .expect("lookup")
            .is_none()
    );
    assert_eq!(db.stats().expect("stats").total_photos, 1);
}

fn keys_under(db: &Db, rel_path: &str) -> Vec<String> {
    let mut keys: Vec<String> = db
        .fingerprints_under(rel_path)
        .expect("fingerprints")
        .into_keys()
        .collect();
    keys.sort();
    keys
}

#[test]
fn fingerprints_cover_a_file_or_a_whole_folder() {
    let db = Db::open_in_memory().expect("in-memory index");
    let paths = [
        "a.jpg",
        "a.jpg/x.jpg",
        "a/b.jpg",
        "a/c/d.jpg",
        "a b/e.jpg",
        "a0.jpg",
        "ab.jpg",
    ];
    db.upsert_batch(&paths.map(photo_item))
        .expect("insert items");

    assert_eq!(keys_under(&db, "a"), ["a/b.jpg", "a/c/d.jpg"]);
    assert_eq!(keys_under(&db, "a.jpg"), ["a.jpg", "a.jpg/x.jpg"]);
    assert!(keys_under(&db, "zzz").is_empty());
}

fn insert_legacy_row(conn: &Connection, rel_path: &str, taken_at: i64, size_bytes: i64) {
    let (folder, filename) = rel_path.rsplit_once('/').unwrap_or(("", rel_path));
    conn.execute(
        "INSERT INTO media (id, rel_path, folder, filename, kind, size_bytes, mtime_ns, taken_at,
                            width, height, orientation, camera_make, camera_model, lens_model,
                            focal_length, aperture, exposure, iso, duration_ms, blur_hex)
         VALUES (?1, ?2, ?3, ?4, 'photo', ?5, 7, ?6, 4000, 3000, 1, NULL, NULL, NULL, NULL,
                 NULL, NULL, NULL, NULL, NULL)",
        params![
            media_id(rel_path),
            rel_path,
            folder,
            filename,
            size_bytes,
            taken_at
        ],
    )
    .expect("insert legacy row");
}

#[test]
fn an_index_from_an_older_version_keeps_working() {
    let sandbox = Sandbox::new();
    let path = sandbox.cache.join("library.sqlite");
    std::fs::create_dir_all(&sandbox.cache).expect("create cache folder");

    let conn = Connection::open(&path).expect("create old index");
    conn.execute_batch(
        "CREATE TABLE media (
             id TEXT PRIMARY KEY, rel_path TEXT NOT NULL UNIQUE, folder TEXT NOT NULL,
             filename TEXT NOT NULL, kind TEXT NOT NULL, size_bytes INTEGER NOT NULL,
             mtime_ns INTEGER NOT NULL, taken_at INTEGER NOT NULL, width INTEGER NOT NULL,
             height INTEGER NOT NULL, orientation INTEGER NOT NULL, camera_make TEXT,
             camera_model TEXT, lens_model TEXT, focal_length TEXT, aperture TEXT,
             exposure TEXT, iso INTEGER, duration_ms INTEGER, blur_hex TEXT);
         CREATE INDEX media_taken_idx ON media (taken_at DESC, id DESC);
         CREATE INDEX media_folder_taken_idx ON media (folder, taken_at DESC, id DESC);",
    )
    .expect("old schema");
    insert_legacy_row(&conn, "one.jpg", 10, 100);
    insert_legacy_row(&conn, "old/two.jpg", 20, 300);
    drop(conn);

    let db = Db::open(&path).expect("open old index");
    drop(db);
    let db = Db::open(&path).expect("reopen upgraded index");

    let all = query_all(&db, &MediaQuery::default());
    let paths: Vec<&str> = all.iter().map(|item| item.rel_path.as_str()).collect();
    assert_eq!(paths, ["old/two.jpg", "one.jpg"]);
    let query = MediaQuery {
        folder: Some("old".to_owned()),
        ..MediaQuery::default()
    };
    let in_old = query_all(&db, &query);
    assert_eq!(in_old.len(), 1);
    assert_eq!(in_old[0].rel_path, "old/two.jpg");
    let stats = db.stats().expect("stats");
    let totals = (stats.total_photos, stats.total_videos, stats.total_bytes);
    assert_eq!(
        totals,
        (2, 0, 402),
        "sizes are off by one so that the next scan reads the files again"
    );

    let conn = Connection::open(&path).expect("read schema");
    let mut stmt = conn
        .prepare(
            "SELECT name FROM sqlite_master WHERE type = 'index' AND sql IS NOT NULL \
             ORDER BY name",
        )
        .expect("prepare");
    let indexes: Vec<String> = stmt
        .query_map([], |row| row.get(0))
        .expect("query indexes")
        .collect::<Result<_, _>>()
        .expect("read indexes");
    assert_eq!(
        indexes,
        ["media_by_date", "media_by_folder", "media_by_kind"]
    );
}

#[test]
fn a_second_handle_on_the_same_file_sees_the_rows() {
    let sandbox = Sandbox::new();
    let path = sandbox.cache.join("library.sqlite");
    let mut rng = Rng(0xbeef_0001);
    let items = random_items(&mut rng, 60);
    let want = expected(&items, &MediaQuery::default());

    let first = Db::open(&path).expect("open index");
    let second = Db::open(&path).expect("open index again");
    first.upsert_batch(&items).expect("insert items");
    assert_eq!(queried(&second, &MediaQuery::default()), want);
    drop(first);
    drop(second);

    let reopened = Db::open(&path).expect("reopen index");
    assert_eq!(queried(&reopened, &MediaQuery::default()), want);
}

#[test]
fn reads_do_not_wait_for_a_write_in_progress() {
    let sandbox = Sandbox::new();
    let path = sandbox.cache.join("library.sqlite");
    let db = Db::open(&path).expect("open index");
    let known = photo_item("known.jpg");
    db.upsert_batch(std::slice::from_ref(&known))
        .expect("insert item");

    let blocker = Connection::open(&path).expect("open index directly");
    blocker.execute_batch("BEGIN IMMEDIATE").expect("block");
    let writer = {
        let db = db.clone();
        std::thread::spawn(move || db.upsert_batch(&[photo_item("new.jpg")]))
    };
    for _ in 0..200 {
        assert!(db.get_by_id(&known.id).expect("lookup").is_some());
        assert_eq!(db.stats().expect("stats").total_photos, 1);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(!writer.is_finished());
    blocker.execute_batch("COMMIT").expect("unblock");

    writer.join().expect("writer").expect("insert item");
    assert_eq!(db.stats().expect("stats").total_photos, 2);
}

#[test]
fn counters_follow_changes_of_another_process() {
    let sandbox = Sandbox::new();
    let path = sandbox.cache.join("library.sqlite");
    let first = Db::open(&path).expect("open index");
    let second = Db::open(&path).expect("open index again");
    assert_eq!(first.stats().expect("stats").total_photos, 0);

    second
        .upsert_batch(&["a/1.jpg", "2.jpg"].map(photo_item))
        .expect("insert items");
    assert_eq!(first.stats().expect("stats").total_photos, 2);
    second
        .remove_paths(&["a/1.jpg".to_owned()])
        .expect("remove item");
    let folders = folder_rows(first.list_folders().expect("list folders"));
    assert_eq!(folders, [(String::new(), "/".to_owned(), 1)]);
}
