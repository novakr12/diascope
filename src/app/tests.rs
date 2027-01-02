use std::ops::{Deref, DerefMut, Range};
use std::sync::atomic::{AtomicUsize, Ordering};

use diascope::db::Db;
use diascope::thumbs::ThumbCache;
use iced::futures::StreamExt;
use iced::keyboard::key::Named;

use super::keys::repeats;
use super::*;

pub struct TestApp {
    app: App,
    folder: PathBuf,
}

impl TestApp {
    pub fn new(size: Size) -> Self {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let number = COUNT.fetch_add(1, Ordering::Relaxed);
        let name = format!("diascope-app-{}-{number}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&folder).unwrap();
        let scanner = Scanner::new(Db::open_in_memory().unwrap(), &folder);
        let thumbs = Arc::new(ThumbCache::new(folder.join("thumbs")));
        let (mut app, _) = App::new(AppState::new(&folder, scanner, thumbs), false);
        app.size = size;
        app.is_scanning = false;
        app.load = Load::Ready;
        Self { app, folder }
    }

    pub fn with_photos(size: Size) -> Self {
        let mut app = Self::new(size);
        app.timeline = Timeline::new(photos(0..5), 900.0, None);
        app
    }

    pub fn viewing(size: Size, index: usize) -> Self {
        let mut app = Self::with_photos(size);
        let _ = app.update(Message::Open(index));
        app
    }
}

impl Deref for TestApp {
    type Target = App;

    fn deref(&self) -> &App {
        &self.app
    }
}

impl DerefMut for TestApp {
    fn deref_mut(&mut self) -> &mut App {
        &mut self.app
    }
}

impl Drop for TestApp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

fn photos(range: Range<u64>) -> Vec<TimelineItem> {
    range
        .map(|index| TimelineItem {
            id: index + 1,
            taken_at: 1_749_771_000 - index as i64 * 60,
            mtime_ns: 1,
            size_bytes: 1,
            width: 400,
            height: 300,
            is_video: index == 2,
            duration_ms: (index == 2).then_some(65_000),
        })
        .collect()
}

pub fn answer(app: &mut App, items: Vec<TimelineItem>) {
    let _ = app.update(Message::TimelineLoaded(app.load_number, Ok(items)));
}

const WINDOW: Size = Size::new(900.0, 700.0);

async fn run_all(app: &mut App, first: Task<Message>) -> usize {
    let (tx, mut messages) = tokio::sync::mpsc::unbounded_channel();
    let mut running = tokio::task::JoinSet::new();
    let mut waiting = vec![first];
    let mut pictures = 0;
    loop {
        for task in waiting.drain(..) {
            let tx = tx.clone();
            let Some(mut actions) = iced_test::runtime::task::into_stream(task) else {
                continue;
            };
            running.spawn(async move {
                while let Some(action) = actions.next().await {
                    if let iced_test::runtime::Action::Output(message) = action {
                        let _ = tx.send(message);
                    }
                }
            });
        }
        if running.join_next().await.is_none() {
            break;
        }
        while let Ok(message) = messages.try_recv() {
            pictures += usize::from(matches!(message, Message::PictureLoaded(..)));
            assert!(pictures < 20, "pictures are loaded again and again");
            waiting.push(app.update(message));
        }
    }
    pictures
}

fn save_photo(app: &App, name: &str, shade: u8, size: (u32, u32)) {
    let photo = image::RgbImage::from_pixel(size.0, size.1, image::Rgb([shade; 3]));
    photo.save(app.library.root_dir.join(name)).unwrap();
}

async fn open_photo(app: &mut App, index: usize) -> usize {
    let open = app.update(Message::Open(index));
    let size = app.update(Message::StageResized(Size::new(900.0, 640.0)));
    run_all(app, Task::batch([open, size])).await
}

async fn scanned(app: &mut App) {
    app.library.scanner.scan_once().await.unwrap();
    let load = app.load_timeline();
    run_all(app, load).await;
}

#[tokio::test]
async fn broken_files_are_tried_once() {
    let mut app = TestApp::new(WINDOW);
    save_photo(&app, "photo.png", 90, (1800, 1200));
    std::fs::write(app.library.root_dir.join("broken.jpg"), "no photo").unwrap();
    std::fs::write(app.library.root_dir.join("clip.mp4"), "no video").unwrap();
    scanned(&mut app).await;
    let mut pictures = 0;
    for index in 0..3 {
        pictures += open_photo(&mut app, index).await;
    }
    assert!((3..=9).contains(&pictures), "{pictures}");

    let photo = |item: &TimelineItem| item.width == 1800;
    let index = app.timeline.items.iter().position(photo).unwrap();
    open_photo(&mut app, index).await;
    std::fs::remove_file(app.library.root_dir.join("photo.png")).unwrap();
    let zoom = app.update(Message::ToggleZoom(Vector::ZERO));
    assert_eq!(run_all(&mut app, zoom).await, 1);
}

#[tokio::test]
async fn edited_photos_are_shown_as_they_are_now() {
    let mut app = TestApp::new(WINDOW);
    save_photo(&app, "a.png", 10, (300, 200));
    save_photo(&app, "b.png", 20, (300, 200));
    scanned(&mut app).await;
    open_photo(&mut app, 0).await;
    let before = [0, 1].map(|index| app.timeline.items[index].id);

    save_photo(&app, "a.png", 110, (200, 300));
    save_photo(&app, "b.png", 120, (200, 300));
    scanned(&mut app).await;
    for id in before {
        let index = app.timeline.position(id).unwrap();
        let from = app.viewer.as_ref().unwrap().index;
        let step = app.update(Message::Step(index as isize - from as isize));
        run_all(&mut app, step).await;
        let (size, shade) = app.viewer.as_ref().unwrap().drawn();
        assert_eq!(size, (200, 300));
        assert!(shade > 100, "{shade}");
    }
}

#[tokio::test]
async fn counts_of_the_last_library_are_ignored() {
    let mut app = TestApp::new(WINDOW);
    let counted = |library, total_photos| {
        let stats = LibraryStats {
            total_photos,
            ..LibraryStats::default()
        };
        Message::Counted(library, Ok((stats, Vec::new())))
    };
    let old = app.library_number;
    let _ = app.update(Message::LibrarySwitched(Ok(())));
    let new = app.library_number;
    let _ = app.update(counted(new, 3));
    let _ = app.update(counted(old, 99_999));
    assert_eq!(app.stats.total_photos, 3);
}

#[tokio::test]
async fn photos_appear_while_the_first_scan_runs() {
    let mut app = TestApp::new(WINDOW);
    let loads = app.load_number;
    let _ = app.update(Message::Scan(ScanEvent::Stored { added: 200 }));
    assert_eq!(app.load_number, loads + 1);
}

#[tokio::test]
async fn one_folder_picker_at_a_time() {
    let mut app = TestApp::new(WINDOW);
    assert_eq!(app.update(Message::PickFolder).units(), 1);
    assert_eq!(app.update(Message::PickFolder).units(), 0);
    let _ = app.update(Message::FolderPicked(None));
    assert_eq!(app.update(Message::PickFolder).units(), 1);
}

#[tokio::test]
async fn dragging_the_window_edge_keeps_the_place() {
    let mut app = TestApp::new(WINDOW);
    let sizes = [(4000, 3000), (3000, 4000), (1920, 1080), (3000, 3000)];
    let mut items = photos(0..6_000);
    for (index, item) in items.iter_mut().enumerate() {
        item.taken_at = 1_749_771_000 - (index / 2_000 * 86_400) as i64 - index as i64;
        (item.width, item.height) = sizes[index * index % 7 % 4];
    }
    let _ = app.update(Message::GridResized(Rectangle::with_size(Size::new(
        2260.0, 1200.0,
    ))));
    answer(&mut app, items);
    let start = app.timeline.row_of(3_000).unwrap().top;
    let _ = app.update(Message::ScrollTo(start));
    for step in (0..200).chain((0..200).rev()) {
        let width = 2260.0 - step as f32 * 2.0;
        let _ = app.update(Message::GridResized(Rectangle::with_size(Size::new(
            width, 1200.0,
        ))));
    }
    assert!((app.scroll - start).abs() < 400.0, "{}", app.scroll - start);
    let last = app.resizes;
    let _ = app.update(Message::ResizeOver(last));
    assert!(app.resized_from.is_none());
}

#[test]
fn only_keys_that_move_or_zoom_repeat() {
    for key in [Named::Enter, Named::Space, Named::F11, Named::Escape] {
        assert!(!repeats(&Key::Named(key)));
    }
    assert!(repeats(&Key::Named(Named::ArrowRight)));
    assert!(repeats(&Key::Character("+".into())));
    assert!(!repeats(&Key::Character("z".into())));
}

#[tokio::test]
async fn changes_during_the_pause_are_loaded_once_after_it() {
    let mut app = TestApp::new(WINDOW);
    let finished = |added| {
        Message::Scan(ScanEvent::Finished {
            added,
            removed: 0,
            stats: LibraryStats::default(),
        })
    };
    let _ = app.update(finished(3));
    let loads = app.load_number;
    for _ in 0..20 {
        let _ = app.update(finished(1));
    }
    assert_eq!(app.load_number, loads);
    let _ = app.update(Message::RefreshPauseOver);
    assert_eq!(app.load_number, loads + 1);
    let _ = app.update(Message::RefreshPauseOver);
    let _ = app.update(finished(0));
    assert_eq!(app.load_number, loads + 1);
}

#[tokio::test]
async fn changes_made_by_another_program_are_loaded() {
    let mut app = TestApp::new(WINDOW);
    let loads = app.load_number;
    let _ = app.update(Message::Scan(ScanEvent::Finished {
        added: usize::MAX,
        removed: usize::MAX,
        stats: LibraryStats::default(),
    }));
    assert_eq!(app.load_number, loads + 1);
}

#[tokio::test]
async fn only_the_newest_answer_is_shown() {
    let mut app = TestApp::new(WINDOW);
    let _ = app.update(Message::SetKind(Some(MediaKind::Photo)));
    let old = app.load_number;
    let _ = app.update(Message::SetKind(Some(MediaKind::Video)));
    answer(&mut app, photos(2..3));
    let _ = app.update(Message::TimelineLoaded(old, Ok(photos(0..5))));
    assert_eq!(app.timeline.items, photos(2..3));
}

#[tokio::test]
async fn answers_about_the_last_folder_are_ignored() {
    let mut app = TestApp::with_photos(WINDOW);
    let (library, load) = (app.library_number, app.load_number);
    let request = Request {
        item: app.timeline.items[0],
        size: (4, 3),
    };
    let _ = app.update(Message::LibrarySwitched(Ok(())));
    let handle = Handle::from_rgba(4, 3, vec![255; 48]);
    let _ = app.update(Message::ThumbnailLoaded(library, request, Some(handle)));
    let _ = app.update(Message::TimelineLoaded(load, Ok(photos(0..5))));
    assert!(app.thumbnails.get(request.item.id).is_none());
    assert!(app.timeline.items.is_empty());
}

#[tokio::test]
async fn the_open_photo_stays_when_others_come_and_go() {
    let mut app = TestApp::viewing(WINDOW, 3);
    answer(&mut app, photos(2..5));
    let viewer = app.viewer.as_ref().unwrap();
    assert_eq!((viewer.index, viewer.item.id), (1, 4));
    answer(&mut app, photos(0..3));
    assert!(app.viewer.is_none());
}

#[tokio::test]
async fn an_edited_photo_is_loaded_again_while_open() {
    let mut app = TestApp::viewing(WINDOW, 0);
    let mut items = photos(0..5);
    items[0].mtime_ns = 2;
    let edited = items[0];
    answer(&mut app, items);
    assert_eq!(app.viewer.as_ref().unwrap().item, edited);
}

#[tokio::test]
async fn the_selection_follows_its_photo() {
    let mut app = TestApp::with_photos(WINDOW);
    app.starts_at_top = false;
    let _ = app.select(4);
    answer(&mut app, photos(1..5));
    assert_eq!(app.selected, Some(3));
    answer(&mut app, photos(1..3));
    assert_eq!(app.selected, None);
}

#[tokio::test]
async fn scrolling_stops_at_both_ends() {
    let mut app = TestApp::new(WINDOW);
    let _ = app.update(Message::GridResized(Rectangle::with_size(Size::new(
        900.0, 600.0,
    ))));
    answer(&mut app, photos(0..200));
    let _ = app.update(Message::ScrollBy(-500.0));
    assert_eq!(app.scroll, 0.0);
    let _ = app.update(Message::ScrollTo(f64::MAX));
    assert_eq!(app.scroll, app.timeline.height - 600.0);
    let _ = app.update(Message::GridResized(Rectangle::with_size(Size::new(
        900.0, 1e6,
    ))));
    assert_eq!(app.scroll, 0.0);
}

#[tokio::test]
async fn the_search_waits_until_typing_stops() {
    let mut app = TestApp::with_photos(WINDOW);
    let _ = app.update(Message::SearchChanged("ze".to_owned()));
    let early = app.search_edits;
    let newest = early + 1;
    let _ = app.update(Message::SearchChanged("  zebra ".to_owned()));
    let _ = app.update(Message::SearchPaused(early));
    assert_eq!(app.query.q, None);
    let _ = app.update(Message::SearchPaused(newest));
    assert_eq!(app.query.q.as_deref(), Some("zebra"));
    let loads = app.load_number;
    let _ = app.update(Message::SearchPaused(newest));
    assert_eq!(app.load_number, loads);
}

#[tokio::test]
async fn stepping_stops_at_the_first_and_last_photo() {
    let mut app = TestApp::viewing(WINDOW, 0);
    let _ = app.update(Message::Step(-1));
    assert_eq!(app.viewer.as_ref().unwrap().index, 0);
    for _ in 0..9 {
        let _ = app.update(Message::Step(1));
    }
    assert_eq!(app.viewer.as_ref().unwrap().index, 4);
    let _ = app.update(Message::Key(Key::Named(Named::Escape), Modifiers::empty()));
    assert!(app.viewer.is_none());
    assert_eq!(app.selected, Some(4));
}

fn flying_app() -> TestApp {
    let mut app = TestApp::with_photos(WINDOW);
    let grid = Rectangle::new(Point::new(14.0, 56.0), Size::new(886.0, 644.0));
    let _ = app.update(Message::GridResized(grid));
    app
}

#[tokio::test]
async fn a_photo_flies_to_the_middle_and_back_to_its_tile() {
    let mut app = flying_app();
    let tile = app.tile_place(2).unwrap();
    let _ = app.update(Message::Open(1));
    let start = Instant::now();
    let _ = app.update(Message::Frame(start));
    assert_eq!(app.flight.as_ref().unwrap().place(tile), tile);
    let _ = app.update(Message::Frame(start + Duration::from_secs(1)));
    assert!(app.flight.is_none() && app.viewer.is_some());

    let middle = app.viewer.as_ref().unwrap().place_on_page().center();
    assert!((middle.x - 450.0).abs() <= 1.0, "{middle:?}");
    let _ = app.update(Message::CloseViewer);
    assert!(app.flight.is_some() && app.viewer.is_none());
    let _ = app.update(Message::Frame(start));
    let _ = app.update(Message::Frame(start + Duration::from_secs(1)));
    assert!(app.flight.is_none());
}

#[tokio::test]
async fn closing_a_photo_on_its_way_turns_it_around_where_it_is() {
    let mut app = flying_app();
    let _ = app.update(Message::Open(0));
    let start = Instant::now();
    let _ = app.update(Message::Frame(start));
    let _ = app.update(Message::Frame(start + Duration::from_millis(60)));
    let tile = app.flying_tile().unwrap();
    let before = app.flight.as_ref().unwrap().place(tile);
    let _ = app.update(Message::CloseViewer);
    let after = app.flight.as_ref().unwrap().place(tile);
    assert!((before.x - after.x).abs() < 0.01 && (before.width - after.width).abs() < 0.01);
}

#[tokio::test]
async fn nothing_flies_to_a_tile_that_is_gone() {
    let mut app = flying_app();
    let _ = app.update(Message::Open(3));
    answer(&mut app, photos(0..2));
    assert!(app.flight.is_none() && app.viewer.is_none());

    let _ = app.update(Message::Open(1));
    let _ = app.update(Message::CloseViewer);
    app.scroll = 1e6;
    let _ = app.update(Message::Frame(Instant::now()));
    assert!(app.flight.is_none());
}

#[tokio::test]
async fn tiles_are_multi_selected_by_click_and_shift_and_escape() {
    let mut app = TestApp::with_photos(WINDOW);
    let _ = app.update(Message::SelectTile(1, false, false));
    assert_eq!(app.multi_selected, HashSet::from([2]));
    assert_eq!(app.multi_anchor, Some(2));

    let _ = app.update(Message::SelectTile(3, false, true));
    assert_eq!(app.multi_selected, HashSet::from([2, 3, 4]));

    let _ = app.update(Message::SelectTile(3, false, false));
    assert_eq!(app.multi_selected, HashSet::from([2, 3]));

    let _ = app.update(Message::Key(Key::Named(Named::Escape), Modifiers::empty()));
    assert!(app.multi_selected.is_empty());
    assert_eq!(app.multi_anchor, None);
}

#[tokio::test]
async fn selected_tiles_keep_their_photos_when_the_grid_changes() {
    let mut app = TestApp::with_photos(WINDOW);
    app.timeline = Timeline::new(photos(1..5), 900.0, None);
    app.starts_at_top = false;
    let _ = app.update(Message::SelectTile(0, false, false));
    let _ = app.update(Message::SelectTile(1, false, false));
    answer(&mut app, photos(0..5));
    assert_eq!(app.multi_selected, HashSet::from([2, 3]));
    let _ = app.update(Message::SelectTile(3, false, true));
    assert_eq!(app.multi_selected, HashSet::from([2, 3, 4]));

    let _ = app.update(Message::SetKind(Some(MediaKind::Video)));
    answer(&mut app, photos(2..3));
    assert_eq!(app.multi_selected, HashSet::from([3]));
    assert_eq!(app.multi_anchor, Some(3));

    let _ = app.update(Message::LibrarySwitched(Ok(())));
    assert!(app.multi_selected.is_empty() && app.multi_anchor.is_none());
}

#[tokio::test]
async fn unstarred_photos_leave_the_favorites_once_that_is_saved() {
    let mut app = TestApp::with_photos(WINDOW);
    app.query.starred_only = true;
    app.starred = HashSet::from([1, 2, 3]);
    let _ = app.update(Message::SelectTile(0, false, false));
    let _ = app.update(Message::SelectTile(1, false, false));
    let loads = app.load_number;
    let save = app.update(Message::StarSelected);
    assert_eq!(app.load_number, loads, "the change is not saved yet");
    run_all(&mut app, save).await;
    assert_eq!(app.load_number, loads + 1);
    assert_eq!(app.starred, HashSet::from([3]));

    let failed = Message::Starred(app.library_number, vec![3], Err("disk full".to_owned()));
    let _ = app.update(failed);
    assert_eq!(app.toast.as_deref(), Some("disk full"));
    assert_eq!(app.starred, HashSet::from([3]));
}

#[tokio::test]
async fn a_new_library_brings_its_own_favorites_and_keeps_the_settings() {
    let mut app = TestApp::with_photos(WINDOW);
    let id = format!("{:016x}", 2);
    app.library.db.set_starred(&[id], true).unwrap();
    app.starred = HashSet::from([1]);
    let _ = app.update(Message::SetMemoryMode(MemoryMode::Low));
    let _ = app.update(Message::Open(0));
    let _ = app.update(Message::ToggleSlideshow);
    let old = app.library_number;

    let switched = app.update(Message::LibrarySwitched(Ok(())));
    assert!(app.starred.is_empty() && !app.slideshow);
    let low = MemoryMode::Low;
    assert_eq!(app.thumbnails.budget(), low.grid_cache_bytes());
    let previews = (low.preview_entries(), low.preview_bytes());
    assert_eq!(app.preview_cache.limits(), previews);
    run_all(&mut app, switched).await;
    assert_eq!(app.starred, HashSet::from([2]));

    let _ = app.update(Message::StarredLoaded(old, HashSet::from([1])));
    let _ = app.update(Message::Starred(old, vec![1], Ok(true)));
    assert_eq!(app.starred, HashSet::from([2]));
}

#[tokio::test]
async fn a_slideshow_ends_when_its_photo_disappears() {
    let mut app = TestApp::viewing(WINDOW, 3);
    let _ = app.update(Message::ToggleSlideshow);
    answer(&mut app, photos(0..3));
    assert!(app.viewer.is_none() && !app.slideshow);
}

#[tokio::test]
async fn a_slideshow_steps_to_the_last_photo_and_stops_there() {
    let mut app = TestApp::viewing(WINDOW, 0);
    let _ = app.update(Message::ToggleSlideshow);
    assert!(app.slideshow);

    for index in 1..5 {
        let _ = app.update(Message::SlideshowTick);
        assert_eq!(app.viewer.as_ref().unwrap().index, index);
        assert!(app.slideshow, "still running at {index}");
    }

    let _ = app.update(Message::SlideshowTick);
    assert!(!app.slideshow, "a slideshow stops after the last photo");
    assert_eq!(app.viewer.as_ref().unwrap().index, 4);

    let _ = app.update(Message::ToggleSlideshow);
    assert!(app.slideshow);
    let _ = app.update(Message::ToggleSlideshow);
    assert!(!app.slideshow);
}

#[tokio::test]
async fn a_pinch_zooms_where_the_pointer_is() {
    let mut app = TestApp::viewing(WINDOW, 0);
    app.scale = 2.0;
    let stage = app.viewer.as_ref().unwrap().stage();
    app.viewer.as_mut().unwrap().resize(stage, 2.0);
    let middle = Point::new(900.0, 2.0 * view::PHOTO_BAR + stage.height);
    let _ = app.update(Message::Pinch(4.0, middle));
    let zoom = app.viewer.as_ref().unwrap().zoom;
    assert_eq!((zoom.scale, zoom.pan), (4.0, Vector::ZERO));
    let _ = app.update(Message::Pinch(1.5, middle + Vector::new(100.0, 0.0)));
    let zoom = app.viewer.as_ref().unwrap().zoom;
    assert!((zoom.pan.x + 25.0).abs() < 0.01, "{zoom:?}");

    let _ = app.update(Message::CloseViewer);
    let scroll = app.scroll;
    let _ = app.update(Message::Pinch(2.0, middle));
    assert!(app.viewer.is_none() && app.scroll == scroll);
}
