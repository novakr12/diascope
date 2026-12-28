mod appearance;
mod dialogs;
mod flight;
mod folders;
mod format;
mod glide;
mod grid;
mod icons;
mod motion;
mod pinch;
#[cfg(test)]
mod tests;
mod theme;
mod thumbnails;
mod timeline;
mod video;
mod view;
mod viewer;

use std::collections::HashSet;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use diascope::config::{
    Config, GridDensity, MemoryMode, ThemeChoice, load_settings, update_settings,
};
use diascope::db::{FolderEntry, LibraryStats, MediaItem, MediaKind, MediaQuery, TimelineItem};
use diascope::scanner::{ScanEvent, Scanner};
use diascope::server::{ActiveLibrary, AppState};
use diascope::share::{ShareSession, detect_share_urls};
use diascope::thumbs::{ThumbSize, safe_resolve_original, set_hw_accel_enabled};
use iced::futures::{SinkExt, Stream};
use iced::keyboard::key::Named;
use iced::keyboard::{self, Key, Modifiers};
use iced::widget::image::Handle;
use iced::widget::operation;
use iced::{
    Event, Point, Rectangle, Size, Subscription, Task, Theme, Vector, event, stream, system, window,
};
use tokio::runtime;
use tokio::sync::broadcast::error::RecvError;

use flight::Flight;
use folders::FolderTree;
use theme::Palette;
use thumbnails::{Request, Thumbnails};
use timeline::Timeline;
use video::{VideoEvent, VideoPlayer};
use viewer::{Picture, PreviewCache, Viewer, ZOOM_STEP};

#[cfg(target_os = "linux")]
const APP_ID: &str = "io.github.novakr12.Diascope";
const WINDOW_SIZE: Size = Size::new(1280.0, 820.0);
const NARROW_WINDOW: f32 = 860.0;
const SEARCH_INPUT: &str = "search";
const SEARCH_DELAY: Duration = Duration::from_millis(200);
const REFRESH_PAUSE: Duration = Duration::from_secs(1);
const RESIZE_PAUSE: Duration = Duration::from_millis(150);
const TOAST_TIME: Duration = Duration::from_millis(2600);

#[derive(Debug, Clone)]
pub enum Message {
    Connected,
    Scan(ScanEvent),
    RefreshPauseOver,
    TimelineLoaded(u64, Result<Vec<TimelineItem>, String>),
    Counted(u64, Result<(LibraryStats, Vec<FolderEntry>), String>),
    Retry,
    Rescan,

    GridResized(Rectangle),
    ResizeOver(u64),
    ScrollBy(f32),
    ScrollTo(f64),
    ThumbnailLoaded(u64, Request, Option<Handle>),

    SearchChanged(String),
    SearchPaused(u64),
    ClearSearch,
    SetKind(Option<MediaKind>),
    SelectFolder(Option<String>),
    ToggleFolder(String),
    ClearFilters,

    ToggleSidebar,
    ToggleTheme,
    SystemTheme(iced::theme::Mode),
    PickFolder,
    FolderPicked(Option<PathBuf>),
    LibrarySwitched(Result<(), String>),
    KeyForgotten(bool),

    ToggleSharePanel,
    SetSharing(bool),
    Shared(Result<Option<ShareSession>, String>),
    Copy(String, &'static str),

    ToggleSettingsPanel,
    SetTheme(Option<ThemeChoice>),
    SetGridDensity(GridDensity),
    SetMemoryMode(MemoryMode),
    SetAutoplayVideos(bool),
    SetStartVideosMuted(bool),
    SetHardwareAccel(bool),
    SetWatchFolder(bool),
    SharePortChanged(String),
    ApplySharePort,
    CacheSizeLoaded(u64),
    ClearThumbCache,
    ThumbCacheCleared(u64),

    Open(usize),
    CloseViewer,
    Step(isize),
    StageResized(Size),
    Frame(Instant),
    ZoomBy(f32, Vector),
    Pinch(f32, Point),
    StepZoom(f32),
    ToggleZoom(Vector),
    PanBy(Vector),
    PanEnd,
    ToggleDetails,
    Described(u64, Option<Box<MediaItem>>),
    PictureLoaded(TimelineItem, ThumbSize, Result<Picture, String>),
    VideoToggle,
    VideoLength((u64, u64)),
    VideoScrub(u64),
    VideoSeek,
    VideoMute,
    VideoEvent(VideoEvent),
    OpenWithSystem,
    ShowInFolder,
    Opened(Result<(), String>),
    CopyCurrentImage,
    ImageCopied(Result<(), String>),
    ToggleStarFilter,
    ToggleStar(u64),
    StarToggled(u64, Result<bool, String>),
    StarredLoaded(HashSet<u64>),
    ToggleSlideshow,
    SlideshowTick,
    SelectTile(usize, bool, bool),
    ClearMultiSelect,
    StarSelected,
    CopySelectedPaths,
    SendToDropline(Vec<u64>),
    DroplineSent(Result<usize, String>),

    Key(Key, Modifiers),
    WindowOpened(window::Id, Size),
    WindowResized(Size),
    Rescaled(f32),
    ToastOver(u64),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Load {
    Loading,
    Ready,
    Failed(String),
}

#[derive(Debug, Default)]
pub struct Share {
    pub is_open: bool,
    pub is_busy: bool,
    /// The running listener's port and session key, when Share is on.
    pub session: Option<ShareSession>,
    pub links: Vec<ShareLink>,
}

#[derive(Debug, Clone)]
pub struct ShareLink {
    pub label: &'static str,
    /// Clean address shown to the user: `http://192.168.1.20:8420`.
    pub display_url: String,
    /// Session link with the key, used for the QR code and the Copy button.
    pub url: String,
    pub qr: Option<Handle>,
}

pub struct App {
    served: AppState,
    library: ActiveLibrary,
    library_number: u64,

    window: Option<window::Id>,
    size: Size,
    scale: f32,
    is_fullscreen: bool,
    theme_choice: Option<ThemeChoice>,
    system_theme: iced::theme::Mode,

    stats: LibraryStats,
    is_scanning: bool,
    folders: FolderTree,
    is_refreshing: bool,
    has_news: bool,

    search: String,
    search_edits: u64,
    query: MediaQuery,
    timeline: Timeline,
    load: Load,
    load_number: u64,
    starts_at_top: bool,

    grid: Size,
    grid_at: Point,
    resizes: u64,
    resized_from: Option<(Timeline, f64)>,
    is_resizing: bool,
    scroll: f64,
    thumbnails: Thumbnails,
    selected: Option<usize>,
    multi_selected: HashSet<usize>,
    multi_anchor: Option<usize>,
    starred: HashSet<u64>,
    slideshow: bool,
    dropline_available: bool,
    viewer: Option<Viewer>,
    preview_cache: PreviewCache,
    video: Option<VideoPlayer>,
    flight: Option<Flight>,

    sidebar: Option<bool>,
    is_picking_folder: bool,
    share: Share,
    grid_density: GridDensity,
    memory_mode: MemoryMode,
    autoplay_videos: bool,
    start_videos_muted: bool,
    hardware_accel: bool,
    watch_folder: bool,
    share_port_input: String,
    settings_open: bool,
    cache_bytes: Option<u64>,
    toast: Option<String>,
    toasts: u64,
}

pub async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|err| err.to_string())?
}

fn after(pause: Duration, message: Message) -> Task<Message> {
    Task::perform(tokio::time::sleep(pause), move |()| message.clone())
}

impl App {
    fn new(served: AppState, shares: bool) -> (Self, Task<Message>) {
        let settings = load_settings();
        let mut thumbnails = Thumbnails::default();
        thumbnails.set_budget(settings.memory_mode.grid_cache_bytes());
        let mut preview_cache = PreviewCache::default();
        preview_cache.set_limits(
            settings.memory_mode.preview_entries(),
            settings.memory_mode.preview_bytes(),
        );
        set_hw_accel_enabled(settings.hardware_accel);
        let app = Self {
            library: served.library(),
            served,
            library_number: 0,
            window: None,
            size: WINDOW_SIZE,
            scale: 1.0,
            is_fullscreen: false,
            theme_choice: settings.theme,
            system_theme: iced::theme::Mode::None,
            stats: LibraryStats::default(),
            is_scanning: true,
            folders: FolderTree::default(),
            is_refreshing: false,
            has_news: false,
            search: String::new(),
            search_edits: 0,
            query: MediaQuery::default(),
            timeline: Timeline::default(),
            load: Load::Loading,
            load_number: 0,
            starts_at_top: true,
            grid: Size::ZERO,
            grid_at: Point::ORIGIN,
            resizes: 0,
            resized_from: None,
            is_resizing: false,
            scroll: 0.0,
            thumbnails,
            selected: None,
            multi_selected: HashSet::new(),
            multi_anchor: None,
            starred: HashSet::new(),
            slideshow: false,
            dropline_available: dialogs::dropline_available(),
            viewer: None,
            preview_cache,
            video: None,
            flight: None,
            sidebar: None,
            is_picking_folder: false,
            share: Share::default(),
            grid_density: settings.grid_density,
            memory_mode: settings.memory_mode,
            autoplay_videos: settings.autoplay_videos,
            start_videos_muted: settings.start_videos_muted,
            hardware_accel: settings.hardware_accel,
            watch_folder: settings.watch_folder,
            share_port_input: settings.share_port.to_string(),
            settings_open: false,
            cache_bytes: None,
            toast: None,
            toasts: 0,
        };
        let share = if shares {
            app.share_library(true)
        } else {
            Task::none()
        };
        let theme = if cfg!(target_os = "linux") {
            Task::none()
        } else {
            system::theme().map(Message::SystemTheme)
        };
        let starred = {
            let db = app.library.db.clone();
            Task::perform(blocking(move || db.starred_ids()), |res| {
                Message::StarredLoaded(res.unwrap_or_default())
            })
        };
        (app, Task::batch([share, theme, starred]))
    }

    fn palette(&self) -> Palette {
        let is_light = match self.theme_choice {
            Some(choice) => choice == ThemeChoice::Light,
            None => self.system_theme == iced::theme::Mode::Light,
        };
        if is_light { theme::LIGHT } else { theme::DARK }
    }

    fn theme(&self) -> Theme {
        theme::iced_theme(&self.palette())
    }

    fn title(&self) -> String {
        "Diascope".to_owned()
    }

    fn has_sidebar(&self) -> bool {
        self.sidebar.unwrap_or(self.size.width >= NARROW_WINDOW)
    }

    fn is_filtered(&self) -> bool {
        let MediaQuery {
            folder,
            q,
            kind,
            starred_only,
            ..
        } = &self.query;
        folder.is_some() || q.is_some() || kind.is_some() || *starred_only
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Connected => {
                self.is_scanning = self.library.scanner.is_scanning();
                self.retry_failed();
                self.refresh()
            }
            Message::Scan(ScanEvent::Started) => {
                self.is_scanning = true;
                Task::none()
            }
            Message::Scan(ScanEvent::Stored { .. }) => self.refresh(),
            Message::Scan(ScanEvent::Finished {
                added,
                removed,
                stats,
            }) => {
                self.is_scanning = self.library.scanner.is_scanning();
                self.stats = stats;
                if added == 0 && removed == 0 {
                    Task::none()
                } else {
                    self.refresh()
                }
            }
            Message::RefreshPauseOver => {
                self.is_refreshing = false;
                if std::mem::take(&mut self.has_news) {
                    self.refresh()
                } else {
                    Task::none()
                }
            }
            Message::TimelineLoaded(number, items) => self.timeline_loaded(number, items),
            Message::Counted(library, _) if library != self.library_number => Task::none(),
            Message::Counted(_, Ok((stats, folders))) => {
                self.stats = stats;
                self.folders.replace(folders);
                Task::none()
            }
            Message::Counted(_, Err(err)) => self.notify(err),
            Message::Retry => self.reload(),
            Message::Rescan => {
                self.retry_failed();
                self.is_scanning = true;
                self.library.rescan();
                Task::batch([
                    self.notify("Scanning library…"),
                    self.load_thumbnails(),
                    self.load_pictures(),
                ])
            }

            Message::GridResized(place) => {
                self.grid_at = place.position();
                if place.size() == self.grid {
                    return Task::none();
                }
                self.grid_resized(place.size())
            }
            Message::ResizeOver(number) => {
                if number == self.resizes {
                    self.is_resizing = false;
                    self.resized_from = None;
                }
                self.load_thumbnails()
            }
            Message::ScrollBy(distance) => self.scroll_to(self.scroll + f64::from(distance)),
            Message::ScrollTo(scroll) => self.scroll_to(scroll),
            Message::ThumbnailLoaded(library, request, handle) => {
                if library == self.library_number {
                    self.thumbnails.finish(request, handle);
                }
                self.load_thumbnails()
            }

            Message::SearchChanged(text) => {
                self.search = text;
                self.search_edits += 1;
                after(SEARCH_DELAY, Message::SearchPaused(self.search_edits))
            }
            Message::SearchPaused(number) if number == self.search_edits => self.apply_search(),
            Message::SearchPaused(_) => Task::none(),
            Message::ClearSearch => {
                self.search.clear();
                Task::batch([self.apply_search(), operation::focus(SEARCH_INPUT)])
            }
            Message::SetKind(kind) => {
                self.query.kind = kind;
                self.reload()
            }
            Message::SelectFolder(folder) => {
                self.folders.expand_to(folder.as_deref());
                self.query.folder = folder;
                self.reload()
            }
            Message::ToggleFolder(path) => {
                self.folders.toggle(&path);
                Task::none()
            }
            Message::ClearFilters => {
                self.search.clear();
                self.query = MediaQuery::default();
                self.reload()
            }

            Message::ToggleSidebar => {
                self.sidebar = Some(!self.has_sidebar());
                Task::none()
            }
            Message::ToggleTheme => {
                let choice = if self.palette() == theme::DARK {
                    ThemeChoice::Light
                } else {
                    ThemeChoice::Dark
                };
                self.theme_choice = Some(choice);
                Task::future(update_settings(move |settings| {
                    settings.theme = Some(choice)
                }))
                .discard()
            }
            Message::SystemTheme(mode) => {
                self.system_theme = mode;
                Task::none()
            }
            Message::PickFolder if self.is_picking_folder => Task::none(),
            Message::PickFolder => {
                self.is_picking_folder = true;
                Task::perform(
                    dialogs::pick_folder(self.library.root_dir.clone()),
                    Message::FolderPicked,
                )
            }
            Message::FolderPicked(folder) => {
                self.is_picking_folder = false;
                let Some(folder) = folder else {
                    return Task::none();
                };
                let served = self.served.clone();
                Task::perform(
                    async move { served.switch_library(folder).await },
                    Message::LibrarySwitched,
                )
            }
            Message::LibrarySwitched(Ok(())) => self.library_switched(),
            Message::LibrarySwitched(Err(err)) => self.notify(err),
            Message::KeyForgotten(true) => Task::none(),
            Message::KeyForgotten(false) => self.notify(
                "Sharing is off, but this could not be saved. Old links may work again after a restart",
            ),

            Message::ToggleSharePanel => {
                self.share.is_open = !self.share.is_open;
                if self.share.is_open {
                    self.settings_open = false;
                    let session = self.share.session.as_ref();
                    self.share.links = session.map(share_links).unwrap_or_default();
                }
                Task::none()
            }
            Message::SetSharing(shares) => {
                self.share.is_busy = true;
                let save = update_settings(move |settings| settings.share_lan = shares);
                Task::batch([self.share_library(shares), Task::future(save).discard()])
            }
            Message::Shared(result) => self.shared(result),
            Message::Copy(text, note) => {
                Task::batch([iced::clipboard::write(text), self.notify(note)])
            }

            Message::ToggleSettingsPanel => {
                self.settings_open = !self.settings_open;
                if !self.settings_open {
                    return Task::none();
                }
                self.share.is_open = false;
                self.cache_bytes = None;
                let thumbs = Arc::clone(&self.library.thumbs);
                Task::perform(blocking(move || Ok(thumbs.disk_usage())), |res| {
                    Message::CacheSizeLoaded(res.unwrap_or(0))
                })
            }
            Message::SetTheme(choice) => {
                self.theme_choice = choice;
                Task::future(update_settings(move |settings| settings.theme = choice)).discard()
            }
            Message::SetGridDensity(density) => {
                self.grid_density = density;
                (self.timeline, self.scroll) = self.timeline.rescaled(
                    self.timeline_width(),
                    self.scroll,
                    density.scale(),
                );
                self.scroll = self.scroll.clamp(0.0, self.lowest_scroll());
                Task::batch([
                    self.load_thumbnails(),
                    Task::future(update_settings(move |settings| {
                        settings.grid_density = density;
                    }))
                    .discard(),
                ])
            }
            Message::SetMemoryMode(mode) => {
                self.memory_mode = mode;
                self.thumbnails.set_budget(mode.grid_cache_bytes());
                self.preview_cache
                    .set_limits(mode.preview_entries(), mode.preview_bytes());
                Task::future(update_settings(move |settings| settings.memory_mode = mode)).discard()
            }
            Message::SetAutoplayVideos(on) => {
                self.autoplay_videos = on;
                Task::future(update_settings(move |settings| {
                    settings.autoplay_videos = on;
                }))
                .discard()
            }
            Message::SetStartVideosMuted(on) => {
                self.start_videos_muted = on;
                Task::future(update_settings(move |settings| {
                    settings.start_videos_muted = on;
                }))
                .discard()
            }
            Message::SetHardwareAccel(on) => {
                self.hardware_accel = on;
                set_hw_accel_enabled(on);
                Task::future(update_settings(move |settings| {
                    settings.hardware_accel = on;
                }))
                .discard()
            }
            Message::SetWatchFolder(on) => {
                self.watch_folder = on;
                self.served.set_watch(on);
                Task::future(update_settings(move |settings| {
                    settings.watch_folder = on;
                }))
                .discard()
            }
            Message::SharePortChanged(text) => {
                self.share_port_input = text.chars().filter(char::is_ascii_digit).take(5).collect();
                Task::none()
            }
            Message::ApplySharePort => {
                let port = self
                    .share_port_input
                    .parse::<u16>()
                    .ok()
                    .filter(|port| *port >= 1);
                let Some(port) = port else {
                    return self.notify("Enter a port between 1 and 65535");
                };
                self.share_port_input = port.to_string();
                self.served.set_share_port(port);
                let save =
                    Task::future(update_settings(move |settings| settings.share_port = port))
                        .discard();
                let note = if self.share.session.is_some() {
                    "Share port saved — turn Share off and on to apply"
                } else {
                    "Share port saved"
                };
                Task::batch([save, self.notify(note)])
            }
            Message::CacheSizeLoaded(bytes) => {
                self.cache_bytes = Some(bytes);
                Task::none()
            }
            Message::ClearThumbCache => {
                self.thumbnails.clear_ready();
                self.preview_cache.clear();
                let thumbs = Arc::clone(&self.library.thumbs);
                Task::perform(blocking(move || Ok(thumbs.clear_disk_cache())), |res| {
                    Message::ThumbCacheCleared(res.unwrap_or(0))
                })
            }
            Message::ThumbCacheCleared(freed) => {
                self.cache_bytes = Some(0);
                Task::batch([
                    self.notify(format!(
                        "Cleared {} of cached thumbnails",
                        format::bytes(freed)
                    )),
                    self.load_thumbnails(),
                ])
            }

            Message::Open(index) => self.open(index),
            Message::CloseViewer => self.close_viewer(),
            Message::Step(distance) => {
                let next = self
                    .viewer
                    .as_ref()
                    .and_then(|viewer| viewer.index.checked_add_signed(distance));
                match next.and_then(|index| Some((index, *self.timeline.items.get(index)?))) {
                    Some((index, item)) => {
                        if let Some(viewer) = &mut self.viewer {
                            viewer.slide_to(index, item);
                        }
                        self.reset_video(Some(item));
                        Task::batch([self.describe(item), self.load_pictures()])
                    }
                    None => Task::none(),
                }
            }
            Message::StageResized(size) => {
                if let Some(viewer) = &mut self.viewer {
                    viewer.resize(size, self.scale);
                }
                let video = self.with_video(|video, v_size| video.resize_paused(v_size));
                Task::batch([self.load_pictures(), video])
            }
            Message::Frame(now) => {
                if let Some(viewer) = &mut self.viewer {
                    viewer.tick(now);
                }
                if let Some(flight) = &mut self.flight {
                    flight.tick(now);
                }
                let has_tile = self.flying_tile().is_some();
                self.flight.take_if(|flight| flight.is_over() || !has_tile);
                Task::none()
            }
            Message::StepZoom(factor) => {
                self.zoom(|viewer| viewer.zoom_smoothly(factor, Vector::ZERO))
            }
            Message::Pinch(..) if self.flight.is_some() => Task::none(),
            Message::Pinch(factor, at) => {
                let scale = 1.0 / self.scale;
                let at = Vector::new(at.x * scale, at.y * scale - view::PHOTO_BAR);
                self.zoom(|viewer| {
                    let stage = viewer.stage();
                    let middle = Vector::new(stage.width / 2.0, stage.height / 2.0);
                    viewer.zoom_to(viewer.zoom.scale * factor, at - middle);
                })
            }
            Message::ZoomBy(factor, at) => self.zoom(|viewer| {
                viewer.zoom_to(viewer.zoom.scale * factor, at);
            }),
            Message::ToggleZoom(at) => self.zoom(|viewer| viewer.toggle_zoom(at)),
            Message::PanBy(distance) => {
                if let Some(viewer) = &mut self.viewer {
                    viewer.pan_by(distance);
                }
                Task::none()
            }
            Message::PanEnd => {
                if let Some(viewer) = &mut self.viewer {
                    viewer.end_pan();
                }
                Task::none()
            }
            Message::ToggleDetails => {
                if let Some(viewer) = &mut self.viewer {
                    viewer.has_details = !viewer.has_details;
                }
                Task::none()
            }
            Message::Described(id, media) => {
                if let Some(viewer) = self.viewer.as_mut().filter(|viewer| viewer.item.id == id) {
                    viewer.media = media.map(|media| *media);
                }
                let media = self
                    .viewer
                    .as_ref()
                    .and_then(|viewer| viewer.media.as_ref())
                    .filter(|media| media.kind == MediaKind::Video);
                let video_size = self.viewer.as_ref().map_or((0, 0), Viewer::video_size);
                if let Some(media) = media
                    && let Some(video) = self.video.as_mut().filter(|video| video.media_id == id)
                {
                    match safe_resolve_original(&self.library.root_dir, &media.rel_path) {
                        Ok(path) => {
                            video.set_source(path);
                            let play = if self.autoplay_videos && !video.is_on() {
                                video.toggle_play(video_size)
                            } else {
                                video.take_pending_play()
                            };
                            return Task::batch([
                                video.find_length().map(Message::VideoLength),
                                play.map(Message::VideoEvent),
                            ]);
                        }
                        Err(err) => video.error = Some(err),
                    }
                }
                Task::none()
            }
            Message::PictureLoaded(item, size, picture) => {
                if let Some(viewer) = &mut self.viewer {
                    viewer.loaded(item, size, picture);
                }
                self.load_pictures()
            }
            Message::VideoToggle => self.with_video(VideoPlayer::toggle_play),
            Message::VideoLength((id, length)) => {
                let video = self.video.as_mut();
                if let Some(video) = video.filter(|video| video.media_id == id) {
                    video.duration_ms = length;
                }
                Task::none()
            }
            Message::VideoScrub(position) => self.with_video(|video, _| {
                video.scrub_to(position);
                Task::none()
            }),
            Message::VideoSeek => self.with_video(VideoPlayer::end_scrub),
            Message::VideoMute => self.with_video(VideoPlayer::toggle_mute),
            Message::VideoEvent(event) => {
                let notify = matches!(event, VideoEvent::SoundUnavailable(_));
                let shown = self.with_video(|video, size| {
                    video.handle_event(event);
                    video.fit_to(size)
                });
                if notify {
                    Task::batch([self.notify("Install ffplay for video sound"), shown])
                } else {
                    shown
                }
            }
            Message::OpenWithSystem => {
                if let Some(video) = &mut self.video {
                    video.stop();
                }
                self.with_original(dialogs::open)
            }
            Message::ShowInFolder => self.with_original(dialogs::show_in_folder),
            Message::Opened(Ok(())) => Task::none(),
            Message::Opened(Err(err)) => self.notify(err),
            Message::CopyCurrentImage => {
                let Some(media) = self
                    .viewer
                    .as_ref()
                    .and_then(|viewer| viewer.media.as_ref())
                else {
                    return Task::none();
                };
                if media.kind == MediaKind::Video {
                    return self.notify("Cannot copy a video to the clipboard");
                }
                let (root, rel_path) = (self.library.root_dir.clone(), media.rel_path.clone());
                let work = blocking(move || {
                    dialogs::copy_image_to_clipboard(safe_resolve_original(&root, &rel_path)?)
                });
                Task::perform(work, Message::ImageCopied)
            }
            Message::ImageCopied(Ok(())) => self.notify("Image copied to clipboard"),
            Message::ImageCopied(Err(err)) => self.notify(err),
            Message::ToggleStarFilter => {
                self.query.starred_only = !self.query.starred_only;
                self.multi_selected.clear();
                self.reload()
            }
            Message::ToggleStar(id) => {
                let db = self.library.db.clone();
                let media_id = format!("{id:016x}");
                Task::perform(
                    blocking(move || db.toggle_star(&media_id)),
                    move |res| Message::StarToggled(id, res),
                )
            }
            Message::StarToggled(id, Ok(is_starred)) => {
                if is_starred {
                    self.starred.insert(id);
                } else {
                    self.starred.remove(&id);
                }
                let msg = if is_starred {
                    "Added to Favorites"
                } else {
                    "Removed from Favorites"
                };
                let reload = if self.query.starred_only && !is_starred {
                    self.reload()
                } else {
                    Task::none()
                };
                Task::batch([self.notify(msg), reload])
            }
            Message::StarToggled(_, Err(err)) => self.notify(err),
            Message::StarredLoaded(ids) => {
                self.starred = ids;
                Task::none()
            }
            Message::ToggleSlideshow => {
                if self.viewer.is_some() {
                    self.slideshow = !self.slideshow;
                    let msg = if self.slideshow {
                        "Slideshow started (S to pause)"
                    } else {
                        "Slideshow paused"
                    };
                    self.notify(msg)
                } else {
                    Task::none()
                }
            }
            Message::SlideshowTick => {
                if !self.slideshow {
                    return Task::none();
                }
                let Some(viewer) = &self.viewer else {
                    self.slideshow = false;
                    return Task::none();
                };
                if viewer.index + 1 < self.timeline.items.len() {
                    self.update(Message::Step(1))
                } else {
                    self.slideshow = false;
                    self.notify("Slideshow finished")
                }
            }
            Message::SelectTile(index, _ctrl, shift) => {
                if shift {
                    if let Some(anchor) = self.multi_anchor {
                        let (lo, hi) = if anchor <= index {
                            (anchor, index)
                        } else {
                            (index, anchor)
                        };
                        for i in lo..=hi {
                            if i < self.timeline.items.len() {
                                self.multi_selected.insert(i);
                            }
                        }
                    } else {
                        self.multi_selected.insert(index);
                        self.multi_anchor = Some(index);
                    }
                } else if !self.multi_selected.remove(&index) {
                    self.multi_selected.insert(index);
                    self.multi_anchor = Some(index);
                }
                Task::none()
            }
            Message::ClearMultiSelect => {
                self.multi_selected.clear();
                self.multi_anchor = None;
                Task::none()
            }
            Message::StarSelected => {
                let ids: Vec<u64> = self
                    .multi_selected
                    .iter()
                    .filter_map(|&idx| self.timeline.items.get(idx).map(|i| i.id))
                    .collect();
                if ids.is_empty() {
                    return Task::none();
                }
                let all_starred = ids.iter().all(|id| self.starred.contains(id));
                let target = !all_starred;
                for &id in &ids {
                    if target {
                        self.starred.insert(id);
                    } else {
                        self.starred.remove(&id);
                    }
                }
                let db = self.library.db.clone();
                let hex_ids: Vec<String> = ids.iter().map(|id| format!("{id:016x}")).collect();
                let count = ids.len();
                self.multi_selected.clear();
                self.multi_anchor = None;
                let save = Task::future(blocking(move || db.set_starred(&hex_ids, target))).discard();
                let msg = if target {
                    format!("Starred {count} items")
                } else {
                    format!("Unstarred {count} items")
                };
                let reload = if self.query.starred_only && !target {
                    self.reload()
                } else {
                    Task::none()
                };
                Task::batch([save, self.notify(msg), reload])
            }
            Message::CopySelectedPaths => {
                let ids: Vec<String> = self
                    .multi_selected
                    .iter()
                    .filter_map(|&idx| self.timeline.items.get(idx).map(TimelineItem::media_id))
                    .collect();
                if ids.is_empty() {
                    return Task::none();
                }
                let db = self.library.db.clone();
                let root = self.library.root_dir.clone();
                self.multi_selected.clear();
                self.multi_anchor = None;
                Task::perform(
                    blocking(move || {
                        let mut paths = Vec::new();
                        for id in ids {
                            if let Some(item) = db.get_by_id(&id)?
                                && let Ok(path) = safe_resolve_original(&root, &item.rel_path)
                            {
                                paths.push(path.to_string_lossy().into_owned());
                            }
                        }
                        Ok(paths.join("\n"))
                    }),
                    |res| match res {
                        Ok(joined) if !joined.is_empty() => {
                            Message::Copy(joined, "Copied paths to clipboard")
                        }
                        _ => Message::Opened(Err("Could not resolve selected paths".to_owned())),
                    },
                )
            }
            Message::SendToDropline(ids) => {
                if ids.is_empty() {
                    return Task::none();
                }
                let db = self.library.db.clone();
                let root = self.library.root_dir.clone();
                let hex_ids: Vec<String> = ids.into_iter().map(|id| format!("{id:016x}")).collect();
                Task::perform(
                    blocking(move || {
                        let mut paths = Vec::new();
                        for id in hex_ids {
                            if let Some(item) = db.get_by_id(&id)? {
                                paths.push(safe_resolve_original(&root, &item.rel_path)?);
                            }
                        }
                        let count = paths.len();
                        dialogs::send_via_dropline(paths)?;
                        Ok(count)
                    }),
                    Message::DroplineSent,
                )
            }
            Message::DroplineSent(Ok(count)) => {
                let label = if count == 1 {
                    "Sent 1 item to Dropline".to_owned()
                } else {
                    format!("Sent {count} items to Dropline")
                };
                self.notify(label)
            }
            Message::DroplineSent(Err(err)) => self.notify(err),

            Message::Key(key, modifiers) => self.key_pressed(&key, modifiers),
            Message::WindowOpened(id, size) => {
                self.window = Some(id);
                self.size = size;
                let pinches = window::run(id, pinch::listen).then(|pinches| match pinches {
                    Some(pinches) => Task::run(pinches, |(factor, at)| Message::Pinch(factor, at)),
                    None => Task::none(),
                });
                Task::batch([window::scale_factor(id).map(Message::Rescaled), pinches])
            }
            Message::WindowResized(size) => {
                self.size = size;
                Task::none()
            }
            Message::Rescaled(scale) => {
                self.scale = scale;
                if let Some(viewer) = &mut self.viewer {
                    viewer.resize(viewer.stage(), scale);
                }
                Task::batch([self.load_thumbnails(), self.load_pictures()])
            }
            Message::ToastOver(number) => {
                if number == self.toasts {
                    self.toast = None;
                }
                Task::none()
            }
        }
    }

    fn notify(&mut self, text: impl Into<String>) -> Task<Message> {
        self.toast = Some(text.into());
        self.toasts += 1;
        after(TOAST_TIME, Message::ToastOver(self.toasts))
    }

    fn retry_failed(&mut self) {
        self.thumbnails.retry_failed();
        if let Some(viewer) = &mut self.viewer {
            viewer.retry_failed();
        }
    }

    fn refresh(&mut self) -> Task<Message> {
        if self.is_refreshing {
            self.has_news = true;
            return Task::none();
        }
        self.is_refreshing = true;
        let (db, library) = (self.library.db.clone(), self.library_number);
        let count = blocking(move || Ok((db.stats()?, db.list_folders()?)));
        Task::batch([
            self.load_timeline(),
            Task::perform(count, move |counted| Message::Counted(library, counted)),
            after(REFRESH_PAUSE, Message::RefreshPauseOver),
        ])
    }

    fn reload(&mut self) -> Task<Message> {
        self.starts_at_top = true;
        self.load_timeline()
    }

    fn load_timeline(&mut self) -> Task<Message> {
        self.load_number += 1;
        let number = self.load_number;
        let (db, query) = (self.library.db.clone(), self.query.clone());
        Task::perform(blocking(move || db.timeline(&query)), move |items| {
            Message::TimelineLoaded(number, items)
        })
    }

    fn timeline_loaded(
        &mut self,
        number: u64,
        items: Result<Vec<TimelineItem>, String>,
    ) -> Task<Message> {
        if number != self.load_number {
            return Task::none();
        }
        let items = match items {
            Ok(items) => items,
            Err(err) => {
                self.load = Load::Failed(err);
                return Task::none();
            }
        };
        self.load = Load::Ready;
        self.resized_from = None;
        let selected = self.selected.map(|index| self.timeline.items[index].id);
        if std::mem::take(&mut self.starts_at_top) {
            self.timeline = Timeline::with_scale(
                items,
                self.timeline_width(),
                None,
                self.grid_density.scale(),
            );
            self.scroll = 0.0;
            self.selected = None;
        } else {
            self.replace_timeline(items);
            self.selected = selected.and_then(|id| self.timeline.position(id));
        }
        let viewer = self.sync_viewer();
        Task::batch([self.load_thumbnails(), viewer])
    }

    fn timeline_width(&self) -> f32 {
        (self.grid.width - grid::SCROLLBAR_WIDTH).max(1.0)
    }

    fn replace_timeline(&mut self, items: Vec<TimelineItem>) {
        let (timeline, scroll) = self
            .timeline
            .replaced(items, self.timeline_width(), self.scroll);
        self.timeline = timeline;
        self.scroll = scroll.clamp(0.0, self.lowest_scroll());
    }

    fn lowest_scroll(&self) -> f64 {
        (self.timeline.height - f64::from(self.grid.height)).max(0.0)
    }

    fn grid_resized(&mut self, size: Size) -> Task<Message> {
        let is_first = self.grid == Size::ZERO;
        let has_new_width = size.width != self.grid.width;
        self.grid = size;
        if has_new_width {
            let before = self.resized_from.take();
            let (timeline, scroll) =
                before.unwrap_or_else(|| (std::mem::take(&mut self.timeline), self.scroll));
            (self.timeline, self.scroll) =
                timeline.replaced(timeline.items.clone(), self.timeline_width(), scroll);
            self.resized_from = Some((timeline, scroll));
        }
        self.scroll = self.scroll.clamp(0.0, self.lowest_scroll());
        self.resizes += 1;
        self.is_resizing = !is_first;
        Task::batch([
            self.load_thumbnails(),
            after(RESIZE_PAUSE, Message::ResizeOver(self.resizes)),
        ])
    }

    fn scroll_to(&mut self, scroll: f64) -> Task<Message> {
        self.resized_from = None;
        self.scroll = scroll.clamp(0.0, self.lowest_scroll());
        self.load_thumbnails()
    }

    fn load_thumbnails(&mut self) -> Task<Message> {
        if self.viewer.is_some() {
            return Task::none();
        }
        let height = f64::from(self.grid.height);
        let range = (self.scroll - height * 0.5, self.scroll + height * 1.5);
        let requests = self
            .thumbnails
            .next(&self.timeline, range, self.scale, self.is_resizing);
        let number = self.library_number;
        Task::batch(requests.into_iter().map(|request| {
            let library = self.library.clone();
            let (task, handle) = Task::perform(thumbnails::load(library, request), move |handle| {
                Message::ThumbnailLoaded(number, request, handle.ok())
            })
            .abortable();
            self.thumbnails.started(request.item.id, handle);
            task
        }))
    }

    fn apply_search(&mut self) -> Task<Message> {
        let text = self.search.trim();
        let text = (!text.is_empty()).then(|| text.to_owned());
        if text == self.query.q {
            return Task::none();
        }
        self.query.q = text;
        self.reload()
    }

    fn library_switched(&mut self) -> Task<Message> {
        self.library = self.served.library();
        self.library_number += 1;
        self.load_number += 1;
        self.search.clear();
        self.query = MediaQuery::default();
        self.timeline = Timeline::default();
        self.resized_from = None;
        self.thumbnails = Thumbnails::default();
        self.folders = FolderTree::default();
        self.stats = LibraryStats::default();
        self.load = Load::Loading;
        self.starts_at_top = true;
        self.is_refreshing = false;
        self.selected = None;
        self.viewer = None;
        self.preview_cache.clear();
        self.reset_video(None);
        self.flight = None;
        self.scroll = 0.0;
        let name = self.library_name();
        self.notify(format!("Opened {name}"))
    }

    fn library_name(&self) -> String {
        let root = &self.library.root_dir;
        root.file_name().map_or_else(
            || root.display().to_string(),
            |name| name.to_string_lossy().into_owned(),
        )
    }

    fn share_library(&self, shares: bool) -> Task<Message> {
        let served = self.served.clone();
        let work = async move {
            if shares {
                served.enable_share().await.map(Some)
            } else {
                served.disable_share().await;
                Ok(None)
            }
        };
        Task::perform(work, Message::Shared)
    }

    fn shared(&mut self, result: Result<Option<ShareSession>, String>) -> Task<Message> {
        self.share.is_busy = false;
        match result {
            Ok(session) => {
                self.share.links = session.as_ref().map(share_links).unwrap_or_default();
                self.share.session = session;
                let key = self.served.share_key();
                let is_off = key.is_none();
                let save = update_settings(move |settings| settings.share_key = key);
                if is_off {
                    Task::perform(save, Message::KeyForgotten)
                } else {
                    Task::future(save).discard()
                }
            }
            Err(err) => self.notify(format!("Cannot share: {err}")),
        }
    }

    fn open(&mut self, index: usize) -> Task<Message> {
        let Some(&item) = self.timeline.items.get(index) else {
            return Task::none();
        };
        self.share.is_open = false;
        self.settings_open = false;
        self.thumbnails.cancel_loading();
        let mut viewer = Viewer::with_previews(
            index,
            item,
            self.scale,
            std::mem::take(&mut self.preview_cache),
        );
        let bar = Vector::new(0.0, view::PHOTO_BAR);
        viewer.resize(
            Size::new(self.size.width, self.size.height - bar.y),
            self.scale,
        );
        let photo = viewer.place_on_page() + bar;
        let thumbnail = self
            .thumbnails
            .get(item.id)
            .map(|thumbnail| thumbnail.handle.clone());
        self.flight = self
            .tile_place(item.id)
            .map(|_| Flight::opening(item.id, photo, thumbnail));
        self.viewer = Some(viewer);
        self.reset_video(Some(item));
        Task::batch([self.describe(item), self.load_pictures()])
    }

    fn reset_video(&mut self, item: Option<TimelineItem>) {
        self.video = item
            .filter(|item| item.is_video)
            .map(|item| VideoPlayer::new(item.id, item.duration_ms.map(u64::from)));
        if let Some(video) = &mut self.video {
            video.is_muted = self.start_videos_muted;
        }
    }

    fn with_video(
        &mut self,
        change: impl FnOnce(&mut VideoPlayer, (u32, u32)) -> Task<VideoEvent>,
    ) -> Task<Message> {
        match (&mut self.video, &self.viewer) {
            (Some(video), Some(viewer)) => {
                change(video, viewer.video_size()).map(Message::VideoEvent)
            }
            _ => Task::none(),
        }
    }

    fn tile_place(&self, id: u64) -> Option<Rectangle> {
        let index = self.timeline.position(id)?;
        let mut tiles = self.timeline.tiles(self.timeline.row_of(index)?);
        let tile = tiles.find(|tile| tile.index == index)?;
        let place = Rectangle {
            x: self.grid_at.x + tile.x,
            y: self.grid_at.y + (tile.top - self.scroll) as f32,
            width: tile.width,
            height: tile.height,
        };
        let grid = Rectangle::new(self.grid_at, self.grid);
        place.intersects(&grid).then_some(place)
    }

    fn flying_tile(&self) -> Option<Rectangle> {
        self.tile_place(self.flight.as_ref()?.id)
    }

    fn show(&mut self, index: usize, item: TimelineItem) -> Task<Message> {
        if let Some(viewer) = &mut self.viewer {
            viewer.show(index, item);
        }
        self.reset_video(Some(item));
        Task::batch([self.describe(item), self.load_pictures()])
    }

    fn describe(&self, item: TimelineItem) -> Task<Message> {
        let db = self.library.db.clone();
        Task::perform(
            blocking(move || db.get_by_id(&item.media_id())),
            move |media| Message::Described(item.id, media.ok().flatten().map(Box::new)),
        )
    }

    fn close_viewer(&mut self) -> Task<Message> {
        self.slideshow = false;
        let Some(viewer) = self.viewer.take() else {
            return Task::none();
        };
        let video_frame = self.video.as_ref().and_then(|video| video.frame.clone());
        self.reset_video(None);
        let (photo, darkness) = match (&self.flight, self.flying_tile()) {
            (Some(flight), Some(tile)) => (flight.place(tile), flight.darkness()),
            _ => {
                let bar = Vector::new(0.0, view::PHOTO_BAR);
                (viewer.place_on_page() + bar, 1.0)
            }
        };
        let handle = video_frame
            .or_else(|| viewer.preview().map(flight::handle_of))
            .or_else(|| self.flight.take()?.handle)
            .or_else(|| Some(self.thumbnails.get(viewer.item.id)?.handle.clone()));
        let select = self.select(viewer.index);
        self.flight = self
            .tile_place(viewer.item.id)
            .map(|_| Flight::closing(viewer.item.id, photo, handle, darkness));
        self.preview_cache = viewer.into_previews();
        Task::batch([select, self.load_thumbnails()])
    }

    fn sync_viewer(&mut self) -> Task<Message> {
        let Some(viewer) = &mut self.viewer else {
            return Task::none();
        };
        let Some(index) = self.timeline.position(viewer.item.id) else {
            if let Some(viewer) = self.viewer.take() {
                self.preview_cache = viewer.into_previews();
            }
            self.reset_video(None);
            self.flight = None;
            return self.load_thumbnails();
        };
        let item = self.timeline.items[index];
        if item == viewer.item {
            viewer.index = index;
            return self.load_pictures();
        }
        self.show(index, item)
    }

    fn load_pictures(&mut self) -> Task<Message> {
        let Some(viewer) = &mut self.viewer else {
            return Task::none();
        };
        let item_at = |index: Option<usize>| self.timeline.items.get(index?).copied();
        let neighbours = [
            item_at(viewer.index.checked_add(1)),
            item_at(viewer.index.checked_sub(1)),
            item_at(viewer.index.checked_add(2)),
            item_at(viewer.index.checked_sub(2)),
        ];
        let wanted = viewer.wanted(neighbours);
        Task::batch(wanted.into_iter().map(|(item, size)| {
            let library = self.library.clone();
            let work = async move { thumbnails::load_picture(&library, item, size).await };
            let (task, handle) = Task::perform(work, move |image| {
                let picture = image.map(|image| Picture(Arc::new(image)));
                Message::PictureLoaded(item, size, picture)
            })
            .abortable();
            viewer.started(item, size, handle);
            task
        }))
    }

    fn zoom(&mut self, change: impl FnOnce(&mut Viewer)) -> Task<Message> {
        if let Some(viewer) = &mut self.viewer {
            change(viewer);
        }
        self.load_pictures()
    }

    fn with_original(&self, action: fn(PathBuf) -> Result<(), String>) -> Task<Message> {
        let Some(media) = self
            .viewer
            .as_ref()
            .and_then(|viewer| viewer.media.as_ref())
        else {
            return Task::none();
        };
        let (root, rel_path) = (self.library.root_dir.clone(), media.rel_path.clone());
        let work = blocking(move || action(safe_resolve_original(&root, &rel_path)?));
        Task::perform(work, Message::Opened)
    }

    fn select(&mut self, index: usize) -> Task<Message> {
        self.selected = Some(index);
        let Some(row) = self.timeline.row_of(index) else {
            return Task::none();
        };
        let highest = row.top - f64::from(timeline::DAY_HEAD);
        let lowest = row.top + f64::from(row.height) - f64::from(self.grid.height) + 8.0;
        self.scroll_to(self.scroll.max(lowest).min(highest))
    }

    fn key_pressed(&mut self, key: &Key, modifiers: Modifiers) -> Task<Message> {
        if *key == Key::Named(Named::F11)
            && let Some(id) = self.window
        {
            self.is_fullscreen = !self.is_fullscreen;
            let mode = if self.is_fullscreen {
                window::Mode::Fullscreen
            } else {
                window::Mode::Windowed
            };
            return window::set_mode(id, mode);
        }
        if modifiers.command() {
            if self.viewer.is_some() && matches!(key.as_ref(), Key::Character("c" | "C")) {
                return self.update(Message::CopyCurrentImage);
            }
            return Task::none();
        }
        if modifiers.alt() {
            return Task::none();
        }
        if self.viewer.is_some() {
            self.viewer_key(key)
        } else {
            self.grid_key(key)
        }
    }

    fn viewer_key(&mut self, key: &Key) -> Task<Message> {
        let message = match key.as_ref() {
            Key::Named(Named::Escape) => Message::CloseViewer,
            Key::Named(Named::ArrowLeft) => {
                self.slideshow = false;
                Message::Step(-1)
            }
            Key::Named(Named::ArrowRight) => {
                self.slideshow = false;
                Message::Step(1)
            }
            Key::Named(Named::Enter) if self.video.is_some() => Message::OpenWithSystem,
            Key::Named(Named::Space) if self.video.is_some() => Message::VideoToggle,
            Key::Character("m" | "M") if self.video.is_some() => Message::VideoMute,
            Key::Character("i" | "I") => Message::ToggleDetails,
            Key::Character("o" | "O") => Message::ShowInFolder,
            Key::Character("f" | "F") => {
                if let Some(viewer) = &self.viewer {
                    Message::ToggleStar(viewer.item.id)
                } else {
                    return Task::none();
                }
            }
            Key::Character("s" | "S") => Message::ToggleSlideshow,
            Key::Character("z" | "Z") => Message::ToggleZoom(Vector::ZERO),
            Key::Character("+" | "=") => Message::StepZoom(ZOOM_STEP),
            Key::Character("-" | "_") => Message::StepZoom(1.0 / ZOOM_STEP),
            Key::Character("0") => Message::StepZoom(0.0),
            _ => return Task::none(),
        };
        if !matches!(message, Message::CloseViewer) {
            self.flight = None;
        }
        self.update(message)
    }

    fn grid_key(&mut self, key: &Key) -> Task<Message> {
        let page = f64::from(self.grid.height * 0.9);
        let to: fn(&Timeline, usize) -> Option<usize> = match key.as_ref() {
            Key::Named(Named::Escape) => {
                self.share.is_open = false;
                if self.settings_open {
                    self.settings_open = false;
                    return Task::none();
                }
                if !self.multi_selected.is_empty() {
                    self.multi_selected.clear();
                    self.multi_anchor = None;
                    return Task::none();
                }
                self.selected = None;
                return Task::none();
            }
            Key::Character("/") => return operation::focus(SEARCH_INPUT),
            Key::Named(Named::PageUp) => return self.scroll_to(self.scroll - page),
            Key::Named(Named::PageDown) => return self.scroll_to(self.scroll + page),
            Key::Named(Named::Home) => return self.scroll_to(0.0),
            Key::Named(Named::End) => return self.scroll_to(f64::MAX),
            Key::Named(Named::Enter | Named::Space) => {
                return self
                    .selected
                    .map_or_else(Task::none, |index| self.open(index));
            }
            Key::Named(Named::ArrowLeft) => |_, index| index.checked_sub(1),
            Key::Named(Named::ArrowRight) => |_, index| Some(index + 1),
            Key::Named(Named::ArrowUp) => |timeline, index| timeline.beside(index, -1),
            Key::Named(Named::ArrowDown) => |timeline, index| timeline.beside(index, 1),
            _ => return Task::none(),
        };
        let next = match self.selected {
            Some(index) => to(&self.timeline, index),
            None => {
                let top = self.scroll + f64::from(timeline::DAY_HEAD);
                let row = self.timeline.rows_between(top, f64::MAX).first();
                row.map(|row| row.items.start)
            }
        };
        match next.filter(|index| *index < self.timeline.items.len()) {
            Some(index) => self.select(index),
            None => Task::none(),
        }
    }

    fn subscription(&self) -> Subscription<Message> {
        let scans = Scans {
            library: self.library_number,
            scanner: self.library.scanner.clone(),
        };
        let slideshow = if self.slideshow && self.viewer.is_some() {
            iced::time::every(Duration::from_secs(4)).map(|_| Message::SlideshowTick)
        } else {
            Subscription::none()
        };
        Subscription::batch([
            Subscription::run_with(scans, scan_messages),
            appearance::changes().map(Message::SystemTheme),
            slideshow,
            event::listen_with(|event, status, id| match event {
                Event::Window(window::Event::Opened { size, .. }) => {
                    Some(Message::WindowOpened(id, size))
                }
                Event::Window(window::Event::Resized(size)) => Some(Message::WindowResized(size)),
                Event::Window(window::Event::Rescaled(scale)) => Some(Message::Rescaled(scale)),
                Event::Keyboard(keyboard::Event::KeyPressed {
                    key,
                    modifiers,
                    repeat,
                    ..
                }) if status == event::Status::Ignored && (!repeat || repeats(&key)) => {
                    Some(Message::Key(key, modifiers))
                }
                _ => None,
            }),
        ])
    }
}

fn repeats(key: &Key) -> bool {
    use Named::{ArrowDown, ArrowLeft, ArrowRight, ArrowUp, PageDown, PageUp};
    match key {
        Key::Named(ArrowUp | ArrowDown | ArrowLeft | ArrowRight | PageUp | PageDown) => true,
        Key::Character(key) => matches!(key.as_str(), "+" | "=" | "-" | "_"),
        _ => false,
    }
}

fn share_links(session: &ShareSession) -> Vec<ShareLink> {
    detect_share_urls(session)
        .into_iter()
        .map(|share| ShareLink {
            label: share.label,
            display_url: share.display_url,
            qr: view::qr_code(&share.url),
            url: share.url,
        })
        .collect()
}

struct Scans {
    library: u64,
    scanner: Scanner,
}

impl Hash for Scans {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.library.hash(state);
    }
}

fn scan_messages(scans: &Scans) -> impl Stream<Item = Message> + use<> {
    let mut events = scans.scanner.subscribe();
    stream::channel(16, async move |mut app| {
        let mut message = Message::Connected;
        while app.send(message).await.is_ok() {
            message = match events.recv().await {
                Ok(event) => Message::Scan(event),
                Err(RecvError::Lagged(_)) => Message::Connected,
                Err(RecvError::Closed) => return,
            };
        }
    })
}

struct SharedRuntime(runtime::Handle);

impl iced::Executor for SharedRuntime {
    fn new() -> std::io::Result<Self> {
        runtime::Handle::try_current()
            .map(Self)
            .map_err(std::io::Error::other)
    }

    fn spawn(&self, future: impl Future<Output = ()> + Send + 'static) {
        self.0.spawn(future);
    }

    fn block_on<T>(&self, future: impl Future<Output = T>) -> T {
        self.0.block_on(future)
    }

    fn enter<R>(&self, work: impl FnOnce() -> R) -> R {
        let _runtime = self.0.enter();
        work()
    }
}

pub fn run(runtime: &runtime::Runtime, config: &Config) -> Result<(), String> {
    let _runtime = runtime.enter();
    let served = AppState::open(config)?;
    let shares = config.share_lan;
    let system_theme = runtime.block_on(appearance::at_start());
    iced::application(
        move || {
            let (mut app, start) = App::new(served.clone(), shares);
            app.system_theme = system_theme;
            (app, start)
        },
        App::update,
        App::view,
    )
    .executor::<SharedRuntime>()
    .title(App::title)
    .theme(App::theme)
    .subscription(App::subscription)
    .window(window::Settings {
        size: WINDOW_SIZE,
        min_size: Some(Size::new(480.0, 400.0)),
        icon: icons::window_icon(),
        #[cfg(target_os = "linux")]
        platform_specific: window::settings::PlatformSpecific {
            application_id: APP_ID.to_owned(),
            ..Default::default()
        },
        ..window::Settings::default()
    })
    .run()
    .map_err(|err| format!("cannot open a window: {err}"))
}
