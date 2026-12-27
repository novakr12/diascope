use std::time::{Duration, SystemTime};

use diascope::db::media_id;

use crate::support::{Fixture, PHOTO_REL, VIDEO_REL, video_payload, write_png};

#[tokio::test]
async fn originals_serve_exact_ranges() {
    let fixture = Fixture::start().await;
    let video_id = media_id(VIDEO_REL);
    let payload = video_payload();
    let url = format!("/api/original/{video_id}");

    let full = fixture.get(&url).await;
    assert_eq!(full.status, 200);
    assert_eq!(full.header("content-type"), Some("video/mp4"));
    assert_eq!(full.header("accept-ranges"), Some("bytes"));
    assert_eq!(full.body.as_slice(), payload.as_slice());

    let ranged = [("Range", "bytes=0-15")];
    let part = fixture.get_with(&url, &ranged).await;
    assert_eq!(part.status, 206);
    let expected_range = format!("bytes 0-15/{}", payload.len());
    assert_eq!(part.header("content-range"), Some(expected_range.as_str()));
    assert_eq!(part.header("content-length"), Some("16"));
    assert_eq!(part.body.as_slice(), &payload[..16]);

    let beyond = [("Range", "bytes=999999-")];
    let rejected = fixture.get_with(&url, &beyond).await;
    assert_eq!(rejected.status, 416);
    let expected_total = format!("bytes */{}", payload.len());
    let content_range = rejected.header("content-range");
    assert_eq!(content_range, Some(expected_total.as_str()));
    assert!(rejected.body.is_empty());
}

#[tokio::test]
async fn versioned_thumbnails_are_cached_for_good() {
    let fixture = Fixture::start().await;
    let photo_id = media_id(PHOTO_REL);
    let url = format!("/api/thumb/{photo_id}?size=sm&v=123");
    let immutable = "private, max-age=31536000, immutable";

    let response = fixture.get(&url).await;
    assert_eq!(response.status, 200);
    assert_eq!(response.header("content-type"), Some("image/jpeg"));
    assert!(response.body.starts_with(&[0xFF, 0xD8, 0xFF]));
    assert_eq!(response.header("cache-control"), Some(immutable));
    let etag = response.header("etag").expect("etag header").to_owned();

    let conditional = [("If-None-Match", etag.as_str())];
    let cached = fixture.get_with(&url, &conditional).await;
    assert_eq!(cached.status, 304);
    assert!(cached.body.is_empty());
    assert_eq!(cached.header("cache-control"), Some(immutable));
    assert_eq!(cached.header("etag"), Some(etag.as_str()));
}

#[tokio::test]
async fn unversioned_thumbnails_are_revalidated_and_follow_edits() {
    let fixture = Fixture::start().await;
    let photo_id = media_id(PHOTO_REL);
    let url = format!("/api/thumb/{photo_id}?size=sm");

    let first = fixture.get(&url).await;
    assert_eq!(first.status, 200);
    assert_eq!(first.header("cache-control"), Some("no-cache"));
    let etag = first.header("etag").expect("etag header").to_owned();

    let conditional = [("If-None-Match", etag.as_str())];
    let cached = fixture.get_with(&url, &conditional).await;
    assert_eq!(cached.status, 304);
    assert!(cached.body.is_empty());
    assert_eq!(cached.header("etag"), Some(etag.as_str()));

    let photo = fixture.root.join(PHOTO_REL);
    write_png(&photo, 200);
    let future = SystemTime::now() + Duration::from_secs(10);
    std::fs::File::options()
        .write(true)
        .open(&photo)
        .expect("open photo")
        .set_modified(future)
        .expect("set mtime");
    fixture.scanner.scan_once().await.expect("rescan library");

    let edited = fixture.get_with(&url, &conditional).await;
    assert_eq!(edited.status, 200);
    let new_etag = edited.header("etag").expect("etag header");
    assert_ne!(new_etag, etag);
    assert_ne!(edited.body, first.body);
}

#[tokio::test]
async fn placeholders_are_never_cached() {
    let fixture = Fixture::start().await;
    let video_id = media_id(VIDEO_REL);
    let url = format!("/api/thumb/{video_id}?size=sm&v=123");

    let response = fixture.get(&url).await;
    assert_eq!(response.status, 200);
    assert_eq!(response.header("content-type"), Some("image/svg+xml"));
    assert_eq!(response.header("cache-control"), Some("no-cache"));
    assert_eq!(response.header("etag"), None);
}

#[tokio::test]
async fn originals_revalidate_and_resume_safely() {
    let fixture = Fixture::start().await;
    let video_id = media_id(VIDEO_REL);
    let payload = video_payload();
    let url = format!("/api/original/{video_id}");

    let full = fixture.get(&url).await;
    assert_eq!(full.status, 200);
    assert_eq!(full.header("cache-control"), Some("private, no-cache"));
    let etag = full.header("etag").expect("etag header").to_owned();

    let conditional = [("If-None-Match", etag.as_str())];
    let cached = fixture.get_with(&url, &conditional).await;
    assert_eq!(cached.status, 304);
    assert!(cached.body.is_empty());

    let resume = [("Range", "bytes=8-15"), ("If-Range", etag.as_str())];
    let part = fixture.get_with(&url, &resume).await;
    assert_eq!(part.status, 206);
    assert_eq!(part.header("content-length"), Some("8"));
    assert_eq!(part.body.as_slice(), &payload[8..16]);

    let stale = [("Range", "bytes=8-15"), ("If-Range", "\"other\"")];
    let whole = fixture.get_with(&url, &stale).await;
    assert_eq!(whole.status, 200);
    assert_eq!(whole.body.as_slice(), payload.as_slice());
}

#[tokio::test]
async fn head_answers_like_get_without_the_body() {
    let fixture = Fixture::start().await;
    let video_id = media_id(VIDEO_REL);
    let url = format!("/api/original/{video_id}");

    let head = fixture.send("HEAD", &url, &[]).await;
    assert_eq!(head.status, 200);
    assert_eq!(head.header("content-length"), Some("64"));
    assert!(head.body.is_empty());

    let ranged = [("Range", "bytes=0-3")];
    let partial = fixture.send("HEAD", &url, &ranged).await;
    assert_eq!(partial.status, 200);
    assert!(partial.body.is_empty());

    let status = fixture.send("HEAD", "/api/status", &[]).await;
    assert_eq!(status.status, 200);
    assert!(status.body.is_empty());
}

#[tokio::test]
async fn odd_and_open_ended_ranges() {
    let fixture = Fixture::start().await;
    let video_id = media_id(VIDEO_REL);
    let payload = video_payload();
    let url = format!("/api/original/{video_id}");
    let tail = &payload[payload.len() - 4..];

    let cases: [(&str, u16, &[u8]); 8] = [
        ("bytes=-4", 206, tail),
        ("bytes=60-", 206, tail),
        ("bytes=60-999", 206, tail),
        ("bytes=5-2", 416, &[]),
        ("bytes=-0", 416, &[]),
        ("items=0-1", 200, &payload),
        ("bytes=abc", 200, &payload),
        ("bytes=0-1,4-5", 206, &payload[..2]),
    ];
    for (range, status, body) in cases {
        let response = fixture.get_with(&url, &[("Range", range)]).await;
        assert_eq!(response.status, status, "{range}");
        assert_eq!(response.body.as_slice(), body, "{range}");
    }
}

#[tokio::test]
async fn downloads_keep_their_real_name() {
    let fixture = Fixture::start().await;
    let name = "ljeto na moru \u{17e}.png";
    write_png(&fixture.root.join(name), 128);
    fixture.scanner.scan_once().await.expect("rescan library");
    let id = media_id(name);

    let download = fixture.get(&format!("/api/original/{id}?download=1")).await;
    assert_eq!(download.status, 200);
    let expected = "attachment; filename=\"ljeto na moru _.png\"; \
                    filename*=UTF-8''ljeto%20na%20moru%20%C5%BE.png";
    assert_eq!(download.header("content-disposition"), Some(expected));

    let inline = fixture.get(&format!("/api/original/{id}")).await;
    assert_eq!(inline.status, 200);
    assert_eq!(inline.header("content-disposition"), None);
}
