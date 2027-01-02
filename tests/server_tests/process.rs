use std::io::Read;
use std::process::Command;
use std::time::{Duration, Instant, UNIX_EPOCH};

use diascope::db::media_id;

use crate::server_process::ServerProcess;
use crate::support::{TempDir, write_png};

#[test]
fn a_stop_does_not_wait_for_open_pages_or_downloads() {
    let base = TempDir::new();
    let library = base.path().join("library");
    std::fs::create_dir_all(&library).expect("create library");
    let film = std::fs::File::create(library.join("film.mp4")).expect("create film");
    film.set_len(256 * 1024 * 1024).expect("grow film");

    let mut server = ServerProcess::start(&library, base.path());
    let mut first = [0; 1];
    let mut page = server.open("/api/events");
    page.read_exact(&mut first).expect("open page");
    let mut download = server.open(&format!("/api/original/{}", media_id("film.mp4")));
    download.read_exact(&mut first).expect("running download");

    let pid = server.child.id().to_string();
    let sent = Command::new("kill").args(["-TERM", &pid]).status();
    assert!(sent.expect("run kill").success());

    let limit = Instant::now() + Duration::from_secs(10);
    let status = loop {
        if let Some(status) = server.child.try_wait().expect("wait for diascope") {
            break status;
        }
        assert!(Instant::now() < limit, "diascope is still running");
        std::thread::sleep(Duration::from_millis(10));
    };
    assert!(status.success(), "{status}");
}

#[test]
fn a_library_that_cannot_be_watched_is_still_served() {
    let base = TempDir::new();
    let library = base.path().join("unplugged-drive");
    std::fs::create_dir_all(&library).expect("create library");
    write_png(&library.join("photo.png"), 0);
    drop(ServerProcess::start(&library, base.path()));

    std::fs::rename(&library, base.path().join("elsewhere")).expect("unplug");
    let answer = ServerProcess::start(&library, base.path()).get("/api/status");
    assert!(answer.contains("\"total_photos\":1"), "{answer}");
}

#[test]
fn files_without_a_date_get_the_local_time_of_their_season() {
    let base = TempDir::new();
    let library = base.path().join("library");
    std::fs::create_dir_all(&library).expect("create library");
    let winter = 1_768_516_200;
    let summer = 1_784_154_600;
    for (name, modified) in [("winter.png", winter), ("summer.mp4", summer)] {
        let file = std::fs::File::create(library.join(name)).expect("create file");
        file.set_modified(UNIX_EPOCH + Duration::from_secs(modified))
            .expect("set date");
    }

    let answer = ServerProcess::start(&library, base.path()).get("/api/media");
    for local in [winter + 3600, summer + 2 * 3600] {
        assert!(
            answer.contains(&format!("\"taken_at\":{local},")),
            "{answer}"
        );
    }
}

#[test]
fn sharing_leaves_the_port_of_the_server_alone() {
    let base = TempDir::new();
    let free = std::net::TcpListener::bind("127.0.0.1:0").expect("find a port");
    let port = free.local_addr().expect("address").port();
    drop(free);
    let options = [
        format!("--port={port}"),
        "--share".to_owned(),
        format!("--share-port={port}"),
    ];
    let options = options.each_ref().map(String::as_str);
    let server = ServerProcess::start_with(base.path(), &base.path().join("home"), &options);
    assert!(server.get("/api/status").contains("\"total_photos\":0"));
}

#[test]
fn the_share_link_stays_the_same_after_a_restart() {
    let base = TempDir::new();
    let home = base.path().join("home");
    let settings = home.join("config/diascope/config.json");
    let key = || {
        let _server = ServerProcess::start_with(base.path(), &home, &["--share"]);
        let settings = std::fs::read_to_string(&settings).expect("settings");
        let (_, key) = settings.split_once("\"share_key\": ").expect("key");
        key.to_owned()
    };
    assert_eq!(key(), key());
}

#[test]
fn a_file_or_a_broken_name_is_refused_as_library() {
    use std::os::unix::ffi::OsStrExt;

    let base = TempDir::new();
    let photo = base.path().join("photo.png");
    write_png(&photo, 0);
    let broken = std::ffi::OsStr::from_bytes(b"/broken-\xff");
    for (library, reason) in [
        (photo.as_os_str(), "is not a folder"),
        (broken, "is not valid text"),
    ] {
        let answer = Command::new(env!("CARGO_BIN_EXE_diascope"))
            .args(["--serve", "--host=127.0.0.1", "--port=0", "--dir"])
            .arg(library)
            .env("DIASCOPE_CACHE_DIR", base.path().join("cache"))
            .env("XDG_CONFIG_HOME", base.path().join("config"))
            .env("XDG_DATA_HOME", base.path().join("data"))
            .output()
            .expect("run diascope");
        let message = String::from_utf8_lossy(&answer.stderr);
        assert_eq!(answer.status.code(), Some(1), "{message}");
        assert!(message.contains(reason), "{message}");
    }
}
