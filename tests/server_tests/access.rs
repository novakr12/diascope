use diascope::db::media_id;
use diascope::server::{build_router, build_shared_router};

use crate::support::{Fixture, PHOTO_REL};

#[tokio::test]
async fn no_page_can_change_anything() {
    let photo = media_id(PHOTO_REL);
    for build in [build_router, build_shared_router] {
        let fixture = Fixture::start_with(build).await;
        for path in [
            "/".to_owned(),
            "/api/status".to_owned(),
            "/api/folders".to_owned(),
            "/api/media".to_owned(),
            "/api/events".to_owned(),
            "/api/share".to_owned(),
            "/api/pick-folder".to_owned(),
            format!("/api/media/{photo}"),
            format!("/api/thumb/{photo}"),
            format!("/api/original/{photo}"),
        ] {
            for method in ["POST", "PUT", "PATCH", "DELETE"] {
                let answer = fixture
                    .send(method, &path, &[("Content-Length", "0")])
                    .await;
                let status = answer.status;
                assert!(matches!(status, 404 | 405), "{method} {path}: {status}");
            }
        }
    }
}

#[tokio::test]
async fn the_status_tells_nothing_but_what_the_page_shows() {
    let fixture = Fixture::start_with(build_shared_router).await;
    let status = fixture.get("/api/status").await.json();
    let names: Vec<&str> = status
        .as_object()
        .expect("status")
        .keys()
        .map(String::as_str)
        .collect();
    let expected = [
        "root",
        "scanning",
        "total_bytes",
        "total_photos",
        "total_videos",
        "version",
    ];
    assert_eq!(names, expected);
}

#[tokio::test]
async fn foreign_host_names_read_nothing() {
    let photo = media_id(PHOTO_REL);
    let fixture = Fixture::start_with(build_shared_router).await;
    for path in [
        "/".to_owned(),
        "/api/status".to_owned(),
        "/api/media".to_owned(),
        "/api/events".to_owned(),
        format!("/api/thumb/{photo}"),
        format!("/api/original/{photo}"),
        "/api/nope".to_owned(),
    ] {
        let foreign = [("Host", "evil.example:8420")];
        let answer = fixture.get_with(&path, &foreign).await;
        assert_eq!(answer.status, 403, "{path}");
        assert!(answer.json()["error"].is_string());
    }
}

#[tokio::test]
async fn other_web_sites_can_neither_frame_nor_embed_the_gallery() {
    let fixture = Fixture::start_with(build_shared_router).await;
    let photo = format!("/api/thumb/{}", media_id(PHOTO_REL));
    for path in ["/", &photo, "/api/nope"] {
        let answer = fixture.get(path).await;
        assert_eq!(answer.header("x-frame-options"), Some("DENY"), "{path}");
        let policy = answer.header("cross-origin-resource-policy");
        assert_eq!(policy, Some("same-origin"), "{path}");
    }
}

#[tokio::test]
async fn the_share_answers_to_lan_and_tailscale_names() {
    let fixture = Fixture::start_with(build_shared_router).await;
    for host in [
        "192.168.1.20:8420",
        "100.101.102.103:8420",
        "photo-pc:8420",
        "photo-pc.tail1234.ts.net:8420",
    ] {
        let answer = fixture.get_with("/api/status", &[("Host", host)]).await;
        assert_eq!(answer.status, 200, "{host}");
    }
}

#[tokio::test]
async fn other_web_sites_cannot_start_a_scan() {
    let fixture = Fixture::start_with(build_shared_router).await;
    for origin in ["https://evil.example", "http://photo-pc:3000", "null", ""] {
        let headers = [("Host", "photo-pc:8420"), ("Origin", origin)];
        let answer = fixture.send("POST", "/api/rescan", &headers).await;
        assert_eq!(answer.status, 403, "from {origin:?}");
    }

    let headers = [
        ("Host", "photo-pc:8420"),
        ("Origin", "http://photo-pc:8420"),
    ];
    let answer = fixture.send("POST", "/api/rescan", &headers).await;
    assert_eq!(answer.status, 200, "the page itself");
}
