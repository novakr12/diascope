use std::collections::HashSet;
use std::path::Path;

use diascope::db::media_id;
use diascope::thumbs::safe_resolve_original;

use crate::support::{Fixture, PHOTO_REL, TempDir, VIDEO_REL};

#[tokio::test]
async fn index_page_serves_the_embedded_ui() {
    let fixture = Fixture::start().await;

    let response = fixture.get("/").await;
    assert_eq!(response.status, 200);
    let content_type = response.header("content-type").unwrap_or_default();
    assert!(content_type.starts_with("text/html"), "{content_type}");
    let body = String::from_utf8_lossy(&response.body);
    assert!(body.contains("Diascope"), "index page names Diascope");
}

#[tokio::test]
async fn status_reports_library_counters() {
    let fixture = Fixture::start().await;

    let response = fixture.get("/api/status").await;
    assert_eq!(response.status, 200);
    let status = response.json();
    assert_eq!(status["total_photos"].as_u64(), Some(1));
    assert_eq!(status["total_videos"].as_u64(), Some(1));
    assert_eq!(status["scanning"].as_bool(), Some(false));
    let root = status["root"].as_str().unwrap_or_default();
    assert!(root.ends_with("library"), "{root}");
}

#[tokio::test]
async fn folders_report_the_nested_subfolder() {
    let fixture = Fixture::start().await;

    let response = fixture.get("/api/folders").await;
    assert_eq!(response.status, 200);
    let folders = response.json();
    let folders = folders.as_array().expect("folder list");

    let paths: Vec<&str> = folders
        .iter()
        .filter_map(|entry| entry["path"].as_str())
        .collect();
    assert_eq!(paths, vec!["", "Trips", "Trips/2026-12"]);

    let clips = folders
        .iter()
        .find(|entry| entry["path"] == "Trips/2026-12")
        .expect("subfolder entry");
    assert_eq!(clips["name"].as_str(), Some("2026-12"));
    assert_eq!(clips["count"].as_u64(), Some(1));
    assert_eq!(folders[0]["count"].as_u64(), Some(2));
}

#[tokio::test]
async fn media_endpoint_lists_and_filters_items() {
    let fixture = Fixture::start().await;
    let photo_id = media_id(PHOTO_REL);
    let video_id = media_id(VIDEO_REL);

    let page = fixture.get("/api/media").await.json();
    let items = page["items"].as_array().expect("media items");
    assert_eq!(items.len(), 2);
    assert!(items.iter().any(|item| item["id"] == photo_id));
    assert!(items.iter().any(|item| item["id"] == video_id));
    assert_eq!(page["has_more"].as_bool(), Some(false));

    let photos = fixture.get("/api/media?kind=photo").await.json();
    let photo_items = photos["items"].as_array().expect("photo items");
    assert_eq!(photo_items.len(), 1);
    assert_eq!(photo_items[0]["rel_path"].as_str(), Some(PHOTO_REL));

    let videos = fixture.get("/api/media?kind=video").await.json();
    let video_items = videos["items"].as_array().expect("video items");
    assert_eq!(video_items.len(), 1);
    assert_eq!(video_items[0]["rel_path"].as_str(), Some(VIDEO_REL));

    let scoped_url = "/api/media?folder=Trips/2026-12";
    let scoped = fixture.get(scoped_url).await.json();
    let scoped_items = scoped["items"].as_array().expect("scoped items");
    assert_eq!(scoped_items.len(), 1);
    assert_eq!(scoped_items[0]["filename"].as_str(), Some("clip.mp4"));

    let searched = fixture.get("/api/media?q=clip").await.json();
    let hits = searched["items"].as_array().expect("search hits");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0]["rel_path"].as_str(), Some(VIDEO_REL));
}

#[tokio::test]
async fn library_folder_is_only_ever_read() {
    let fixture = Fixture::start().await;
    let before = snapshot(&fixture.root);
    let names: Vec<&str> = before.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names, vec![PHOTO_REL, VIDEO_REL]);

    let photo_id = media_id(PHOTO_REL);
    let video_id = media_id(VIDEO_REL);
    let thumb = format!("/api/thumb/{photo_id}?size=lg");
    let original = format!("/api/original/{video_id}");

    for path in ["/", "/api/status", "/api/folders", "/api/media"] {
        assert_eq!(fixture.get(path).await.status, 200, "{path}");
    }
    assert_eq!(fixture.get(&thumb).await.status, 200);
    assert_eq!(fixture.get(&original).await.status, 200);

    assert_eq!(snapshot(&fixture.root), before, "library stays untouched");
}

#[test]
fn safe_resolve_original_rejects_escapes() {
    let base = TempDir::new();
    let root = base.path().join("library");
    std::fs::create_dir_all(&root).expect("create library");
    std::fs::write(root.join("ok.png"), b"x").expect("write photo");
    std::fs::write(base.path().join("secret.txt"), b"secret").expect("write secret");

    let resolved = safe_resolve_original(&root, "ok.png").expect("ok.png");
    let canon = std::fs::canonicalize(&root).expect("canonical root");
    assert_eq!(resolved, canon.join("ok.png"));

    let escapes = [
        "../secret.txt",
        "/etc/passwd",
        "a/../../secret.txt",
        "ok\0.png",
        "",
    ];
    for bad in escapes {
        assert!(safe_resolve_original(&root, bad).is_err(), "{bad:?}");
    }
}

#[tokio::test]
async fn unknown_paths_and_ids_answer_json_errors() {
    let fixture = Fixture::start().await;

    for path in [
        "/api/nope",
        "/api/media/nope",
        "/api/thumb/nope",
        "/api/original/nope",
    ] {
        let response = fixture.get(path).await;
        assert_eq!(response.status, 404, "{path}");
        let body = response.json();
        assert!(body["error"].is_string(), "{path}: {body}");
    }
}

#[tokio::test]
async fn every_ui_file_is_served_and_revalidates() {
    let fixture = Fixture::start().await;
    let mut visited = HashSet::new();
    let mut pending = vec!["/".to_owned()];

    while let Some(path) = pending.pop() {
        if !visited.insert(path.clone()) {
            continue;
        }
        let response = fixture.get(&path).await;
        assert_eq!(response.status, 200, "{path}");
        assert!(!response.body.is_empty(), "{path}");
        assert!(response.header("content-type").is_some(), "{path}");
        assert_eq!(response.header("cache-control"), Some("no-cache"), "{path}");
        let etag = response.header("etag").expect("etag header").to_owned();

        let conditional = [("If-None-Match", etag.as_str())];
        let cached = fixture.get_with(&path, &conditional).await;
        assert_eq!(cached.status, 304, "{path}");
        assert!(cached.body.is_empty(), "{path}");
        assert_eq!(cached.header("etag"), Some(etag.as_str()), "{path}");

        let body = String::from_utf8_lossy(&response.body);
        let references = if path.ends_with(".js") {
            module_specifiers(&body)
        } else if path == "/" {
            attribute_targets(&body)
        } else {
            Vec::new()
        };
        for reference in references {
            if !is_external(&reference) {
                pending.push(resolve_reference(&path, &reference));
            }
        }
    }

    assert!(visited.len() > 3, "visited only {} files", visited.len());
}

fn attribute_targets(body: &str) -> Vec<String> {
    let mut targets = Vec::new();
    for attribute in ["src=\"", "href=\""] {
        for rest in body.split(attribute).skip(1) {
            if let Some((value, _)) = rest.split_once('"') {
                targets.push(value.to_owned());
            }
        }
    }
    targets
}

fn module_specifiers(body: &str) -> Vec<String> {
    let mut specifiers = Vec::new();
    for (lead, quote) in [("import '", '\''), ("from '", '\''), ("from \"", '"')] {
        for rest in body.split(lead).skip(1) {
            if let Some((value, _)) = rest.split_once(quote) {
                specifiers.push(value.to_owned());
            }
        }
    }
    specifiers
}

fn resolve_reference(current: &str, reference: &str) -> String {
    let directory = current
        .rsplit_once('/')
        .map_or("", |(directory, _)| directory);
    let reference = reference.strip_prefix("./").unwrap_or(reference);
    format!("{directory}/{reference}")
}

fn is_external(reference: &str) -> bool {
    reference.is_empty()
        || reference.starts_with("http")
        || reference.starts_with("data:")
        || reference.starts_with('#')
}

/// Every file of the library: relative path plus its exact bytes.
fn snapshot(root: &Path) -> Vec<(String, Vec<u8>)> {
    let mut files = Vec::new();
    collect_files(root, root, &mut files);
    files.sort();
    files
}

fn collect_files(root: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>)>) {
    let entries = std::fs::read_dir(dir).expect("read library directory");
    for entry in entries {
        let entry = entry.expect("directory entry");
        let path = entry.path();
        if path.is_dir() {
            collect_files(root, &path, out);
        } else {
            let name = path.strip_prefix(root).expect("relative path");
            let name = name.to_string_lossy().replace('\\', "/");
            let bytes = std::fs::read(&path).expect("read file");
            out.push((name, bytes));
        }
    }
}

#[tokio::test]
async fn the_timeline_lists_what_the_pages_list() {
    let fixture = Fixture::start().await;
    for filter in ["", "?kind=photo", "?kind=video", "?folder=Trips", "?q=clip"] {
        let page = fixture.get(&format!("/api/media{filter}")).await.json();
        let expected: Vec<serde_json::Value> = page["items"]
            .as_array()
            .expect("media items")
            .iter()
            .map(|item| {
                let duration = match item["kind"].as_str() {
                    Some("video") => item["duration_ms"].as_i64().unwrap_or(0),
                    _ => -1,
                };
                serde_json::json!([
                    item["id"],
                    item["taken_at"],
                    item["mtime_ns"].as_i64().expect("time")
                        + item["size_bytes"].as_i64().expect("size"),
                    item["width"],
                    item["height"],
                    duration
                ])
            })
            .collect();
        let response = fixture.get(&format!("/api/timeline{filter}")).await;
        assert_eq!(response.json()["items"], serde_json::Value::Array(expected));
    }
}

#[tokio::test]
async fn an_unchanged_timeline_is_not_sent_again() {
    let fixture = Fixture::start().await;
    let first = fixture.get("/api/timeline").await;
    let etag = first.header("etag").expect("etag header").to_owned();
    let again = [("If-None-Match", etag.as_str())];

    let unchanged = fixture.get_with("/api/timeline", &again).await;
    assert_eq!((unchanged.status, unchanged.body.len()), (304, 0));
    let other = fixture.get_with("/api/timeline?kind=photo", &again).await;
    assert_eq!(other.status, 200);
}

#[tokio::test]
async fn error_responses_never_reveal_host_filesystem_paths() {
    let fixture = Fixture::start().await;
    let id = media_id(PHOTO_REL);
    // Remove the file on disk without rescanning so the index still points at it.
    std::fs::remove_file(fixture.root.join(PHOTO_REL)).expect("remove photo");

    let root_text = fixture.root.display().to_string();
    for url in [
        format!("/api/original/{id}"),
        format!("/api/thumb/{id}?size=lg"),
    ] {
        let response = fixture.get(&url).await;
        assert!(
            response.status == 404 || response.status == 500,
            "{url}: {}",
            response.status
        );
        let body = String::from_utf8_lossy(&response.body);
        assert!(
            !body.contains(&root_text),
            "{url} leaked host path in error body: {body}"
        );
    }
}
