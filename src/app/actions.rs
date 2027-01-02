//! What the viewer, the favorites, the multi-select, the slideshow, the
//! clipboard and Dropline do when their messages arrive.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use diascope::db::{MediaItem, MediaKind, TimelineItem};
use diascope::thumbs::{LARGEST_EDGE, ThumbSize, safe_resolve_original};
use iced::{Point, Size, Task, Vector};

use super::dialogs;
use super::flight::{self, Flight};
use super::thumbnails;
use super::video::{VideoEvent, VideoPlayer};
use super::view;
use super::viewer::{Picture, Viewer};
use super::{App, Message, blocking};

impl App {
    pub(super) fn on_open(&mut self, index: usize) -> Task<Message> {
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

    pub(super) fn on_close_viewer(&mut self) -> Task<Message> {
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

    pub(super) fn on_step(&mut self, distance: isize) -> Task<Message> {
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

    pub(super) fn on_stage_resized(&mut self, size: Size) -> Task<Message> {
        if let Some(viewer) = &mut self.viewer {
            viewer.resize(size, self.scale);
        }
        let video = self.with_video(|video, v_size| video.resize_paused(v_size));
        Task::batch([self.load_pictures(), video])
    }

    pub(super) fn on_frame(&mut self, now: Instant) -> Task<Message> {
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

    pub(super) fn on_step_zoom(&mut self, factor: f32) -> Task<Message> {
        self.zoom(|viewer| viewer.zoom_smoothly(factor, Vector::ZERO))
    }

    pub(super) fn on_pinch(&mut self, factor: f32, at: Point) -> Task<Message> {
        let scale = 1.0 / self.scale;
        let at = Vector::new(at.x * scale, at.y * scale - view::PHOTO_BAR);
        self.zoom(|viewer| {
            let stage = viewer.stage();
            let middle = Vector::new(stage.width / 2.0, stage.height / 2.0);
            viewer.zoom_to(viewer.zoom.scale * factor, at - middle);
        })
    }

    pub(super) fn on_zoom_by(&mut self, factor: f32, at: Vector) -> Task<Message> {
        self.zoom(|viewer| {
            viewer.zoom_to(viewer.zoom.scale * factor, at);
        })
    }

    pub(super) fn on_toggle_zoom(&mut self, at: Vector) -> Task<Message> {
        self.zoom(|viewer| viewer.toggle_zoom(at))
    }

    pub(super) fn on_pan_by(&mut self, distance: Vector) -> Task<Message> {
        if let Some(viewer) = &mut self.viewer {
            viewer.pan_by(distance);
        }
        Task::none()
    }

    pub(super) fn on_pan_end(&mut self) -> Task<Message> {
        if let Some(viewer) = &mut self.viewer {
            viewer.end_pan();
        }
        Task::none()
    }

    pub(super) fn on_toggle_details(&mut self) -> Task<Message> {
        if let Some(viewer) = &mut self.viewer {
            viewer.has_details = !viewer.has_details;
        }
        Task::none()
    }

    pub(super) fn on_described(&mut self, id: u64, media: Option<Box<MediaItem>>) -> Task<Message> {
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

    pub(super) fn on_picture_loaded(
        &mut self,
        item: TimelineItem,
        size: ThumbSize,
        picture: Result<Picture, String>,
    ) -> Task<Message> {
        if let Some(viewer) = &mut self.viewer {
            viewer.loaded(item, size, picture);
        }
        self.load_pictures()
    }

    pub(super) fn on_video_toggle(&mut self) -> Task<Message> {
        self.with_video(VideoPlayer::toggle_play)
    }

    pub(super) fn on_video_length(&mut self, id: u64, length: u64) -> Task<Message> {
        let video = self.video.as_mut();
        if let Some(video) = video.filter(|video| video.media_id == id) {
            video.duration_ms = length;
        }
        Task::none()
    }

    pub(super) fn on_video_scrub(&mut self, position: u64) -> Task<Message> {
        self.with_video(|video, _| {
            video.scrub_to(position);
            Task::none()
        })
    }

    pub(super) fn on_video_seek(&mut self) -> Task<Message> {
        self.with_video(VideoPlayer::end_scrub)
    }

    pub(super) fn on_video_mute(&mut self) -> Task<Message> {
        self.with_video(VideoPlayer::toggle_mute)
    }

    pub(super) fn on_video_event(&mut self, event: VideoEvent) -> Task<Message> {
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

    pub(super) fn on_open_with_system(&mut self) -> Task<Message> {
        if let Some(video) = &mut self.video {
            video.stop();
        }
        self.with_original(dialogs::open)
    }

    pub(super) fn on_show_in_folder(&mut self) -> Task<Message> {
        self.with_original(dialogs::show_in_folder)
    }

    pub(super) fn on_opened(&mut self, result: Result<(), String>) -> Task<Message> {
        match result {
            Ok(()) => Task::none(),
            Err(err) => self.notify(err),
        }
    }

    pub(super) fn on_copy_current_image(&mut self) -> Task<Message> {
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
        let (library, media) = (self.library.clone(), media.clone());
        let work = async move {
            let root = library.root_dir;
            let decoded = if dialogs::needs_decoding(&media.rel_path) {
                let picture = library.thumbs.original(&root, &media, LARGEST_EDGE);
                Some(picture.await?)
            } else {
                None
            };
            blocking(move || {
                let path = safe_resolve_original(&root, &media.rel_path)?;
                dialogs::copy_image_to_clipboard(path, decoded)
            })
            .await
        };
        Task::perform(work, Message::ImageCopied)
    }

    pub(super) fn on_image_copied(&mut self, result: Result<(), String>) -> Task<Message> {
        match result {
            Ok(()) => self.notify("Image copied to clipboard"),
            Err(err) => self.notify(err),
        }
    }

    pub(super) fn on_toggle_star_filter(&mut self) -> Task<Message> {
        self.query.starred_only = !self.query.starred_only;
        self.multi_selected.clear();
        self.multi_anchor = None;
        self.reload()
    }

    pub(super) fn on_toggle_star(&mut self, id: u64) -> Task<Message> {
        let (db, library) = (self.library.db.clone(), self.library_number);
        let media_id = format!("{id:016x}");
        Task::perform(blocking(move || db.toggle_star(&media_id)), move |res| {
            Message::Starred(library, vec![id], res)
        })
    }

    pub(super) fn on_starred(
        &mut self,
        library: u64,
        ids: &[u64],
        result: Result<bool, String>,
    ) -> Task<Message> {
        let is_starred = match result {
            Ok(is_starred) => is_starred,
            Err(err) => return self.notify(err),
        };
        if library != self.library_number {
            return Task::none();
        }
        for &id in ids {
            if is_starred {
                self.starred.insert(id);
            } else {
                self.starred.remove(&id);
            }
        }
        let msg = match (ids.len(), is_starred) {
            (1, true) => "Added to Favorites".to_owned(),
            (1, false) => "Removed from Favorites".to_owned(),
            (count, true) => format!("Starred {count} items"),
            (count, false) => format!("Unstarred {count} items"),
        };
        let reload = if self.query.starred_only && !is_starred {
            self.reload()
        } else {
            Task::none()
        };
        Task::batch([self.notify(msg), reload])
    }

    pub(super) fn on_starred_loaded(&mut self, library: u64, ids: HashSet<u64>) -> Task<Message> {
        if library == self.library_number {
            self.starred = ids;
        }
        Task::none()
    }

    pub(super) fn on_toggle_slideshow(&mut self) -> Task<Message> {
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

    pub(super) fn on_slideshow_tick(&mut self) -> Task<Message> {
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

    pub(super) fn on_select_tile(&mut self, index: usize, shift: bool) -> Task<Message> {
        let Some(id) = self.timeline.items.get(index).map(|item| item.id) else {
            return Task::none();
        };
        let anchor = self.multi_anchor.and_then(|id| self.timeline.position(id));
        if let Some(anchor) = anchor.filter(|_| shift) {
            let range = anchor.min(index)..=anchor.max(index);
            let items = &self.timeline.items[range];
            self.multi_selected.extend(items.iter().map(|item| item.id));
        } else if shift || !self.multi_selected.remove(&id) {
            self.multi_selected.insert(id);
            self.multi_anchor = Some(id);
        }
        Task::none()
    }

    pub(super) fn on_clear_multi_select(&mut self) -> Task<Message> {
        self.multi_selected.clear();
        self.multi_anchor = None;
        Task::none()
    }

    pub(super) fn on_star_selected(&mut self) -> Task<Message> {
        let ids: Vec<u64> = self.multi_selected.drain().collect();
        self.multi_anchor = None;
        if ids.is_empty() {
            return Task::none();
        }
        let target = !ids.iter().all(|id| self.starred.contains(id));
        let (db, library) = (self.library.db.clone(), self.library_number);
        let hex_ids: Vec<String> = ids.iter().map(|id| format!("{id:016x}")).collect();
        let save = blocking(move || db.set_starred(&hex_ids, target).map(|()| target));
        Task::perform(save, move |res| Message::Starred(library, ids, res))
    }

    pub(super) fn on_copy_selected_paths(&mut self) -> Task<Message> {
        let ids: Vec<String> = self
            .multi_selected
            .iter()
            .map(|id| format!("{id:016x}"))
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

    pub(super) fn on_send_to_dropline(&mut self, ids: Vec<u64>) -> Task<Message> {
        if ids.is_empty() {
            return Task::none();
        }
        let db = self.library.db.clone();
        let root = self.library.root_dir.clone();
        let hex_ids: Vec<String> = ids.into_iter().map(|id| format!("{id:016x}")).collect();
        let sending = self.notify("Sending to Dropline…");
        let send = Task::perform(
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
        );
        Task::batch([sending, send])
    }

    pub(super) fn on_dropline_sent(&mut self, result: Result<usize, String>) -> Task<Message> {
        match result {
            Ok(count) => {
                let label = if count == 1 {
                    "Sent 1 item to Dropline".to_owned()
                } else {
                    format!("Sent {count} items to Dropline")
                };
                self.notify(label)
            }
            Err(err) => self.notify(err),
        }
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

    pub(super) fn reset_video(&mut self, item: Option<TimelineItem>) {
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

    /// Close the viewer without flying back to a tile that may be gone.
    pub(super) fn drop_viewer(&mut self) {
        self.slideshow = false;
        if let Some(viewer) = self.viewer.take() {
            self.preview_cache = viewer.into_previews();
        }
        self.reset_video(None);
        self.flight = None;
    }

    pub(super) fn sync_viewer(&mut self) -> Task<Message> {
        let Some(viewer) = &mut self.viewer else {
            return Task::none();
        };
        let Some(index) = self.timeline.position(viewer.item.id) else {
            self.drop_viewer();
            return self.load_thumbnails();
        };
        let item = self.timeline.items[index];
        if item == viewer.item {
            viewer.index = index;
            return self.load_pictures();
        }
        self.show(index, item)
    }

    pub(super) fn load_pictures(&mut self) -> Task<Message> {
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
}
