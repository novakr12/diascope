use std::time::Duration;

use diascope::db::media_id;
use diascope::scanner::ScanEvent;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::rustls::version::{TLS12, TLS13};

use crate::support::{
    EventReader, Fixture, PHOTO_REL, encrypt, read_response, wait_until, write_png,
};

#[tokio::test]
async fn a_new_page_learns_the_current_state_at_once() {
    let fixture = Fixture::start().await;
    let (name, data) = fixture.open_events().await.next().await.expect("message");
    assert_eq!(name, "scan");
    assert_eq!(data["scanning"], false);
    assert_eq!(data["total_photos"], 1);
    assert_eq!(data["total_videos"], 1);
}

#[tokio::test]
async fn every_page_hears_of_a_change_exactly_once() {
    let fixture = Fixture::start().await;
    let mut pages = Vec::new();
    for _ in 0..5 {
        let mut page = fixture.open_events().await;
        page.next().await.expect("current state");
        pages.push(page);
    }

    write_png(&fixture.root.join("new.png"), 1);
    fixture.scanner.scan_once().await.expect("scan");
    fixture.scanner.scan_once().await.expect("scan");

    for page in &mut pages {
        let mut seen = Vec::new();
        for _ in 0..5 {
            seen.push(page.next().await.expect("message"));
        }
        let names: Vec<&str> = seen.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["scan", "scan", "updated", "scan", "scan"]);
        assert_eq!(seen[0].1["scanning"], true);
        assert_eq!(seen[1].1["scanning"], false);
        assert_eq!(seen[1].1["total_photos"], 2);
        assert_eq!(seen[2].1["added"], 1);
    }
}

#[tokio::test]
async fn thumbnails_of_deleted_files_go_even_when_no_page_is_open() {
    let fixture = Fixture::start().await;
    write_png(&fixture.root.join("gone.png"), 1);
    fixture.scanner.scan_once().await.expect("scan");
    let (kept, gone) = (media_id(PHOTO_REL), media_id("gone.png"));
    for id in [&kept, &gone] {
        let answer = fixture.get(&format!("/api/thumb/{id}")).await;
        assert_eq!(answer.status, 200);
    }
    assert!(fixture.cached_thumbs().contains(&gone));

    std::fs::remove_file(fixture.root.join("gone.png")).expect("delete photo");
    fixture.scanner.scan_once().await.expect("scan");

    wait_until("the thumbnail is deleted", || {
        !fixture.cached_thumbs().contains(&gone)
    })
    .await;
    assert_eq!(fixture.cached_thumbs(), [kept]);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn switching_the_folder_moves_open_pages_to_the_new_one() {
    crate::support::use_private_settings();
    let fixture = Fixture::start().await;
    let other = fixture.base.path().join("other");
    std::fs::create_dir_all(&other).expect("create folder");
    for shade in 0..3 {
        write_png(&other.join(format!("{shade}.png")), shade);
    }
    let mut page = fixture.open_events().await;
    page.next().await.expect("current state");

    fixture
        .state
        .switch_library(other.clone())
        .await
        .expect("switch folder");

    page.next_named("updated").await;
    while page.next_named("scan").await["total_photos"] != 3 {}
    let status = fixture.get("/api/status").await.json();
    assert_eq!(status["total_photos"], 3);
    let settings = diascope::config::load_settings();
    assert_eq!(
        settings.root_dir.as_deref(),
        other.canonicalize().ok().as_deref()
    );

    write_png(&fixture.root.join("late.png"), 1);
    fixture.scanner.scan_once().await.expect("scan old folder");
    write_png(&other.join("late.png"), 1);
    let rescan = fixture.send("POST", "/api/rescan", &[]).await.json();
    assert_eq!(rescan["started"], true);
    let next = page.next_named("scan").await;
    assert_eq!(
        next["total_videos"], 0,
        "a message of the old folder: {next}"
    );
}

#[tokio::test]
async fn a_rescan_finds_new_files_and_never_runs_twice_at_once() {
    let fixture = Fixture::start().await;
    let library = fixture.state.library();
    let mut scans = fixture.scanner.subscribe();
    write_png(&fixture.root.join("new.png"), 1);

    assert!(library.rescan());
    assert!(!library.rescan(), "a second scan at the same time");
    assert!(matches!(scans.recv().await, Ok(ScanEvent::Started)));
    match scans.recv().await {
        Ok(ScanEvent::Finished { added, stats, .. }) => {
            assert_eq!((added, stats.total_photos), (1, 2));
        }
        other => panic!("{other:?}"),
    }
    assert!(library.rescan(), "the first scan is over");
}

#[tokio::test]
async fn stopping_the_share_ends_open_pages_and_downloads() {
    let fixture = Fixture::start().await;
    let film = fixture.root.join("film.mp4");
    let file = std::fs::File::create(&film).expect("create film");
    file.set_len(256 * 1024 * 1024).expect("grow film");
    fixture.scanner.scan_once().await.expect("scan");

    let state = &fixture.state;
    assert_eq!(state.share_port().await, None);
    let session = state.enable_share().await.expect("share");
    assert_eq!(state.enable_share().await, Ok(session.clone()), "restarted");
    assert_eq!(state.share_port().await, Some(session.port));

    let addr = ([127, 0, 0, 1], session.port).into();
    let auth = [("X-Diascope-Token", session.token.as_str())];
    let mut page = EventReader::open_with(addr, &auth).await;
    page.next().await.expect("current state");
    let url = format!("/api/original/{}", media_id("film.mp4"));
    let mut download = crate::support::open_request(addr, "GET", &url, &auth).await;
    download.read_u8().await.expect("first byte");

    let mut impatient = TcpStream::connect(addr).await.expect("connect");
    let two = ["/api/events", "/"].map(|path| {
        format!(
            "GET {path} HTTP/1.1\r\nHost: {addr}\r\nX-Diascope-Token: {}\r\n\r\n",
            session.token
        )
    });
    let sent = impatient.write_all(two.concat().as_bytes()).await;
    sent.expect("send two requests");
    impatient.read_u8().await.expect("first byte");

    tokio::time::timeout(Duration::from_secs(8), state.disable_share())
        .await
        .expect("sharing did not stop");
    assert_eq!(state.share_port().await, None);
    assert!(page.next().await.is_none(), "the page is still connected");
    let mut rest = Vec::new();
    let _ = download.read_to_end(&mut rest).await;
    assert!(rest.len() < 256 * 1024 * 1024, "the download went on");
    assert!(TcpStream::connect(addr).await.is_err());

    let next = state.enable_share().await.expect("share again");
    assert_ne!(next.token, session.token, "old links still work");
    state.disable_share().await;
}

#[tokio::test]
async fn one_port_takes_encrypted_and_plain_connections() {
    let fixture = Fixture::start().await;
    let session = fixture.state.enable_share().await.expect("share");
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], session.port));
    let connect = || async { TcpStream::connect(addr).await.expect("connect") };

    let mut stalled = Vec::new();
    for _ in 0..40 {
        stalled.push(connect().await);
    }
    let token = &session.token;
    let home = format!("GET /?token={token} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
    for version in [&TLS12, &TLS13] {
        let encrypted = encrypt(connect().await, &session.cert, version).await;
        let mut encrypted = encrypted.expect("handshake");
        encrypted.write_all(home.as_bytes()).await.expect("send");
        let answer = read_response(&mut encrypted).await;
        let cookie = answer.header("set-cookie").expect("cookie");
        assert!(cookie.starts_with("__Host-diascope_share="), "{cookie}");
        assert!(cookie.ends_with("; Secure"), "{cookie}");
    }
    let mut plain = connect().await;
    plain.write_all(home.as_bytes()).await.expect("send");
    let answer = read_response(&mut plain).await;
    let cookie = answer.header("set-cookie").expect("cookie");
    assert!(cookie.starts_with("diascope_share="), "{cookie}");

    let other = "0".repeat(32);
    assert!(encrypt(connect().await, &other, &TLS13).await.is_err());

    let path = format!("/api/original/{}", media_id("film.mp4"));
    let film = std::fs::File::create(fixture.root.join("film.mp4")).expect("create film");
    film.set_len(256 * 1024 * 1024).expect("grow film");
    fixture.scanner.scan_once().await.expect("scan");
    let encrypted = encrypt(connect().await, &session.cert, &TLS13).await;
    let mut download = encrypted.expect("handshake");
    let request =
        format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\nX-Diascope-Token: {token}\r\n\r\n");
    download.write_all(request.as_bytes()).await.expect("send");
    download.read_u8().await.expect("first byte");
    tokio::time::timeout(Duration::from_secs(8), fixture.state.disable_share())
        .await
        .expect("sharing did not stop");
    let mut rest = Vec::new();
    let _ = download.read_to_end(&mut rest).await;
    assert!(rest.len() < 256 * 1024 * 1024, "the download went on");

    let next = fixture.state.enable_share().await.expect("share again");
    assert_ne!(next.cert, session.cert);
    fixture.state.disable_share().await;
}
