use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use diascope::db::{MediaItem, TimelineItem};
use diascope::thumbs::{LARGEST_EDGE, ThumbSize};
use fast_image_resize::{FilterType, ResizeOptions};
use iced::advanced::graphics::core::touch;
use iced::advanced::image::{FilterMethod, Image, Renderer as _};
use iced::advanced::mouse::{Click, click};
use iced::advanced::renderer::Renderer as _;
use iced::advanced::widget::{Tree, tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, renderer};
use iced::widget::image::Handle;
use iced::{
    Color, Element, Event, Length, Point, Rectangle, Renderer, Size, Theme, Vector, mouse, task,
    window,
};
use image::RgbImage;

use super::Message;
use super::motion::{Motion, between};
use super::thumbnails::resized;

const LEAST_HIGHEST_ZOOM: f32 = 6.0;
const LARGEST_PIXEL: f32 = 2.0;
const TOGGLED_ZOOM: f32 = 2.5;
pub const ZOOM_STEP: f32 = 1.35;
const DRAG_DISTANCE: f32 = 4.0;
const SWIPE_DISTANCE: f32 = 48.0;
const MAX_PREVIEW_ENTRIES: usize = 12;
const MAX_PREVIEW_BYTES: usize = 64 << 20;
const EDGE_STEP: u32 = 1024;
const BANDS: usize = 4;
const SLIDE_MS: u64 = 200;
const SLIDE_GAP: f32 = 16.0;
const ZOOM_MS: u64 = 160;
pub const STAGE_COLOR: Color = Color::from_rgb8(8, 8, 10);
const DOUBLE_CLICK: Duration = Duration::from_millis(400);
const PAN_MARGIN: f32 = 256.0;

#[derive(Clone, PartialEq)]
pub struct Picture(pub Arc<RgbImage>);

impl fmt::Debug for Picture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Picture({}x{})", self.0.width(), self.0.height())
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Zoom {
    pub scale: f32,
    pub pan: Vector,
}

const FITTED: Zoom = Zoom {
    scale: 1.0,
    pan: Vector::ZERO,
};

#[derive(Debug)]
pub struct Viewer {
    pub index: usize,
    pub item: TimelineItem,
    pub media: Option<MediaItem>,
    pub has_details: bool,
    pub zoom: Zoom,
    zooming: Option<(Motion, Zoom, Zoom)>,
    slide: Option<Slide>,
    stage: Size,
    scale: f32,
    previews: PreviewCache,
    original: Option<(u32, Picture)>,
    loading: HashMap<(PhotoKey, ThumbSize), task::Handle>,
    failed: HashMap<(PhotoKey, ThumbSize), String>,
    is_panning: bool,
    frame: RefCell<Option<CachedFrame>>,
}

type PhotoKey = (u64, i64, u64);

/// The last frame drawn, together with everything that shaped it.
#[derive(Debug)]
struct CachedFrame {
    photo: PhotoKey,
    original: Option<u32>,
    zoom_scale: f32,
    stage: Size,
    scale: f32,
    pan: Vector,
    sharp: bool,
    frame: Option<Frame>,
}

fn key_of(item: TimelineItem) -> PhotoKey {
    (item.id, item.mtime_ns, item.size_bytes)
}

/// A least recently used cache of decoded previews, bounded in entries and bytes.
#[derive(Debug)]
pub struct PreviewCache {
    entries: HashMap<PhotoKey, (Picture, u64)>,
    clock: u64,
    max_entries: usize,
    max_bytes: usize,
}

impl Default for PreviewCache {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            clock: 0,
            max_entries: MAX_PREVIEW_ENTRIES,
            max_bytes: MAX_PREVIEW_BYTES,
        }
    }
}

impl PreviewCache {
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    #[cfg(test)]
    pub fn limits(&self) -> (usize, usize) {
        (self.max_entries, self.max_bytes)
    }

    /// How many previews, and how many bytes of them, are kept around.
    pub fn set_limits(&mut self, max_entries: usize, max_bytes: usize) {
        self.max_entries = max_entries;
        self.max_bytes = max_bytes;
        self.trim(&[]);
    }

    fn get(&self, key: &PhotoKey) -> Option<&Picture> {
        self.entries.get(key).map(|(picture, _)| picture)
    }

    fn contains_key(&self, key: &PhotoKey) -> bool {
        self.entries.contains_key(key)
    }

    fn touch(&mut self, key: PhotoKey) {
        self.clock = self.clock.wrapping_add(1);
        if let Some((_, stamp)) = self.entries.get_mut(&key) {
            *stamp = self.clock;
        }
    }

    fn insert(&mut self, key: PhotoKey, picture: Picture) {
        self.clock = self.clock.wrapping_add(1);
        self.entries.insert(key, (picture, self.clock));
    }

    fn trim(&mut self, protected: &[PhotoKey]) {
        let mut total: usize = self
            .entries
            .values()
            .map(|(picture, _)| preview_bytes(picture))
            .sum();
        while self.entries.len() > self.max_entries || total > self.max_bytes {
            let oldest = self
                .entries
                .iter()
                .filter(|(key, _)| !protected.contains(key))
                .min_by_key(|(_, (_, stamp))| *stamp)
                .map(|(key, (picture, _))| (*key, preview_bytes(picture)));
            let Some((key, freed)) = oldest else {
                break;
            };
            self.entries.remove(&key);
            total = total.saturating_sub(freed);
        }
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.entries.len()
    }
}

fn preview_bytes(picture: &Picture) -> usize {
    picture.0.width() as usize * picture.0.height() as usize * 3
}

#[derive(Debug, Clone)]
pub struct Frame {
    pub handle: Handle,
    pub place: Rectangle,
}

#[derive(Debug)]
struct Slide {
    motion: Motion,
    direction: f32,
    last: Option<Frame>,
}

impl Viewer {
    pub fn new(index: usize, item: TimelineItem, scale: f32) -> Self {
        Self::with_previews(index, item, scale, PreviewCache::default())
    }

    pub fn with_previews(
        index: usize,
        item: TimelineItem,
        scale: f32,
        previews: PreviewCache,
    ) -> Self {
        Self {
            index,
            item,
            media: None,
            has_details: false,
            zoom: FITTED,
            zooming: None,
            slide: None,
            stage: Size::ZERO,
            scale,
            previews,
            original: None,
            loading: HashMap::new(),
            failed: HashMap::new(),
            is_panning: false,
            frame: RefCell::default(),
        }
    }

    pub fn into_previews(self) -> PreviewCache {
        self.previews
    }

    pub fn is_zoomed(&self) -> bool {
        self.target().scale > 1.01
    }

    pub fn is_loading(&self) -> bool {
        self.picture().is_none() && self.error().is_none()
    }

    pub fn error(&self) -> Option<&str> {
        let preview = (key_of(self.item), ThumbSize::Lg);
        self.failed.get(&preview).map(String::as_str)
    }

    pub fn show(&mut self, index: usize, item: TimelineItem) {
        self.index = index;
        self.item = item;
        self.media = None;
        self.zoom = FITTED;
        self.zooming = None;
        self.is_panning = false;
        self.original = None;
    }

    pub fn slide_to(&mut self, index: usize, item: TimelineItem) {
        self.slide = Some(Slide {
            motion: Motion::new(SLIDE_MS),
            direction: if index > self.index { 1.0 } else { -1.0 },
            last: self.frame(),
        });
        self.show(index, item);
    }

    pub fn is_moving(&self) -> bool {
        self.slide.is_some() || self.zooming.is_some()
    }

    pub fn tick(&mut self, now: Instant) {
        if let Some(slide) = &mut self.slide {
            slide.motion.tick(now);
        }
        self.slide.take_if(|slide| slide.motion.is_over());
        if let Some((motion, from, to)) = &mut self.zooming {
            motion.tick(now);
            let at = |from, to| between(from, to, motion.share());
            self.zoom = Zoom {
                scale: at(from.scale, to.scale),
                pan: Vector::new(at(from.pan.x, to.pan.x), at(from.pan.y, to.pan.y)),
            };
        }
        if let Some((_, _, to)) = self.zooming.take_if(|(motion, ..)| motion.is_over()) {
            self.zoom = to;
        }
    }

    fn target(&self) -> Zoom {
        self.zooming.as_ref().map_or(self.zoom, |(_, _, to)| *to)
    }

    fn stop_zooming(&mut self) {
        self.zoom = self.target();
        self.zooming = None;
    }

    pub fn zoom_smoothly(&mut self, factor: f32, at: Vector) {
        let from = self.zoom;
        self.stop_zooming();
        self.zoom_to(self.zoom.scale * factor, at);
        self.is_panning = false;
        let to = std::mem::replace(&mut self.zoom, from);
        self.zooming = (from != to).then(|| (Motion::new(ZOOM_MS), from, to));
    }

    pub fn preview(&self) -> Option<&Picture> {
        self.previews.get(&key_of(self.item))
    }

    pub fn place_on_page(&self) -> Rectangle {
        self.place() * (1.0 / self.scale)
    }

    pub fn stage(&self) -> Size {
        self.stage
    }

    pub fn video_size(&self) -> (u32, u32) {
        let size = self.shown_size(1.0) * self.scale;
        let edge = |edge: f32| (edge.round() as u32).max(1);
        (edge(size.width), edge(size.height))
    }

    pub fn resize(&mut self, stage: Size, scale: f32) {
        self.stage = stage;
        self.scale = scale;
        self.slide = None;
        self.is_panning = false;
        self.stop_zooming();
        self.zoom.pan = self.within_reach(self.zoom);
    }

    fn picture(&self) -> Option<&Picture> {
        let original = self.original.as_ref().map(|(_, picture)| picture);
        original.or_else(|| self.previews.get(&key_of(self.item)))
    }

    fn natural_size(&self) -> Size {
        let picture = self.picture().map(|picture| picture.0.dimensions());
        let (width, height) = match (self.item.width, self.item.height) {
            (0, _) | (_, 0) => picture.unwrap_or((4, 3)),
            (width, height) => match picture {
                Some((pw, ph)) if pw > 0 && ph > 0 => {
                    let item_ratio = f64::from(width) / f64::from(height);
                    let pic_ratio = f64::from(pw) / f64::from(ph);
                    if (item_ratio / pic_ratio - 1.0).abs() > 0.03 {
                        let longest = f64::from(width.max(height));
                        let scale = longest / f64::from(pw.max(ph));
                        (
                            (f64::from(pw) * scale).round().max(1.0) as u32,
                            (f64::from(ph) * scale).round().max(1.0) as u32,
                        )
                    } else {
                        (width, height)
                    }
                }
                _ => (width, height),
            },
        };
        Size::new(width as f32, height as f32) * (1.0 / self.scale)
    }

    fn shown_size(&self, zoom: f32) -> Size {
        let photo = self.natural_size();
        let fit = (self.stage.width / photo.width)
            .min(self.stage.height / photo.height)
            .min(1.0);
        photo * (fit * zoom)
    }

    fn within_reach(&self, Zoom { scale, pan }: Zoom) -> Vector {
        let shown = self.shown_size(scale);
        let reach = |shown: f32, stage: f32| ((shown - stage) / 2.0).max(0.0);
        let x = reach(shown.width, self.stage.width);
        let y = reach(shown.height, self.stage.height);
        Vector::new(pan.x.clamp(-x, x), pan.y.clamp(-y, y))
    }

    fn highest_zoom(&self) -> f32 {
        let fitted = self.shown_size(1.0).width;
        LEAST_HIGHEST_ZOOM.max(LARGEST_PIXEL * self.natural_size().width / fitted)
    }

    pub fn zoom_to(&mut self, scale: f32, at: Vector) {
        self.stop_zooming();
        self.is_panning = false;
        let scale = scale.clamp(1.0, self.highest_zoom());
        let scale = if scale < 1.03 { 1.0 } else { scale };
        let ratio = scale / self.zoom.scale;
        let pan = at - (at - self.zoom.pan) * ratio;
        self.zoom.scale = scale;
        self.zoom.pan = self.within_reach(Zoom { scale, pan });
    }

    pub fn toggle_zoom(&mut self, at: Vector) {
        let scale = if self.is_zoomed() { 1.0 } else { TOGGLED_ZOOM };
        self.zoom_smoothly(scale / self.target().scale, at);
    }

    pub fn pan_by(&mut self, distance: Vector) {
        self.is_panning = true;
        self.stop_zooming();
        let pan = self.zoom.pan + distance;
        self.zoom.pan = self.within_reach(Zoom { pan, ..self.zoom });
    }

    pub fn end_pan(&mut self) {
        self.is_panning = false;
    }

    pub fn wanted(
        &mut self,
        neighbours: impl IntoIterator<Item = Option<TimelineItem>>,
    ) -> Vec<(TimelineItem, ThumbSize)> {
        let near: Vec<TimelineItem> = std::iter::once(self.item)
            .chain(neighbours.into_iter().flatten())
            .collect();
        let current = key_of(self.item);
        let is_near = |photo: PhotoKey, size: ThumbSize| match size {
            ThumbSize::Original(_) => photo == current,
            _ => near.iter().any(|item| key_of(*item) == photo),
        };
        let protected: Vec<PhotoKey> = near.iter().map(|item| key_of(*item)).collect();
        for key in &protected {
            self.previews.touch(*key);
        }
        self.previews.trim(&protected);
        self.loading.retain(|(key, size), _| is_near(*key, *size));
        self.failed.retain(|(key, size), _| is_near(*key, *size));

        let ready = self.previews.contains_key(&current)
            || self.failed.contains_key(&(current, ThumbSize::Lg));
        let pending = if ready { near } else { vec![self.item] };
        let mut wanted: Vec<_> = pending
            .into_iter()
            .filter(|item| !self.previews.contains_key(&key_of(*item)))
            .map(|item| (item, ThumbSize::Lg))
            .collect();
        match (self.wanted_edge(), &self.original) {
            (None, _) => self.original = None,
            (Some(edge), Some((loaded, _))) if (edge..=edge * 2).contains(loaded) => {}
            (Some(edge), _) => {
                let is_original = |(_, size): &(_, _)| matches!(size, ThumbSize::Original(_));
                if !self.loading.keys().any(is_original) {
                    wanted.push((self.item, ThumbSize::Original(edge)));
                }
            }
        }
        wanted.retain(|(item, size)| {
            let load = (key_of(*item), *size);
            !self.loading.contains_key(&load) && !self.failed.contains_key(&load)
        });
        wanted
    }

    fn wanted_edge(&self) -> Option<u32> {
        let preview = &self.previews.get(&key_of(self.item))?.0;
        let available = preview.width().max(preview.height());
        let original = self.item.width.max(self.item.height).min(LARGEST_EDGE);
        let shown = self.shown_size(self.target().scale) * self.scale;
        let drawn = shown.width.max(shown.height);
        let is_sharp = original <= available || drawn <= available as f32 * 1.02;
        if self.item.is_video || is_sharp {
            return None;
        }
        Some((drawn as u32).next_multiple_of(EDGE_STEP).min(original))
    }

    pub fn started(&mut self, item: TimelineItem, size: ThumbSize, load: task::Handle) {
        self.loading
            .insert((key_of(item), size), load.abort_on_drop());
    }

    pub fn loaded(
        &mut self,
        item: TimelineItem,
        size: ThumbSize,
        picture: Result<Picture, String>,
    ) {
        let load = (key_of(item), size);
        self.loading.remove(&load);
        match (picture, size) {
            (Err(err), _) => {
                self.failed.insert(load, err);
            }
            (Ok(picture), ThumbSize::Original(edge)) => {
                if load.0 == key_of(self.item) {
                    self.original = Some((edge, picture));
                }
            }
            (Ok(picture), _) => {
                self.previews.insert(load.0, picture);
            }
        }
    }

    pub fn retry_failed(&mut self) {
        self.failed.clear();
    }

    fn place(&self) -> Rectangle {
        let size = self.shown_size(self.zoom.scale) * self.scale;
        let stage = self.stage * self.scale;
        let (width, height) = (size.width.round().max(1.0), size.height.round().max(1.0));
        Rectangle {
            x: ((stage.width - width) / 2.0 + self.zoom.pan.x * self.scale).round(),
            y: ((stage.height - height) / 2.0 + self.zoom.pan.y * self.scale).round(),
            width,
            height,
        }
    }

    #[cfg(test)]
    pub fn drawn(&self) -> ((u32, u32), u8) {
        let Handle::Rgba {
            width,
            height,
            pixels,
            ..
        } = self.frame().unwrap().handle
        else {
            panic!("not in pixels");
        };
        ((width, height), pixels[0])
    }

    fn frame(&self) -> Option<Frame> {
        let picture = self.picture()?;
        let photo = key_of(self.item);
        let original = self.original.as_ref().map(|(edge, _)| *edge);
        let sharp = self.zooming.is_none() && !self.is_panning;
        let place = self.place();
        let stage = self.stage * self.scale;
        let screen = Rectangle::with_size(Size::new(stage.width.floor(), stage.height.floor()));
        let visible = place.intersection(&screen);
        let mut last = self.frame.borrow_mut();
        if let Some(cached) = last.as_ref()
            && cached.photo == photo
            && cached.original == original
            && cached.zoom_scale == self.zoom.scale
            && cached.stage == self.stage
            && cached.scale == self.scale
            && (!sharp || cached.sharp)
        {
            if cached.pan == self.zoom.pan {
                return cached.frame.clone();
            }
            if !sharp
                && let Some(frame) = &cached.frame
                && let Some(vis) = visible
            {
                let delta = (self.zoom.pan - cached.pan) * self.scale;
                let shifted = frame.place + Vector::new(delta.x.round(), delta.y.round());
                if shifted.x <= vis.x + 0.5
                    && shifted.y <= vis.y + 0.5
                    && shifted.x + shifted.width >= vis.x + vis.width - 0.5
                    && shifted.y + shifted.height >= vis.y + vis.height - 0.5
                {
                    return Some(Frame {
                        handle: frame.handle.clone(),
                        place: shifted,
                    });
                }
            }
        }
        let frame = if self.is_panning {
            let expanded = Rectangle::new(
                Point::new(-PAN_MARGIN, -PAN_MARGIN),
                Size::new(
                    stage.width.floor() + PAN_MARGIN * 2.0,
                    stage.height.floor() + PAN_MARGIN * 2.0,
                ),
            );
            place
                .intersection(&expanded)
                .and_then(|shown| cut_out_area(&picture.0, place, shown, FilterType::Bilinear))
        } else {
            let filter = if self.zooming.is_some() {
                FilterType::Bilinear
            } else {
                FilterType::CatmullRom
            };
            cut_out(&picture.0, place, place, stage, filter)
        };
        *last = Some(CachedFrame {
            photo,
            original,
            zoom_scale: self.zoom.scale,
            stage: self.stage,
            scale: self.scale,
            pan: self.zoom.pan,
            sharp,
            frame: frame.clone(),
        });
        frame
    }
}

pub fn cut_out(
    picture: &RgbImage,
    place: Rectangle,
    part: Rectangle,
    stage: Size,
    filter: FilterType,
) -> Option<Frame> {
    let screen = Rectangle::with_size(Size::new(stage.width.floor(), stage.height.floor()));
    let shown = part.intersection(&screen)?;
    cut_out_area(picture, place, shown, filter)
}

pub fn cut_out_area(
    picture: &RgbImage,
    place: Rectangle,
    shown: Rectangle,
    filter: FilterType,
) -> Option<Frame> {
    let (width, height) = (shown.width as usize, shown.height as usize);
    if width == 0 || height == 0 {
        return None;
    }
    let row = width * 4;
    let rows = height.div_ceil(BANDS);
    let mut pixels = vec![0; row * height];
    let is_drawn = thread::scope(|scope| {
        let bands: Vec<_> = pixels
            .chunks_mut(row * rows)
            .enumerate()
            .map(|(index, pixels)| {
                let area = Rectangle {
                    y: shown.y + (index * rows) as f32,
                    height: (pixels.len() / row) as f32,
                    ..shown
                };
                scope.spawn(move || draw_area(picture, place, area, filter, pixels))
            })
            .collect();
        bands
            .into_iter()
            .all(|band| band.join().is_ok_and(|drawn| drawn.is_ok()))
    });
    is_drawn.then(|| Frame {
        handle: Handle::from_rgba(width as u32, height as u32, pixels),
        place: shown,
    })
}

fn draw_area(
    picture: &RgbImage,
    place: Rectangle,
    area: Rectangle,
    filter: FilterType,
    pixels: &mut [u8],
) -> Result<(), String> {
    let inside = |start: f32, length: f32, whole: f32, pixels: u32| {
        let pixels = f64::from(pixels);
        let scale = pixels / f64::from(whole);
        let start = (f64::from(start) * scale).clamp(0.0, pixels);
        (start, (f64::from(length) * scale).min(pixels - start))
    };
    let (x, width) = inside(area.x - place.x, area.width, place.width, picture.width());
    let (y, height) = inside(
        area.y - place.y,
        area.height,
        place.height,
        picture.height(),
    );
    let crop = ResizeOptions::new().crop(x, y, width, height);
    let size = (area.width as u32, area.height as u32);
    let image = resized(picture, size, crop, filter)?;
    let colors = image.as_chunks::<3>().0;
    for (pixel, [r, g, b]) in pixels.as_chunks_mut::<4>().0.iter_mut().zip(colors) {
        *pixel = [*r, *g, *b, 255];
    }
    Ok(())
}

pub struct Stage<'a> {
    pub viewer: &'a Viewer,
    pub video: Option<Handle>,
    pub preview: Option<Handle>,
    pub scale: f32,
}

struct State {
    size: Size,
    drag: Option<Drag>,
    last_click: Option<Click>,
    opened: Instant,
}

impl Default for State {
    fn default() -> Self {
        Self {
            size: Size::ZERO,
            drag: None,
            last_click: None,
            opened: Instant::now(),
        }
    }
}

struct Drag {
    finger: Option<touch::Finger>,
    start: Point,
    last: Point,
    has_moved: bool,
}

impl Stage<'_> {
    fn drag_to(&self, state: &mut State, point: Point, shell: &mut Shell<'_, Message>) {
        let Some(drag) = state.drag.as_mut() else {
            return;
        };
        drag.has_moved |= point.distance(drag.start) > DRAG_DISTANCE;
        if drag.has_moved && self.viewer.is_zoomed() {
            shell.publish(Message::PanBy(point - drag.last));
        }
        if drag.has_moved {
            drag.last = point;
        }
    }

    fn release(&self, state: &mut State, bounds: Rectangle, shell: &mut Shell<'_, Message>) {
        let Some(drag) = state.drag.take() else {
            return;
        };
        let distance = drag.last - drag.start;
        if drag.has_moved && self.viewer.is_zoomed() {
            shell.publish(Message::PanEnd);
        }
        if !drag.has_moved {
            let photo =
                self.viewer.place() * (1.0 / self.scale) + (bounds.position() - Point::ORIGIN);
            if photo.contains(drag.start) {
                if self.viewer.item.is_video {
                    shell.publish(Message::VideoToggle);
                }
            } else if state.opened.elapsed() > DOUBLE_CLICK {
                shell.publish(Message::CloseViewer);
            }
        } else if drag.finger.is_some()
            && !self.viewer.is_zoomed()
            && distance.x.abs() >= SWIPE_DISTANCE
            && distance.x.abs() >= distance.y.abs() * 1.35
        {
            shell.publish(Message::Step(if distance.x < 0.0 { 1 } else { -1 }));
        }
    }
}

impl Widget<Message, Theme, Renderer> for Stage<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(&mut self, _: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node {
        layout::Node::new(limits.max())
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<State>();
        let bounds = layout.bounds();
        let from_middle = |point: Point| point - bounds.center();
        if let Event::Window(window::Event::RedrawRequested(now)) = event
            && self.viewer.is_moving()
        {
            shell.publish(Message::Frame(*now));
            shell.request_redraw();
        }
        match event {
            Event::Window(window::Event::RedrawRequested(_)) if state.size != bounds.size() => {
                state.size = bounds.size();
                shell.publish(Message::StageResized(state.size));
            }
            Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                let Some(point) = cursor.position_over(bounds) else {
                    return;
                };
                let distance = match *delta {
                    mouse::ScrollDelta::Lines { y, .. } => y * 60.0,
                    mouse::ScrollDelta::Pixels { y, .. } => y,
                };
                let factor = (distance.clamp(-180.0, 180.0) * 0.0022).exp();
                shell.publish(Message::ZoomBy(factor, from_middle(point)));
                shell.capture_event();
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let Some(point) = cursor.position_over(bounds) else {
                    return;
                };
                let click = Click::new(point, mouse::Button::Left, state.last_click);
                state.last_click = Some(click);
                if click.kind() == click::Kind::Double && !self.viewer.item.is_video {
                    state.drag = None;
                    shell.publish(Message::ToggleZoom(from_middle(point)));
                } else {
                    state.drag = Some(Drag {
                        finger: None,
                        start: point,
                        last: point,
                        has_moved: false,
                    });
                }
                shell.capture_event();
            }
            Event::Mouse(mouse::Event::CursorMoved { position }) => {
                self.drag_to(state, *position, shell);
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                self.release(state, bounds, shell);
            }
            Event::Touch(touch::Event::FingerPressed { id, position })
                if bounds.contains(*position) && state.drag.is_none() =>
            {
                state.drag = Some(Drag {
                    finger: Some(*id),
                    start: *position,
                    last: *position,
                    has_moved: false,
                });
            }
            Event::Touch(touch::Event::FingerMoved { id, position })
                if state
                    .drag
                    .as_ref()
                    .is_some_and(|drag| drag.finger == Some(*id)) =>
            {
                self.drag_to(state, *position, shell);
            }
            Event::Touch(touch::Event::FingerLifted { id, .. })
                if state
                    .drag
                    .as_ref()
                    .is_some_and(|drag| drag.finger == Some(*id)) =>
            {
                self.release(state, bounds, shell);
            }
            Event::Touch(touch::Event::FingerLost { .. }) => {
                if state.drag.take().is_some_and(|drag| drag.has_moved) && self.viewer.is_zoomed() {
                    shell.publish(Message::PanEnd);
                }
            }
            _ => {}
        }
    }

    fn draw(
        &self,
        _tree: &Tree,
        renderer: &mut Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let offset = bounds.position() - Point::ORIGIN;
        let on_screen = |place: Rectangle| place * (1.0 / self.scale) + offset;
        renderer.with_layer(bounds, |renderer| {
            let background = renderer::Quad {
                bounds,
                ..renderer::Quad::default()
            };
            renderer.fill_quad(background, STAGE_COLOR);
            let whole = |handle: &Handle| Frame {
                handle: handle.clone(),
                place: self.viewer.place(),
            };
            let fit_preview = |handle: &Handle| {
                let target = self.viewer.place();
                let place = match handle {
                    Handle::Rgba { width, height, .. } if *width > 0 && *height > 0 => {
                        let (w, h) = (*width as f32, *height as f32);
                        let fit = (target.width / w).min(target.height / h);
                        let (pw, ph) = ((w * fit).round().max(1.0), (h * fit).round().max(1.0));
                        Rectangle {
                            x: (target.x + (target.width - pw) / 2.0).round(),
                            y: (target.y + (target.height - ph) / 2.0).round(),
                            width: pw,
                            height: ph,
                        }
                    }
                    _ => target,
                };
                Frame {
                    handle: handle.clone(),
                    place,
                }
            };
            let shown = (self.video.as_ref().map(whole))
                .or_else(|| self.viewer.frame())
                .or_else(|| self.preview.as_ref().map(fit_preview));
            let (moved, last) = self.viewer.slide.as_ref().map_or((0.0, None), |slide| {
                let whole = (bounds.width + SLIDE_GAP) * self.scale * slide.direction;
                let moved = (whole * (1.0 - slide.motion.share())).round();
                let last = slide.last.clone().map(|last| (last, moved - whole.round()));
                (moved, last)
            });
            for (frame, moved) in shown.map(|shown| (shown, moved)).into_iter().chain(last) {
                let image = Image {
                    filter_method: FilterMethod::Linear,
                    snap: true,
                    ..Image::new(frame.handle)
                };
                let place = on_screen(frame.place + Vector::new(moved, 0.0));
                renderer.draw_image(image, place, bounds);
            }
        });
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &Renderer,
    ) -> mouse::Interaction {
        let is_dragging = tree.state.downcast_ref::<State>().drag.is_some();
        match (self.viewer.is_zoomed(), is_dragging) {
            (true, true) => mouse::Interaction::Grabbing,
            (true, false) if cursor.is_over(layout.bounds()) => mouse::Interaction::Grab,
            _ => mouse::Interaction::None,
        }
    }
}

impl<'a> From<Stage<'a>> for Element<'a, Message> {
    fn from(stage: Stage<'a>) -> Self {
        Element::new(stage)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn photo(id: u64, width: u32, height: u32) -> TimelineItem {
        TimelineItem {
            id,
            taken_at: 1,
            mtime_ns: 1,
            size_bytes: 1,
            width,
            height,
            is_video: false,
            duration_ms: None,
        }
    }

    fn picture(width: u32, height: u32) -> Picture {
        let colors = |x, y| image::Rgb([(x % 251) as u8, (y % 241) as u8, ((x + y) % 7) as u8]);
        Picture(Arc::new(RgbImage::from_fn(width, height, colors)))
    }

    fn viewer(item: TimelineItem) -> Viewer {
        let mut viewer = Viewer::new(1, item, 1.0);
        viewer.resize(Size::new(1000.0, 800.0), 1.0);
        viewer
    }

    fn sizes(wanted: &[(TimelineItem, ThumbSize)]) -> Vec<(u64, ThumbSize)> {
        wanted.iter().map(|(item, size)| (item.id, *size)).collect()
    }

    #[test]
    fn zooming_keeps_the_spot_under_the_cursor() {
        let mut viewer = viewer(photo(1, 6000, 4000));
        viewer.zoom_to(3.0, Vector::ZERO);
        let at = Vector::new(120.0, -90.0);
        let spot = |zoom: Zoom| (at - zoom.pan) * (1.0 / zoom.scale);
        let before = spot(viewer.zoom);
        viewer.zoom_to(4.5, at);
        let after = spot(viewer.zoom);
        assert!((before.x - after.x).abs() < 0.01 && (before.y - after.y).abs() < 0.01);
    }

    #[test]
    fn a_double_click_zooms_step_by_step_around_the_same_spot() {
        let mut viewer = viewer(photo(1, 6000, 4000));
        let at = Vector::new(120.0, -90.0);
        viewer.toggle_zoom(at);
        assert!(viewer.is_zoomed() && viewer.zoom == FITTED);
        let start = Instant::now();
        let mut last = 0.0;
        for ms in (0..=ZOOM_MS).step_by(8) {
            viewer.tick(start + Duration::from_millis(ms));
            let spot = (at - viewer.zoom.pan) * (1.0 / viewer.zoom.scale);
            assert!((spot.x - at.x).abs() < 0.01 && (spot.y - at.y).abs() < 0.01);
            assert!(viewer.zoom.scale > last);
            last = viewer.zoom.scale;
        }
        assert_eq!(last, TOGGLED_ZOOM);
        assert!(!viewer.is_moving());

        viewer.zoom_smoothly(20.0, at);
        viewer.zoom_smoothly(2.0, at);
        assert_eq!(viewer.target().scale, viewer.highest_zoom());
        viewer.zoom_to(1.5, at);
        assert_eq!((viewer.zoom.scale, viewer.is_moving()), (1.5, false));
    }

    #[test]
    fn a_long_screenshot_can_be_read() {
        let mut viewer = viewer(photo(1, 1080, 20_000));
        viewer.zoom_to(1000.0, Vector::ZERO);
        let shown = viewer.place().width;
        assert!((shown - 2160.0).abs() < 1.0, "{shown}");
    }

    #[test]
    fn turning_a_page_ends_after_its_time() {
        let mut viewer = viewer(photo(1, 300, 200));
        viewer.slide_to(2, photo(2, 300, 200));
        let start = Instant::now();
        viewer.tick(start);
        assert!(viewer.is_moving());
        viewer.tick(start + Duration::from_millis(SLIDE_MS));
        assert!(!viewer.is_moving());
    }

    #[test]
    fn a_photo_can_not_be_dragged_off_the_stage() {
        let mut viewer = viewer(photo(1, 6000, 4000));
        viewer.pan_by(Vector::new(500.0, 500.0));
        assert_eq!(viewer.zoom.pan, Vector::ZERO);
        viewer.zoom_to(2.0, Vector::ZERO);
        viewer.pan_by(Vector::new(1e6, -1e6));
        let place = viewer.place();
        assert!(place.x.abs() <= 1.0 && place.width >= 1000.0);
        assert!((place.y + place.height - 800.0).abs() <= 1.0);
        viewer.zoom_to(0.0, Vector::ZERO);
        assert_eq!(viewer.zoom, FITTED);
    }

    #[test]
    fn small_photos_are_not_enlarged_at_first() {
        let place = viewer(photo(1, 200, 100)).place();
        assert_eq!((place.x, place.y), (400.0, 350.0));
        assert_eq!((place.width, place.height), (200.0, 100.0));
    }

    #[test]
    fn loads_the_neighbours_and_only_as_much_of_the_original_as_is_shown() {
        let mut viewer = viewer(photo(1, 6000, 4000));
        let neighbours = [Some(photo(2, 6000, 4000)), None];
        let first = viewer.wanted(neighbours);
        assert_eq!(sizes(&first), [(1, ThumbSize::Lg)]);

        viewer.loaded(photo(1, 6000, 4000), ThumbSize::Lg, Ok(picture(1600, 1067)));
        let second = viewer.wanted(neighbours);
        assert_eq!(sizes(&second), [(2, ThumbSize::Lg)]);

        viewer.loaded(photo(2, 6000, 4000), ThumbSize::Lg, Ok(picture(1600, 1067)));
        assert!(viewer.wanted(neighbours).is_empty());

        for (zoom, edge) in [(2.0, 2048), (5.0, 5120), (6.0, 6000), (2.0, 2048)] {
            viewer.zoom_to(zoom, Vector::ZERO);
            let size = ThumbSize::Original(edge);
            assert_eq!(sizes(&viewer.wanted(neighbours)), [(1, size)]);
            viewer.loaded(photo(1, 6000, 4000), size, Ok(picture(edge, edge / 2)));
            assert!(viewer.wanted(neighbours).is_empty());
        }
        viewer.zoom_to(1.0, Vector::ZERO);
        assert!(viewer.wanted(neighbours).is_empty() && viewer.original.is_none());

        viewer.show(2, photo(2, 6000, 4000));
        assert_eq!(sizes(&viewer.wanted([None, None])), []);
        // The preview of the photo just left is kept, it is still in the cache.
        assert_eq!(viewer.previews.len(), 2);
    }

    #[test]
    fn the_preview_cache_evicts_the_oldest_photos_first() {
        let mut cache = PreviewCache::default();
        let last = MAX_PREVIEW_ENTRIES as u64 + 1;
        for id in 0..=last {
            cache.insert((id, 1, 1), picture(64, 64));
        }
        cache.trim(&[(0, 1, 1)]);
        assert_eq!(cache.len(), MAX_PREVIEW_ENTRIES);
        assert!(cache.contains_key(&(0, 1, 1)));
        assert!(!cache.contains_key(&(1, 1, 1)));
        assert!(!cache.contains_key(&(2, 1, 1)));
        assert!(cache.contains_key(&(last, 1, 1)));
    }

    #[test]
    fn a_rotated_picture_is_not_stretched_to_stale_metadata() {
        let item = photo(1, 16320, 12240);
        let mut viewer = viewer(item);
        viewer.loaded(item, ThumbSize::Lg, Ok(picture(1200, 1600)));
        let place = viewer.place();
        assert!(place.width < place.height, "{place:?}");
        assert!(
            (place.width / place.height - 0.75).abs() < 0.001,
            "{place:?}"
        );
    }

    #[test]
    fn a_picture_that_cannot_be_loaded_is_tried_once() {
        let (shown, next) = (photo(1, 6000, 4000), photo(2, 6000, 4000));
        let mut viewer = viewer(shown);
        viewer.loaded(next, ThumbSize::Lg, Err("broken".to_owned()));
        let wanted = viewer.wanted([Some(next), None]);
        assert_eq!(sizes(&wanted), [(1, ThumbSize::Lg)]);
        viewer.show(2, next);
        assert_eq!(viewer.error(), Some("broken"));
        assert!(!viewer.is_loading());
        viewer.retry_failed();
        assert_eq!(sizes(&viewer.wanted([None, None])), [(2, ThumbSize::Lg)]);
    }

    #[test]
    fn an_edited_photo_is_a_new_picture() {
        let old = photo(1, 300, 200);
        let mut viewer = viewer(old);
        viewer.loaded(old, ThumbSize::Lg, Ok(picture(300, 200)));
        let before = viewer.frame().unwrap().handle.id();
        let edited = TimelineItem { mtime_ns: 2, ..old };
        viewer.show(1, edited);
        assert_eq!(sizes(&viewer.wanted([None, None])), [(1, ThumbSize::Lg)]);
        viewer.loaded(edited, ThumbSize::Lg, Ok(picture(300, 200)));
        assert_ne!(viewer.frame().unwrap().handle.id(), before);

        let resized_same_mtime = TimelineItem {
            size_bytes: 2,
            ..edited
        };
        viewer.show(1, resized_same_mtime);
        assert_eq!(sizes(&viewer.wanted([None, None])), [(1, ThumbSize::Lg)]);
    }

    #[test]
    fn a_late_answer_for_another_photo_is_not_shown() {
        let mut viewer = viewer(photo(1, 6000, 4000));
        viewer.show(2, photo(2, 6000, 4000));
        let size = ThumbSize::Original(2048);
        viewer.loaded(photo(1, 6000, 4000), size, Ok(picture(60, 40)));
        viewer.loaded(photo(1, 6000, 4000), ThumbSize::Lg, Err("gone".to_owned()));
        assert!(viewer.picture().is_none() && viewer.error().is_none());
        viewer.loaded(
            photo(2, 6000, 4000),
            ThumbSize::Lg,
            Err("broken".to_owned()),
        );
        assert_eq!(viewer.error(), Some("broken"));
    }

    #[test]
    fn only_the_visible_part_is_drawn_in_screen_pixels() {
        let mut viewer = viewer(photo(1, 3000, 2000));
        viewer.loaded(photo(1, 3000, 2000), ThumbSize::Lg, Ok(picture(3000, 2000)));
        viewer.zoom_to(3.0, Vector::ZERO);
        let frame = viewer.frame().unwrap();
        assert_eq!(frame.place, Rectangle::with_size(Size::new(1000.0, 800.0)));
        let Handle::Rgba {
            width,
            height,
            pixels,
            ..
        } = &frame.handle
        else {
            panic!("not in pixels");
        };
        assert_eq!((*width, *height), (1000, 800));
        assert_eq!(pixels.len(), 1000 * 800 * 4);
        let again = viewer.frame().unwrap();
        assert_eq!(again.handle.id(), frame.handle.id());
    }

    #[test]
    fn panning_reuses_the_cached_frame_until_released() {
        let mut viewer = viewer(photo(1, 3000, 2000));
        viewer.loaded(photo(1, 3000, 2000), ThumbSize::Lg, Ok(picture(3000, 2000)));
        viewer.zoom_to(3.0, Vector::ZERO);
        viewer.pan_by(Vector::new(20.0, 15.0));
        let first = viewer.frame().unwrap();
        viewer.pan_by(Vector::new(15.0, -10.0));
        let second = viewer.frame().unwrap();
        assert_eq!(second.handle.id(), first.handle.id());
        viewer.end_pan();
        let settled = viewer.frame().unwrap();
        assert_eq!(
            settled.place,
            Rectangle::with_size(Size::new(1000.0, 800.0))
        );
        assert_ne!(settled.handle.id(), first.handle.id());
    }

    #[test]
    fn the_bands_of_a_photo_have_no_seams() {
        let source = picture(611, 407);
        for (scale, height) in [(0.37, 151), (1.0, 407), (2.63, 1070)] {
            let size = Size::new((611.0 * scale as f32).floor(), height as f32);
            let place = Rectangle::with_size(size);
            let frame = cut_out(&source.0, place, place, size, FilterType::CatmullRom).unwrap();
            let Handle::Rgba { pixels, .. } = &frame.handle else {
                panic!("not in pixels");
            };
            let size = (size.width as u32, height);
            let whole = resized(
                &source.0,
                size,
                ResizeOptions::new(),
                FilterType::CatmullRom,
            );
            let whole = whole.unwrap();
            for (drawn, expected) in pixels.as_chunks::<4>().0.iter().zip(whole.pixels()) {
                let is_same = |at: usize| drawn[at].abs_diff(expected.0[at]) <= 2;
                assert!((0..3).all(is_same), "{drawn:?} {expected:?} at {scale}");
            }
        }
    }

    #[test]
    fn a_photo_dragged_to_its_edge_is_cut_out_exactly() {
        let source = picture(400, 300);
        let place = Rectangle::new(Point::new(-300.0, -250.0), Size::new(400.0, 300.0));
        let frame = cut_out(
            &source.0,
            place,
            place,
            Size::new(640.0, 480.0),
            FilterType::CatmullRom,
        )
        .unwrap();
        assert_eq!(frame.place, Rectangle::with_size(Size::new(100.0, 50.0)));
        let Handle::Rgba { pixels, .. } = &frame.handle else {
            panic!("not in pixels");
        };
        let [r, g, b] = source.0.get_pixel(300, 250).0;
        assert_eq!(pixels[..4], [r, g, b, 255]);
        let gone = Rectangle::new(Point::new(700.0, 0.0), Size::new(40.0, 30.0));
        assert!(
            cut_out(
                &source.0,
                gone,
                gone,
                Size::new(640.0, 480.0),
                FilterType::CatmullRom
            )
            .is_none()
        );
    }
}
