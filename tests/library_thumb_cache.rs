mod library_support;
use library_support::*;

use std::sync::Arc;
use std::time::Duration;

use diascope::db::{MediaItem, MediaKind};
use diascope::thumbs::{ThumbCache, ThumbSize};
use image::{ImageFormat, Rgb, RgbImage};
use tokio::task::JoinHandle;

#[tokio::test]
#[cfg(unix)]
async fn thumbnails_are_private_files() {
    use std::os::unix::fs::PermissionsExt;

    let sandbox = Sandbox::new();
    sandbox.write("photo.png", png(3));
    let item = photo_item("photo.png");
    let cache = ThumbCache::new(&sandbox.cache);
    cache
        .get_or_generate(&sandbox.root, &item, ThumbSize::Sm)
        .await
        .expect("thumbnail");

    let path = cache.thumb_path(&item, ThumbSize::Sm);
    let mode = std::fs::metadata(&path)
        .expect("thumbnail metadata")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600, "{}", path.display());
    let entries = cache_files(&sandbox);
    assert_eq!(entries.len(), 1, "{entries:?}");
}

#[tokio::test]
async fn a_replaced_photo_gets_a_new_thumbnail() {
    let sandbox = Sandbox::new();
    let cache = ThumbCache::new(&sandbox.cache);
    sandbox.write(
        "photo.png",
        encode(&quarters(60, 40).into(), ImageFormat::Png),
    );
    let mut item = photo_item("photo.png");
    let (first, _) = cache
        .get_or_generate(&sandbox.root, &item, ThumbSize::Sm)
        .await
        .expect("first thumbnail");
    assert_colors(corners(&decode(&first)), CORNERS, 24, "original");

    let replacement = RgbImage::from_pixel(60, 40, Rgb([20, 190, 210]));
    sandbox.write("photo.png", encode(&replacement.into(), ImageFormat::Png));
    item.mtime_ns = 8;
    let (second, _) = cache
        .get_or_generate(&sandbox.root, &item, ThumbSize::Sm)
        .await
        .expect("second thumbnail");
    assert_colors(
        corners(&decode(&second)),
        [[20, 190, 210]; 4],
        24,
        "replacement",
    );

    assert_eq!(cache.cached_ids(), vec![item.id.clone()]);
    cache.remove_for_ids(&["other".to_owned()]);
    assert!(!cache_files(&sandbox).is_empty());
    cache.remove_for_ids(&[item.id.clone()]);
    assert!(
        cache_files(&sandbox).is_empty(),
        "{:?}",
        cache_files(&sandbox)
    );
}

fn shared_cache(sandbox: &Sandbox) -> (Arc<ThumbCache>, MediaItem) {
    sandbox.write(
        "photo.jpg",
        include_bytes!("library_support/fixtures/baseline.jpg"),
    );
    let cache = Arc::new(ThumbCache::new(&sandbox.cache));
    (cache, photo_item("photo.jpg"))
}

fn request(
    sandbox: &Sandbox,
    cache: &Arc<ThumbCache>,
    item: &MediaItem,
) -> JoinHandle<Result<(Vec<u8>, &'static str), String>> {
    let (cache, root, item) = (Arc::clone(cache), sandbox.root.clone(), item.clone());
    tokio::spawn(async move { cache.get_or_generate(&root, &item, ThumbSize::Lg).await })
}

#[tokio::test(flavor = "multi_thread")]
#[cfg(target_os = "linux")]
async fn simultaneous_requests_do_the_work_once() {
    use std::collections::HashSet;

    use notify::event::{ModifyKind, RenameMode};
    use notify::{EventKind, RecursiveMode, Watcher};

    let sandbox = Sandbox::new();
    let (cache, item) = shared_cache(&sandbox);
    std::fs::create_dir_all(&sandbox.cache).expect("create cache");
    let (tx, renamed) = std::sync::mpsc::channel();
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        let event = event.expect("cache event");
        if event.kind == EventKind::Modify(ModifyKind::Name(RenameMode::To)) {
            let _ = tx.send(event.paths[0].clone());
        }
    })
    .expect("create watcher");
    watcher
        .watch(&sandbox.cache, RecursiveMode::NonRecursive)
        .expect("watch cache");

    let requests: Vec<_> = (0..24).map(|_| request(&sandbox, &cache, &item)).collect();
    let mut answers = HashSet::new();
    for answer in requests {
        answers.insert(answer.await.expect("request").expect("thumbnail").0);
    }
    assert_eq!(answers.len(), 1);

    let marker = sandbox.cache.join("marker");
    std::fs::write(sandbox.outside("marker"), "").expect("write marker");
    std::fs::rename(sandbox.outside("marker"), &marker).expect("move marker");
    let finished: Vec<_> = renamed.iter().take_while(|path| *path != marker).collect();
    assert_eq!(finished, [cache.thumb_path(&item, ThumbSize::Lg)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelled_requests_leave_nothing_stuck() {
    let sandbox = Sandbox::new();
    let (cache, mut item) = shared_cache(&sandbox);
    for round in 0..40 {
        item.mtime_ns = round;
        let requests: Vec<_> = (0..4).map(|_| request(&sandbox, &cache, &item)).collect();
        tokio::time::sleep(Duration::from_micros(round as u64 * 250)).await;
        for request in requests {
            request.abort();
        }
        let retry = tokio::time::timeout(Duration::from_secs(60), request(&sandbox, &cache, &item));
        let answer = retry.await.expect("the retry is stuck").expect("request");
        assert_eq!(answer.expect("thumbnail").1, "image/jpeg");
    }
}

#[tokio::test]
async fn a_failure_is_not_remembered_for_a_repaired_photo() {
    let sandbox = Sandbox::new();
    let cache = ThumbCache::new(&sandbox.cache);
    let item = photo_item("photo.png");
    let get = || cache.get_or_generate(&sandbox.root, &item, ThumbSize::Sm);
    let whole = encode(&quarters(600, 400).into(), ImageFormat::Png);
    for broken in [&whole[..10], &whole[..whole.len() / 2]] {
        sandbox.write("photo.png", broken);
        assert!(get().await.is_err());
    }
    sandbox.write("photo.png", whole);
    assert!(get().await.is_ok());
}

fn ffmpeg(args: &[&str]) -> bool {
    std::process::Command::new("ffmpeg")
        .args(["-loglevel", "error", "-y"])
        .args(args)
        .output()
        .is_ok_and(|output| output.status.success())
}

#[tokio::test]
async fn unreadable_videos_get_a_card() {
    let sandbox = Sandbox::new();
    sandbox.write("a & b.mp4", b"not a video");
    let mut item = photo_item("a & b.mp4");
    item.kind = MediaKind::Video;
    let cache = ThumbCache::new(&sandbox.cache);
    for _ in 0..3 {
        let answer = cache.get_or_generate(&sandbox.root, &item, ThumbSize::Sm);
        let (card, mime) = answer.await.expect("card");
        assert_eq!(mime, "image/svg+xml");
        let card = String::from_utf8(card).expect("card is text");
        assert!(card.contains("a &amp; b.mp4"), "{card}");
    }
    assert!(cache_files(&sandbox).is_empty(), "cards are not cached");
}

#[tokio::test]
async fn video_frames_fit_the_thumbnail_size() {
    let sandbox = Sandbox::new();
    for (name, size, seconds, expected) in [
        ("portrait.mp4", "720x1280", "2", (270, 480)),
        ("landscape.mp4", "1280x720", "2", (480, 270)),
        ("short-and-small.mp4", "160x90", "0.4", (160, 90)),
    ] {
        let source = format!("testsrc=size={size}:rate=10:duration={seconds}");
        let path = sandbox.root.join(name);
        let path = path.to_str().expect("path");
        if !ffmpeg(&["-f", "lavfi", "-i", &source, "-c:v", "mpeg4", path]) {
            eprintln!("skipped: no working ffmpeg");
            return;
        }
        let mut item = photo_item(name);
        item.kind = MediaKind::Video;
        let answer = ThumbCache::new(&sandbox.cache);
        let answer = answer.get_or_generate(&sandbox.root, &item, ThumbSize::Sm);
        let (frame, mime) = answer.await.expect(name);
        assert_eq!(mime, "image/jpeg", "{name}");
        assert_eq!(decode(&frame).dimensions(), expected, "{name}");
    }
}

#[tokio::test]
async fn videos_without_a_frame_are_tried_once() {
    let sandbox = Sandbox::new();
    let cache = ThumbCache::new(&sandbox.cache);
    let path = sandbox.write("clip.mp4", b"not a video");
    let mut item = photo_item("clip.mp4");
    item.kind = MediaKind::Video;
    if !ffmpeg(&["-version"]) {
        eprintln!("skipped: no working ffmpeg");
        return;
    }
    let get = async |item: &MediaItem| {
        let answer = cache.get_or_generate(&sandbox.root, item, ThumbSize::Sm);
        answer.await.expect("card or frame").1
    };
    assert_eq!(get(&item).await, "image/svg+xml");

    let source = "testsrc=size=160x90:rate=10:duration=1";
    let path = path.to_str().expect("path");
    if !ffmpeg(&["-f", "lavfi", "-i", source, "-c:v", "mpeg4", path]) {
        return;
    }
    assert_eq!(get(&item).await, "image/svg+xml", "not tried again");
    item.mtime_ns += 1;
    assert_eq!(get(&item).await, "image/jpeg", "a changed file is");
}

#[tokio::test]
#[cfg(unix)]
async fn a_video_that_was_unreadable_is_tried_again() {
    let sandbox = Sandbox::new();
    let clip = sandbox.root.join("clip.mp4");
    let source = "testsrc=size=160x90:rate=10:duration=1";
    let path = clip.to_str().expect("path");
    if !ffmpeg(&["-f", "lavfi", "-i", source, "-c:v", "mpeg4", path]) {
        eprintln!("skipped: no working ffmpeg");
        return;
    }
    let Some(locked) = Locked::new(clip) else {
        return;
    };
    let cache = ThumbCache::new(&sandbox.cache);
    let mut item = photo_item("clip.mp4");
    item.kind = MediaKind::Video;
    let get = async || {
        let answer = cache.get_or_generate(&sandbox.root, &item, ThumbSize::Sm);
        answer.await.expect("card or frame").1
    };
    assert_eq!(get().await, "image/svg+xml");
    drop(locked);
    assert_eq!(get().await, "image/jpeg");
}

#[test]
fn many_damaged_photos_at_once_do_not_wait_for_each_other() {
    let sandbox = Sandbox::new();
    let (cache, mut item) = shared_cache(&sandbox);
    let whole = include_bytes!("library_support/fixtures/baseline.jpg");
    sandbox.write("photo.jpg", &whole[..whole.len() / 2]);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .max_blocking_threads(2)
        .enable_all()
        .build()
        .expect("runtime");
    let answers = runtime.block_on(async {
        let requests: Vec<_> = (0..40)
            .map(|mtime_ns| {
                item.mtime_ns = mtime_ns;
                request(&sandbox, &cache, &item)
            })
            .collect();
        let answers = async {
            for request in requests {
                let answer = request.await.expect("request");
                answer.expect("what is left of the photo");
            }
        };
        tokio::time::timeout(Duration::from_secs(60), answers).await
    });
    runtime.shutdown_background();
    assert!(answers.is_ok(), "the requests are stuck");
}

#[tokio::test]
async fn thumbnails_are_shown_even_when_they_cannot_be_saved() {
    let sandbox = Sandbox::new();
    let (_, item) = shared_cache(&sandbox);
    let cache = ThumbCache::new(sandbox.root.join("photo.jpg/cache"));
    let answer = cache.get_or_generate(&sandbox.root, &item, ThumbSize::Sm);
    assert_eq!(answer.await.expect("thumbnail").1, "image/jpeg");
}
