#![allow(dead_code)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use diascope::db::{Db, MediaItem, MediaKind, MediaQuery, media_id};
use diascope::scanner::{ScanEvent, Scanner};
use image::{ImageFormat, Rgb, RgbImage};
use tokio::sync::broadcast::Receiver;

pub const CORNERS: [[u8; 3]; 4] = [[220, 30, 30], [30, 200, 30], [30, 30, 220], [230, 220, 40]];

pub struct Sandbox {
    base: PathBuf,
    pub root: PathBuf,
    pub cache: PathBuf,
}

impl Sandbox {
    pub fn new() -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let ticket = COUNTER.fetch_add(1, Ordering::Relaxed);
        let name = format!("diascope-library-{}-{ticket}", std::process::id());
        let base = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("library")).expect("create library");
        let base = std::fs::canonicalize(base).expect("canonical sandbox");
        Self {
            root: base.join("library"),
            cache: base.join("cache"),
            base,
        }
    }

    pub fn outside(&self, name: &str) -> PathBuf {
        self.base.join(name)
    }

    pub fn write(&self, rel_path: &str, bytes: impl AsRef<[u8]>) -> PathBuf {
        let path = self.root.join(rel_path);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("create folders");
        std::fs::write(&path, bytes).expect("write file");
        path
    }

    pub fn scanner(&self) -> Scanner {
        let db = Db::open(&self.cache.join("library.sqlite")).expect("open index");
        Scanner::new(db, &self.root)
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

#[cfg(unix)]
pub struct Locked(PathBuf);

#[cfg(unix)]
impl Locked {
    pub fn new(path: PathBuf) -> Option<Self> {
        let locked = Self(path);
        locked.set_mode(0o000);
        if std::fs::File::open(&locked.0).is_ok() {
            eprintln!("skipped: this user can read everything");
            return None;
        }
        Some(locked)
    }

    fn set_mode(&self, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        let permissions = std::fs::Permissions::from_mode(mode);
        std::fs::set_permissions(&self.0, permissions).expect("change permissions");
    }
}

#[cfg(unix)]
impl Drop for Locked {
    fn drop(&mut self) {
        self.set_mode(0o755);
    }
}

pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    pub fn below(&mut self, n: u64) -> usize {
        (self.next() % n) as usize
    }
}

pub fn quarters(width: u32, height: u32) -> RgbImage {
    RgbImage::from_fn(width, height, |x, y| {
        let (right, bottom) = (x * 2 >= width, y * 2 >= height);
        Rgb(CORNERS[usize::from(right) + 2 * usize::from(bottom)])
    })
}

pub fn encode(image: &image::DynamicImage, format: ImageFormat) -> Vec<u8> {
    let mut bytes = std::io::Cursor::new(Vec::new());
    image.write_to(&mut bytes, format).expect("encode image");
    bytes.into_inner()
}

pub fn png(seed: u32) -> Vec<u8> {
    let color = Rgb([seed as u8, (seed >> 8) as u8, (seed >> 16) as u8]);
    let image = RgbImage::from_pixel(4 + seed % 7, 3 + seed % 5, color);
    encode(&image.into(), ImageFormat::Png)
}

pub fn photo_item(rel_path: &str) -> MediaItem {
    let (folder, filename) = rel_path.rsplit_once('/').unwrap_or(("", rel_path));
    MediaItem {
        id: media_id(rel_path),
        rel_path: rel_path.to_owned(),
        folder: folder.to_owned(),
        filename: filename.to_owned(),
        kind: MediaKind::Photo,
        size_bytes: 1024,
        mtime_ns: 7,
        taken_at: 100,
        width: 4000,
        height: 3000,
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

pub fn query_all(db: &Db, query: &MediaQuery) -> Vec<MediaItem> {
    let mut query = query.clone();
    let mut items = Vec::new();
    loop {
        let page = db.query_media(&query).expect("query page");
        items.extend(page.items);
        if !page.has_more {
            return items;
        }
        assert!(page.next_taken.is_some() && page.next_id.is_some());
        query.before_taken = page.next_taken;
        query.before_id = page.next_id;
    }
}

pub fn index_of(db: &Db) -> BTreeMap<String, String> {
    query_all(db, &MediaQuery::default())
        .into_iter()
        .map(|item| (item.rel_path.clone(), format!("{item:?}")))
        .collect()
}

pub async fn fresh_index(root: &Path) -> BTreeMap<String, String> {
    let db = Db::open_in_memory().expect("in-memory index");
    let scanner = Scanner::new(db.clone(), root);
    scanner.scan_once().await.expect("fresh scan");
    index_of(&db)
}

pub async fn eventually(what: &str, mut check: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !check() {
        assert!(Instant::now() < deadline, "timed out waiting until {what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

pub fn decode(jpeg: &[u8]) -> RgbImage {
    image::load_from_memory_with_format(jpeg, ImageFormat::Jpeg)
        .expect("decode thumbnail")
        .into_rgb8()
}

pub fn corners(image: &RgbImage) -> [[u8; 3]; 4] {
    let (width, height) = (image.width(), image.height());
    let spots = [
        (width / 4, height / 4),
        (width * 3 / 4, height / 4),
        (width / 4, height * 3 / 4),
        (width * 3 / 4, height * 3 / 4),
    ];
    spots.map(|(x, y)| image.get_pixel(x, y).0)
}

pub fn assert_color(found: [u8; 3], expected: [u8; 3], tolerance: i32, what: &str) {
    for (got, want) in found.into_iter().zip(expected) {
        assert!(
            (i32::from(got) - i32::from(want)).abs() <= tolerance,
            "{what}: found {found:?}, expected {expected:?} within {tolerance}"
        );
    }
}

pub fn assert_colors(found: [[u8; 3]; 4], expected: [[u8; 3]; 4], tolerance: i32, what: &str) {
    for (index, (found, expected)) in found.into_iter().zip(expected).enumerate() {
        assert_color(
            found,
            expected,
            tolerance,
            &format!("{what} corner {index}"),
        );
    }
}

pub fn cache_files(sandbox: &Sandbox) -> Vec<PathBuf> {
    std::fs::read_dir(&sandbox.cache)
        .map(|entries| entries.flatten().map(|entry| entry.path()).collect())
        .unwrap_or_default()
}

pub async fn watched(sandbox: &Sandbox) -> Scanner {
    let scanner = sandbox.scanner();
    scanner.spawn_watcher().expect("watch");
    scanner.scan_once().await.expect("first scan");
    scanner
}

pub fn full_scans(events: &mut Receiver<ScanEvent>) -> usize {
    std::iter::from_fn(|| events.try_recv().ok())
        .filter(|event| matches!(event, ScanEvent::Started))
        .count()
}
