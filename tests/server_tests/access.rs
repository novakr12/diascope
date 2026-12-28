use diascope::db::media_id;
use diascope::server::{AppState, build_router, build_shared_router};

use crate::support::{Fixture, PHOTO_REL};

/// The session key the shared listener is started with in these tests.
const SHARE_TOKEN: &str = "0123456789abcdef0123456789abcdef";

/// Builds a router over a given state, with no listener involved.
type Build = fn(AppState) -> axum::Router;

fn shared_router(state: AppState) -> axum::Router {
    build_shared_router(state, SHARE_TOKEN.to_owned())
}

#[tokio::test]
async fn no_page_can_change_anything() {
    let photo = media_id(PHOTO_REL);
    // The shared listener refuses every write outright; the local one simply
    // has no route that takes one.
    let builds: [(Build, &[u16]); 2] = [(build_router, &[404, 405]), (shared_router, &[403])];
    for (build, refused) in builds {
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
                let headers = [("Content-Length", "0"), ("X-Diascope-Token", SHARE_TOKEN)];
                let answer = fixture.send(method, &path, &headers).await;
                let status = answer.status;
                assert!(refused.contains(&status), "{method} {path}: {status}");
            }
        }
    }
}

#[tokio::test]
async fn the_status_tells_nothing_but_what_the_page_shows() {
    let fixture = Fixture::start_with(shared_router).await;
    let answer = fixture
        .get_with("/api/status", &[("X-Diascope-Token", SHARE_TOKEN)])
        .await;
    let status = answer.json();
    let names: Vec<&str> = status
        .as_object()
        .expect("status")
        .keys()
        .map(String::as_str)
        .collect();
    let expected = [
        "root",
        "scanning",
        "shared",
        "total_bytes",
        "total_photos",
        "total_videos",
        "version",
    ];
    assert_eq!(names, expected);
    let root = status["root"].as_str().expect("root");
    assert!(
        !root.contains(['/', '\\']),
        "only the folder name is shared: {root}"
    );
}

#[tokio::test]
async fn foreign_host_names_read_nothing() {
    let photo = media_id(PHOTO_REL);
    let fixture = Fixture::start_with(shared_router).await;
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
    let fixture = Fixture::start_with(shared_router).await;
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
    let fixture = Fixture::start_with(shared_router).await;
    for host in [
        "192.168.1.20:8420",
        "100.101.102.103:8420",
        "photo-pc:8420",
        "photo-pc.tail1234.ts.net:8420",
    ] {
        let answer = fixture
            .get_with(
                "/api/status",
                &[("Host", host), ("X-Diascope-Token", SHARE_TOKEN)],
            )
            .await;
        assert_eq!(answer.status, 200, "{host}");
    }
}

#[tokio::test]
async fn other_web_sites_cannot_start_a_scan() {
    let fixture = Fixture::start_with(shared_router).await;
    for origin in ["https://evil.example", "http://photo-pc:3000", "null", ""] {
        let headers = [("Host", "photo-pc:8420"), ("Origin", origin)];
        let answer = fixture.send("POST", "/api/rescan", &headers).await;
        assert_eq!(answer.status, 403, "from {origin:?}");
    }

    let headers = [
        ("Host", "photo-pc:8420"),
        ("Origin", "http://photo-pc:8420"),
        ("X-Diascope-Token", SHARE_TOKEN),
    ];
    let answer = fixture.send("POST", "/api/rescan", &headers).await;
    assert_eq!(
        answer.status, 403,
        "the page itself: the share is read-only"
    );
}

#[tokio::test]
async fn shared_listener_requires_valid_session_token() {
    let fixture = Fixture::start_with(shared_router).await;

    let unsigned = fixture.get("/api/status").await;
    assert_eq!(unsigned.status, 401, "no token at all");

    let page = fixture.get("/").await;
    assert_eq!(page.status, 401);
    assert!(
        page.header("content-type")
            .is_some_and(|kind| kind.starts_with("text/html"))
    );
    assert_eq!(page.header("cache-control"), Some("no-store"));

    let open = fixture.get("/open").await;
    assert_eq!(open.status, 200, "the page that reads the key after the #");
    assert_eq!(open.header("cache-control"), Some("no-store"));
    assert_eq!(open.header("referrer-policy"), Some("no-referrer"));

    let wrong = fixture
        .get_with("/api/status", &[("X-Diascope-Token", "wrong")])
        .await;
    assert_eq!(wrong.status, 401, "a wrong token");

    let entry = fixture.get(&format!("/?token={SHARE_TOKEN}")).await;
    assert_eq!(entry.status, 303, "the QR code link");
    assert_eq!(entry.header("location"), Some("/"));
    let cookie = entry.header("set-cookie").expect("session cookie");
    assert!(
        cookie.contains(&format!("diascope_share={SHARE_TOKEN}")),
        "{cookie}"
    );
    assert!(cookie.contains("HttpOnly"), "{cookie}");
    assert!(
        cookie.contains("Max-Age="),
        "gone with the browser: {cookie}"
    );

    let via_cookie = fixture
        .get_with(
            "/api/status",
            &[("Cookie", &format!("diascope_share={SHARE_TOKEN}"))],
        )
        .await;
    assert_eq!(via_cookie.status, 200, "the cookie the page was given");

    let via_header = fixture
        .get_with("/api/status", &[("X-Diascope-Token", SHARE_TOKEN)])
        .await;
    assert_eq!(via_header.status, 200, "the token the app was given");
}
