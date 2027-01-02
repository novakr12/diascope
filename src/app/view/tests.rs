use diascope::db::{FolderEntry, MediaItem, MediaKind, TimelineItem};
use diascope::share::ShareSession;
use diascope::thumbs::ThumbSize;
use iced::keyboard::key::Named;
use iced::keyboard::{Key, Modifiers};
use iced::widget::Id;
use iced::{Event, Size, touch};
use iced_test::Simulator;
use iced_test::simulator::click;

use super::*;
use crate::app::tests::{TestApp, answer};
use crate::app::timeline::Timeline;
use crate::app::{SEARCH_INPUT, ShareLink};

const LARGE: Size = Size::new(1280.0, 820.0);
const SMALL: Size = Size::new(480.0, 400.0);
const LINK: &str = "http://100.64.0.1:8420";

fn ui(app: &App) -> Simulator<'_, Message> {
    Simulator::with_size(iced::Settings::default(), app.size, app.view())
}

fn sent(ui: Simulator<'_, Message>) -> Vec<String> {
    ui.into_messages()
        .map(|message| format!("{message:?}"))
        .collect()
}

fn clicked(app: &App, label: &str) -> Vec<String> {
    let mut ui = ui(app);
    ui.click(label)
        .unwrap_or_else(|err| panic!("{label}: {err}"));
    sent(ui)
}

fn clicked_at(app: &App, x: f32, y: f32) -> Vec<String> {
    let mut ui = ui(app);
    ui.point_at((x, y));
    ui.simulate(click());
    sent(ui)
}

fn tapped_at(app: &App, x: f32, y: f32) -> Vec<String> {
    let mut ui = ui(app);
    let (id, position) = (touch::Finger(1), iced::Point::new(x, y));
    ui.point_at(position);
    ui.simulate([
        Event::Touch(touch::Event::FingerPressed { id, position }),
        Event::Touch(touch::Event::FingerLifted { id, position }),
    ]);
    sent(ui)
}

fn fail(app: &mut App, reason: &str) {
    let item = app.viewer.as_ref().unwrap().item;
    let failed = Err(reason.to_owned());
    let _ = app.update(Message::PictureLoaded(item, ThumbSize::Lg, failed));
}

fn shows(app: &App, text: &str) -> bool {
    ui(app).find(text).is_ok()
}

fn session() -> ShareSession {
    ShareSession {
        port: 8420,
        token: "0123".to_owned(),
        cert: "4567".to_owned(),
    }
}

fn folder(path: &str, name: &str, count: usize) -> FolderEntry {
    FolderEntry {
        path: path.to_owned(),
        name: name.to_owned(),
        count,
    }
}

#[tokio::test]
async fn the_top_bar_works_in_every_window_size() {
    for size in [LARGE, SMALL] {
        let app = TestApp::with_photos(size);
        assert_eq!(clicked(&app, "Photos"), ["SetKind(Some(Photo))"]);
        assert_eq!(clicked(&app, "Videos"), ["SetKind(Some(Video))"]);
        assert_eq!(clicked_at(&app, 29.0, 27.0), ["ToggleSidebar"]);
        assert_eq!(
            clicked_at(&app, size.width - 29.0, 27.0),
            ["ToggleSettingsPanel"]
        );
    }
    let app = TestApp::with_photos(LARGE);
    assert_eq!(clicked_at(&app, LARGE.width - 71.0, 27.0), ["ToggleTheme"]);
    assert_eq!(clicked(&app, "Share"), ["ToggleSharePanel"]);
    assert_eq!(clicked(&app, "Rescan"), ["Rescan"]);
    let mut app = TestApp::with_photos(SMALL);
    assert!(!shows(&app, "Share"));
    assert_eq!(
        clicked_at(&app, SMALL.width - 71.0, 27.0),
        ["ToggleSharePanel"]
    );
    let field = ui(&app).find(Id::new(SEARCH_INPUT)).unwrap().bounds();
    assert!(field.width >= 60.0, "{}", field.width);
    app.settings_open = true;
    assert!(shows(&app, "Rescan"));
}

#[tokio::test]
async fn enter_in_the_search_field_searches_at_once() {
    let mut app = TestApp::with_photos(LARGE);
    app.selected = Some(1);
    let mut ui = ui(&app);
    ui.click(Id::new(SEARCH_INPUT)).unwrap();
    assert_eq!(ui.tap_key(Named::Enter), iced::event::Status::Captured);
    assert_eq!(sent(ui), ["SearchPaused(0)"]);
}

#[tokio::test]
async fn the_second_half_of_a_double_click_does_not_close_the_photo() {
    let mut app = TestApp::viewing(LARGE, 0);
    let _ = app.update(Message::StageResized(Size::new(1280.0, 764.0)));
    let mut ui = ui(&app);
    ui.point_at((100.0, 200.0));
    ui.simulate(click());
    std::thread::sleep(std::time::Duration::from_millis(450));
    ui.simulate(click());
    assert_eq!(sent(ui), ["CloseViewer"]);
}

#[tokio::test]
async fn the_selection_bar_covers_the_photos_behind_it() {
    let mut app = TestApp::new(LARGE);
    let item = TestApp::with_photos(LARGE).timeline.items[0];
    let items = (1..200).map(|id| TimelineItem { id, ..item }).collect();
    app.timeline = Timeline::new(items, 900.0, None);
    let _ = app.update(Message::SelectTile(0, false, false));
    let label = ui(&app).find("1 selected").unwrap().bounds().center();
    assert!(clicked_at(&app, label.x, label.y).is_empty());
    assert!(tapped_at(&app, label.x, label.y).is_empty());
    assert_eq!(clicked(&app, "Star"), ["StarSelected"]);
    let _ = app.update(Message::ClearMultiSelect);
    assert_eq!(clicked_at(&app, label.x, label.y).len(), 1, "a photo");
    assert_eq!(tapped_at(&app, label.x, label.y).len(), 1, "a photo");
}

#[tokio::test]
async fn a_scan_cannot_be_started_twice() {
    let mut app = TestApp::with_photos(LARGE);
    app.is_scanning = true;
    assert!(clicked(&app, "Scanning…").is_empty());
}

#[tokio::test]
async fn the_search_field_takes_text_and_can_be_cleared() {
    for size in [LARGE, SMALL] {
        let mut app = TestApp::with_photos(size);
        let mut typing = ui(&app);
        typing.click(Id::new(SEARCH_INPUT)).unwrap();
        typing.typewrite("a");
        assert!(sent(typing).contains(&"SearchChanged(\"a\")".to_owned()));

        app.search = "sea".to_owned();
        let field = ui(&app).find(Id::new(SEARCH_INPUT)).unwrap().bounds();
        let clear = field.x + field.width - 17.0;
        assert_eq!(clicked_at(&app, clear, field.center_y()), ["ClearSearch"]);
    }
}

#[tokio::test]
async fn folders_are_selected_by_name_and_opened_by_arrow() {
    let mut app = TestApp::with_photos(LARGE);
    app.folders.replace(vec![
        folder("", "/", 5),
        folder("trips", "trips", 5),
        folder("trips/sea", "sea\nside", 3),
        folder("trips/sea/dive", "dive", 1),
    ]);
    assert_eq!(clicked(&app, "Change folder…"), ["PickFolder"]);
    assert_eq!(clicked(&app, "All Media"), ["SelectFolder(None)"]);
    assert_eq!(
        clicked(&app, "sea side"),
        ["SelectFolder(Some(\"trips/sea\"))"]
    );
    assert!(!shows(&app, "dive"));

    let row = ui(&app).find("sea side").unwrap().bounds();
    let arrow = clicked_at(&app, row.x + 2.0 * 14.0 + 14.0, row.center_y());
    assert_eq!(arrow, ["ToggleFolder(\"trips/sea\")"]);
    let _ = app.update(Message::ToggleFolder("trips/sea".to_owned()));
    assert!(shows(&app, "dive"));
}

#[tokio::test]
async fn a_finger_that_scrolls_the_folders_selects_none() {
    let mut app = TestApp::with_photos(LARGE);
    app.folders.replace(vec![folder("a", "a", 1)]);
    for (distance, selected) in [(2.0, 1), (12.0, 0)] {
        let mut ui = ui(&app);
        let start = ui.find("a").unwrap().bounds().center();
        let position = start + iced::Vector::new(0.0, distance);
        let id = touch::Finger(1);
        ui.point_at(start);
        ui.simulate([
            Event::Touch(touch::Event::FingerPressed {
                id,
                position: start,
            }),
            Event::Touch(touch::Event::FingerMoved { id, position }),
            Event::Touch(touch::Event::FingerLifted { id, position }),
        ]);
        assert_eq!(sent(ui).len(), selected);
    }
}

#[tokio::test]
async fn the_sidebar_is_hidden_in_a_small_window_until_it_is_asked_for() {
    let mut app = TestApp::with_photos(SMALL);
    assert!(!shows(&app, "Change folder…"));
    app.sidebar = Some(true);
    assert_eq!(clicked(&app, "Change folder…"), ["PickFolder"]);
}

#[tokio::test]
async fn an_empty_grid_says_why_and_what_to_do() {
    for size in [LARGE, SMALL] {
        let mut app = TestApp::new(size);
        app.sidebar = Some(false);
        assert!(shows(&app, "No photos here yet"));
        assert_eq!(clicked(&app, "Change folder…"), ["PickFolder"]);

        app.is_scanning = true;
        assert!(shows(&app, "Indexing your library…"));
        app.query.kind = Some(MediaKind::Video);
        assert!(shows(&app, "No matches"));
        assert_eq!(clicked(&app, "Clear filters"), ["ClearFilters"]);

        app.load = Load::Loading;
        assert!(shows(&app, "Loading library…"));
        app.load = Load::Failed("the disk is gone".to_owned());
        assert!(shows(&app, "the disk is gone"));
        assert_eq!(clicked(&app, "Try again"), ["Retry"]);
    }
}

#[tokio::test]
async fn the_share_panel_switches_sharing_and_closes_on_a_click_outside() {
    for size in [LARGE, SMALL] {
        let mut app = TestApp::with_photos(size);
        app.share.is_open = true;
        let outside = clicked_at(&app, 20.0, size.height - 20.0);
        assert_eq!(outside, ["ToggleSharePanel"]);
        let blank = clicked_at(&app, size.width - 40.0, 64.0);
        assert!(blank.is_empty(), "{blank:?}");

        let switch = size.width - 51.0;
        assert_eq!(clicked_at(&app, switch, 86.0), ["SetSharing(true)"]);
        app.share.is_busy = true;
        assert!(clicked_at(&app, switch, 86.0).is_empty());

        app.share.session = Some(session());
        let link = "http://ADDRESS:8420/open#token=0123&cert=4567";
        let nothing = "No LAN or Tailscale address was found. Put this computer's address in";
        assert!(shows(&app, &format!("{nothing} {link}")));
    }
}

#[tokio::test]
async fn a_shared_link_can_be_copied() {
    let mut app = TestApp::with_photos(LARGE);
    app.share.is_open = true;
    app.share.session = Some(session());
    app.share.links = vec![ShareLink {
        label: "Tailscale",
        display_url: LINK.to_owned(),
        url: format!("{LINK}/?token=0123"),
        qr: qr_code(LINK),
    }];
    assert!(shows(&app, "Tailscale"));
    assert_eq!(
        clicked(&app, LINK),
        [format!("Copy(\"{LINK}/?token=0123\", \"Link copied\")")]
    );
}

#[tokio::test]
async fn the_viewer_has_a_button_for_everything() {
    for size in [LARGE, SMALL] {
        let app = TestApp::viewing(size, 0);
        let middle = 56.0 + (size.height - 56.0) / 2.0;
        assert!(shows(&app, "1 / 5 · Loading…"));
        assert_eq!(clicked_at(&app, size.width - 34.0, middle), ["Step(1)"]);
        assert_eq!(clicked_at(&app, 34.0, middle), ["Step(-1)"]);
        assert_eq!(tapped_at(&app, 34.0, middle), ["Step(-1)"]);
        let from_the_right = [
            "CloseViewer",
            "ToggleDetails",
            "ShowInFolder",
            "OpenWithSystem",
            "ToggleZoom(Vector { x: 0.0, y: 0.0 })",
        ];
        for (index, message) in from_the_right.into_iter().enumerate() {
            let x = size.width - 27.0 - 38.0 * index as f32;
            assert_eq!(clicked_at(&app, x, 28.0), [message]);
        }
    }
}

#[tokio::test]
async fn a_video_listens_to_the_keys_the_hints_name() {
    let mut app = TestApp::viewing(SMALL, 2);
    let mut press = |key: Key| {
        let _ = app.update(Message::Key(key, Modifiers::empty()));
        let video = app.video.as_mut().unwrap();
        video.set_source("missing.mp4".into());
        (video.is_playing, video.is_muted)
    };
    assert_eq!(press(Key::Character("m".into())), (false, true));
    assert_eq!(press(Key::Named(Named::Space)), (true, true));
    assert_eq!(press(Key::Named(Named::Space)), (false, true));
    assert_eq!(press(Key::Named(Named::Space)), (true, true));
    assert_eq!(press(Key::Named(Named::Enter)), (false, true));
}

#[tokio::test]
async fn a_video_that_disappears_stops() {
    let mut app = TestApp::viewing(SMALL, 2);
    assert!(app.video.is_some());
    answer(&mut app, Vec::new());
    assert!(app.viewer.is_none() && app.video.is_none());
}

#[tokio::test]
async fn a_video_is_opened_in_the_systems_player() {
    let mut app = TestApp::viewing(SMALL, 2);
    fail(&mut app, "no picture");
    assert!(shows(&app, "Play video (Space)"));
    assert!(!shows(&app, "This photo cannot be opened"));
    let hint = ui(&app).find("Play video (Space)").unwrap().bounds();
    assert_eq!(
        clicked_at(&app, hint.center_x(), hint.y - 50.0),
        ["VideoToggle"]
    );
    assert_eq!(
        clicked_at(&app, SMALL.width - 27.0 - 38.0 * 3.0, 28.0),
        ["OpenWithSystem"]
    );
    let zoom = SMALL.width - 27.0 - 38.0 * 4.0;
    assert!(clicked_at(&app, zoom, 28.0).is_empty());
}

#[tokio::test]
async fn a_broken_photo_says_what_is_wrong() {
    let mut app = TestApp::viewing(SMALL, 0);
    fail(&mut app, "not a photo");
    assert!(shows(&app, "This photo cannot be opened"));
    assert!(shows(&app, "not a photo"));
    assert!(shows(&app, "1 / 5"));
}

#[tokio::test]
async fn the_details_list_only_what_is_known() {
    let mut app = TestApp::viewing(LARGE, 0);
    let viewer = app.viewer.as_mut().unwrap();
    viewer.has_details = true;
    viewer.media = Some(MediaItem {
        id: viewer.item.media_id(),
        rel_path: "trips/sea/a\nb.jpg".to_owned(),
        folder: "trips/sea".to_owned(),
        filename: "a\nb.jpg".to_owned(),
        kind: MediaKind::Photo,
        size_bytes: 2048,
        mtime_ns: 1,
        taken_at: viewer.item.taken_at,
        width: 4000,
        height: 3000,
        orientation: 1,
        camera_make: Some("FUJIFILM".to_owned()),
        camera_model: Some("Fujifilm X-T5".to_owned()),
        lens_model: Some(" ".to_owned()),
        focal_length: None,
        aperture: None,
        exposure: None,
        iso: Some(0),
        duration_ms: None,
        blur_hex: None,
    });
    for fact in [
        "a b.jpg",
        "trips/sea/a b.jpg",
        "Fujifilm X-T5",
        "4,000 × 3,000 · 12 MP",
        "2.0 KB",
        "Thursday, June 12, 2025 at 23:30:00",
    ] {
        assert!(shows(&app, fact), "{fact}");
    }
    for label in ["Lens", "Aperture", "ISO", "Duration"] {
        assert!(!shows(&app, label), "{label}");
    }
}

#[test]
fn a_qr_code_has_whole_modules_and_a_white_edge() {
    let Some(Handle::Rgba {
        width,
        height,
        pixels,
        ..
    }) = qr_code("http://192.168.1.20:8420")
    else {
        panic!("there is a QR code");
    };
    assert_eq!((width, height), (198, 198));
    let is_dark = |x: u32, y: u32| pixels[((y * width + x) * 4) as usize] == 0;
    assert!(!(0..width).any(|x| is_dark(x, 23)));
    assert!((24..24 + 7 * 6).all(|x| is_dark(x, 24)));
    assert!(!is_dark(24 + 7 * 6, 24));
}

#[tokio::test]
async fn the_photo_lands_where_the_page_shows_it() {
    let app = TestApp::viewing(LARGE, 0);
    let mut ui = ui(&app);
    let now = std::time::Instant::now();
    ui.simulate([Event::Window(iced::window::Event::RedrawRequested(now))]);
    let stage = Size::new(LARGE.width, LARGE.height - PHOTO_BAR);
    assert_eq!(sent(ui), [format!("StageResized({stage:?})")]);
}
