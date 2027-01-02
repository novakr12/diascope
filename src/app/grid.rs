use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::time::Instant;

use iced::advanced::graphics::core::touch;
use iced::advanced::image::{FilterMethod, Image, Renderer as _};
use iced::advanced::renderer::{Quad, Renderer as _};
use iced::advanced::text::{self, Renderer as _, Text};
use iced::advanced::widget::{Tree, tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, renderer};
use iced::{
    Border, Color, Element, Event, Font, Length, Point, Rectangle, Renderer, Size, Theme, Vector,
    alignment, keyboard, mouse, window,
};

use super::Message;
use super::format;
use super::glide::{Glide, PIXELS_PER_LINE};
use super::theme::Palette;
use super::thumbnails::{Thumbnails, size_in_pixels};
use super::timeline::{DAY_HEAD, Day, MONTH_TITLE, Tile, Timeline};

pub const SCROLLBAR_WIDTH: f32 = 14.0;
const SMALLEST_KNOB: f32 = 40.0;
const TAP_DISTANCE: f32 = 8.0;

pub struct Grid<'a> {
    pub timeline: &'a Timeline,
    pub thumbnails: &'a Thumbnails,
    pub scroll: f64,
    pub scale: f32,
    pub selected: Option<usize>,
    pub multi_selected: &'a HashSet<u64>,
    pub starred: &'a HashSet<u64>,
    pub away: Option<u64>,
    pub palette: Palette,
}

#[derive(Default)]
struct State {
    glide: Glide,
    place: Rectangle,
    hovered: Option<usize>,
    grab: Option<f32>,
    finger: Option<Finger>,
    modifiers: keyboard::Modifiers,
}

struct Finger {
    id: touch::Finger,
    start: Point,
    last: Point,
    is_scrolling: bool,
}

impl Grid<'_> {
    fn knob(&self, bounds: Rectangle) -> Option<Rectangle> {
        let visible = f64::from(bounds.height);
        let total = self.timeline.height;
        if total <= visible {
            return None;
        }
        let height = ((visible / total) as f32 * bounds.height).max(SMALLEST_KNOB);
        let share = (self.scroll / (total - visible)).clamp(0.0, 1.0) as f32;
        Some(Rectangle {
            x: bounds.x + bounds.width - SCROLLBAR_WIDTH,
            y: bounds.y + share * (bounds.height - height),
            width: SCROLLBAR_WIDTH,
            height,
        })
    }

    fn scroll_of_knob(&self, top: f32, bounds: Rectangle, knob: Rectangle) -> f64 {
        let share = (top - bounds.y) / (bounds.height - knob.height).max(1.0);
        f64::from(share.clamp(0.0, 1.0)) * (self.timeline.height - f64::from(bounds.height))
    }

    fn tile_under(&self, point: Point, bounds: Rectangle) -> Option<usize> {
        let y = point.y - bounds.y;
        let is_covered = y < DAY_HEAD && self.sticky_day().is_some();
        (bounds.contains(point) && !is_covered)
            .then(|| {
                self.timeline
                    .tile_at(point.x - bounds.x, self.scroll + f64::from(y))
            })
            .flatten()
            .map(|tile| tile.index)
    }

    fn sticky_day(&self) -> Option<&Day> {
        let day = self
            .timeline
            .days_between(self.scroll, self.scroll)
            .first()?;
        (day.head_top() < self.scroll).then_some(day)
    }

    fn snapped(&self, tile: &Tile, bounds: Rectangle) -> Rectangle {
        let (width, height) = size_in_pixels(tile, self.scale);
        let pixel = |position: f32| (position * self.scale).round() / self.scale;
        Rectangle {
            x: pixel(bounds.x + tile.x),
            y: pixel(bounds.y + (tile.top - self.scroll) as f32),
            width: width as f32 / self.scale,
            height: height as f32 / self.scale,
        }
    }

    fn draw_day(&self, renderer: &mut Renderer, day: &Day, y: f32, bounds: Rectangle) {
        let taken_at = self.timeline.items[day.items.start].taken_at;
        let line = |y, height| Rectangle {
            x: bounds.x + 2.0,
            y,
            width: bounds.width - SCROLLBAR_WIDTH,
            height,
        };
        let label = format::day_label(taken_at);
        let count_x = 8.0 + width_of(&label, 12.5, semibold());
        let head = line(y, DAY_HEAD);
        write(
            renderer,
            label,
            12.5,
            semibold(),
            self.palette.muted,
            head,
            bounds,
        );
        let count = Rectangle {
            x: head.x + count_x,
            ..head
        };
        let number = format::count(day.items.len());
        write(
            renderer,
            number,
            11.0,
            Font::DEFAULT,
            self.palette.faint,
            count,
            bounds,
        );
    }

    fn is_away(&self, tile: &Tile) -> bool {
        self.away == Some(self.timeline.items[tile.index].id)
    }

    fn draw_tile(&self, renderer: &mut Renderer, tile: &Tile, place: Rectangle, bounds: Rectangle) {
        let item = &self.timeline.items[tile.index];
        let thumbnail = self.thumbnails.get(item.id);
        let Some(thumbnail) = thumbnail.filter(|_| !self.is_away(tile)) else {
            renderer.fill_quad(quad(place), self.palette.tile);
            return;
        };
        let image = Image {
            handle: thumbnail.handle.clone(),
            filter_method: FilterMethod::Linear,
            rotation: 0.0.into(),
            border_radius: 0.0.into(),
            opacity: 1.0,
            snap: true,
        };
        renderer.draw_image(image, place, bounds);
    }

    fn draw_video_badge(&self, renderer: &mut Renderer, tile: &Tile, place: Rectangle) {
        let badge = Color::from_rgba8(12, 12, 14, 0.62);
        let circle = Rectangle {
            x: place.center_x() - 18.0,
            y: place.center_y() - 18.0,
            width: 36.0,
            height: 36.0,
        };
        renderer.fill_quad(rounded(circle, 18.0), badge);
        let play = super::icons::handle(super::icons::Icon::Play, 18.0, self.scale, Color::WHITE);
        let spot = Rectangle {
            x: circle.x + 9.0,
            y: circle.y + 9.0,
            width: 18.0,
            height: 18.0,
        };
        renderer.draw_image(Image::new(play), spot, place);

        let Some(duration) = self.timeline.items[tile.index]
            .duration_ms
            .filter(|ms| *ms > 0)
        else {
            return;
        };
        let label = format::duration(duration.into());
        let width = width_of(&label, 10.5, Font::DEFAULT) + 12.0;
        if place.width < width + 12.0 || place.height < 52.0 {
            return;
        }
        let pill = Rectangle {
            x: (place.x + place.width - width - 6.0).max(place.x + 4.0),
            y: place.y + place.height - 24.0,
            width,
            height: 18.0,
        };
        renderer.fill_quad(rounded(pill, 9.0), badge);
        let spot = Rectangle {
            x: pill.x + 6.0,
            ..pill
        };
        write(
            renderer,
            label,
            10.5,
            Font::DEFAULT,
            Color::WHITE,
            spot,
            place,
        );
    }
}

fn semibold() -> Font {
    Font {
        weight: iced::font::Weight::Semibold,
        ..Font::DEFAULT
    }
}

fn quad(bounds: Rectangle) -> Quad {
    rounded(bounds, 0.0)
}

fn rounded(bounds: Rectangle, radius: f32) -> Quad {
    Quad {
        bounds,
        border: Border::default().rounded(radius),
        ..Quad::default()
    }
}

fn line_of(content: String, size: f32, font: Font, bounds: Size) -> Text {
    Text {
        content,
        bounds,
        size: size.into(),
        line_height: text::LineHeight::default(),
        font,
        align_x: text::Alignment::Left,
        align_y: alignment::Vertical::Center,
        shaping: text::Shaping::Basic,
        wrapping: text::Wrapping::None,
    }
}

fn width_of(content: &str, size: f32, font: Font) -> f32 {
    use iced::advanced::text::Paragraph as _;
    thread_local! {
        static WIDTHS: RefCell<HashMap<(String, u32, bool), f32>> =
            RefCell::new(HashMap::new());
    }
    let key = (
        content.to_owned(),
        size.to_bits(),
        font.weight == iced::font::Weight::Semibold,
    );
    if let Some(width) = WIDTHS.with(|cache| cache.borrow().get(&key).copied()) {
        return width;
    }
    let line = line_of(content.to_owned(), size, font, Size::INFINITE);
    let width = <Renderer as text::Renderer>::Paragraph::with_text(line.as_ref()).min_width();
    WIDTHS.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.len() > 512 {
            cache.clear();
        }
        cache.insert(key, width);
    });
    width
}

fn write(
    renderer: &mut Renderer,
    content: String,
    size: f32,
    font: Font,
    color: Color,
    place: Rectangle,
    clip: Rectangle,
) {
    let line = line_of(content, size, font, place.size());
    renderer.fill_text(line, Point::new(place.x, place.center_y()), color, clip);
}

impl Widget<Message, Theme, Renderer> for Grid<'_> {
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
        match event {
            Event::Window(window::Event::RedrawRequested(now)) => {
                if state.place != bounds {
                    state.place = bounds;
                    shell.publish(Message::GridResized(bounds));
                }
                if state.glide.active() {
                    shell.publish(Message::ScrollBy(-state.glide.tick(*now)));
                    shell.request_redraw();
                }
            }
            Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
                state.modifiers = *modifiers;
            }
            Event::Keyboard(keyboard::Event::KeyPressed { .. }) => state.glide.stop(),
            Event::Mouse(mouse::Event::WheelScrolled { delta }) if cursor.is_over(bounds) => {
                match *delta {
                    mouse::ScrollDelta::Lines { y, .. } if y.fract() == 0.0 => {
                        state.glide.add(y * PIXELS_PER_LINE, Instant::now());
                        shell.request_redraw();
                    }
                    mouse::ScrollDelta::Lines { y, .. } => {
                        state.glide.stop();
                        shell.publish(Message::ScrollBy(-y * PIXELS_PER_LINE));
                    }
                    mouse::ScrollDelta::Pixels { y, .. } => {
                        state.glide.stop();
                        shell.publish(Message::ScrollBy(-y));
                    }
                }
                shell.capture_event();
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                state.glide.stop();
                let Some(point) = cursor.position_over(bounds) else {
                    return;
                };
                let knob = self.knob(bounds);
                if let Some(knob) = knob.filter(|knob| point.x >= knob.x) {
                    let grab = if knob.contains(point) {
                        point.y - knob.y
                    } else {
                        knob.height / 2.0
                    };
                    state.grab = Some(grab);
                    let scroll = self.scroll_of_knob(point.y - grab, bounds, knob);
                    shell.publish(Message::ScrollTo(scroll));
                    shell.capture_event();
                } else if let Some(index) = self.tile_under(point, bounds) {
                    if state.modifiers.command()
                        || state.modifiers.shift()
                        || !self.multi_selected.is_empty()
                    {
                        shell.publish(Message::SelectTile(
                            index,
                            state.modifiers.command(),
                            state.modifiers.shift(),
                        ));
                    } else {
                        shell.publish(Message::Open(index));
                    }
                    shell.capture_event();
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => state.grab = None,
            Event::Mouse(mouse::Event::CursorMoved { .. } | mouse::Event::CursorLeft) => {
                if let (Some(grab), Some(point), Some(knob)) =
                    (state.grab, cursor.position(), self.knob(bounds))
                {
                    let scroll = self.scroll_of_knob(point.y - grab, bounds, knob);
                    shell.publish(Message::ScrollTo(scroll));
                    shell.capture_event();
                }
            }
            // Something drawn over the grid took the finger.
            Event::Touch(touch::Event::FingerPressed { .. }) if cursor.is_levitating() => {}
            Event::Touch(event) => self.touched(state, *event, bounds, shell),
            _ => {}
        }

        let hovered = cursor
            .position()
            .filter(|point| {
                state.grab.is_none() && point.x < bounds.x + bounds.width - SCROLLBAR_WIDTH
            })
            .and_then(|point| self.tile_under(point, bounds));
        if hovered != state.hovered {
            state.hovered = hovered;
            shell.request_redraw();
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_ref::<State>();
        let bounds = layout.bounds();
        let (from, to) = (self.scroll, self.scroll + f64::from(bounds.height));
        let place_of = |top: f64| bounds.y + (top - self.scroll) as f32;
        let tiles: Vec<(Tile, Rectangle)> = self
            .timeline
            .rows_between(from, to)
            .iter()
            .flat_map(|row| self.timeline.tiles(row))
            .map(|tile| (tile, self.snapped(&tile, bounds)))
            .collect();

        renderer.with_layer(bounds, |renderer| {
            for day in self.timeline.days_between(from, to) {
                if day.has_month_title {
                    let title = Rectangle {
                        x: bounds.x + 2.0,
                        y: place_of(day.top),
                        width: bounds.width,
                        height: MONTH_TITLE,
                    };
                    let month = format::month_label(self.timeline.items[day.items.start].taken_at);
                    write(
                        renderer,
                        month,
                        15.5,
                        semibold(),
                        self.palette.text,
                        title,
                        bounds,
                    );
                }
                self.draw_day(renderer, day, place_of(day.head_top()), bounds);
            }
            for (tile, place) in &tiles {
                self.draw_tile(renderer, tile, *place, bounds);
            }
        });

        renderer.with_layer(bounds, |renderer| {
            for (tile, place) in tiles.iter().filter(|(tile, _)| !self.is_away(tile)) {
                if self.timeline.items[tile.index].is_video {
                    self.draw_video_badge(renderer, tile, *place);
                }
                let id = self.timeline.items[tile.index].id;
                if self.starred.contains(&id) {
                    let badge = Rectangle {
                        x: place.x + place.width - 14.0,
                        y: place.y + 6.0,
                        width: 8.0,
                        height: 8.0,
                    };
                    renderer.fill_quad(
                        Quad {
                            bounds: badge,
                            border: Border {
                                radius: 4.0.into(),
                                width: 1.0,
                                color: Color::from_rgba(0.0, 0.0, 0.0, 0.55),
                            },
                            ..Quad::default()
                        },
                        Color::from_rgb8(0xFB, 0xBF, 0x24),
                    );
                }
                let ring = if self.multi_selected.contains(&id) || self.selected == Some(tile.index)
                {
                    Some((3.0, self.palette.focus))
                } else {
                    (state.hovered == Some(tile.index)).then_some((2.0, self.palette.ring))
                };
                if let Some((width, color)) = ring {
                    let border = Border::default().width(width).color(color);
                    let outline = Quad {
                        border,
                        ..quad(*place)
                    };
                    renderer.fill_quad(outline, Color::TRANSPARENT);
                }
            }
        });

        renderer.with_layer(bounds, |renderer| {
            if let Some(day) = self.sticky_day() {
                let last = self.timeline.row_of(day.items.end - 1);
                let end = last.map_or(0.0, |row| row.top + f64::from(row.height));
                let y = place_of(end - f64::from(DAY_HEAD)).min(bounds.y);
                let head = Rectangle {
                    y,
                    width: bounds.width - SCROLLBAR_WIDTH,
                    height: DAY_HEAD,
                    ..bounds
                };
                renderer.fill_quad(quad(head), self.palette.surface);
                self.draw_day(renderer, day, y, bounds);
            }
            if let Some(knob) = self.knob(bounds) {
                let bar = Rectangle {
                    x: knob.x + 4.0,
                    y: knob.y + 2.0,
                    width: 6.0,
                    height: knob.height - 4.0,
                };
                let color = if state.grab.is_some() {
                    self.palette.muted
                } else {
                    self.palette.scrollbar
                };
                renderer.fill_quad(rounded(bar, 3.0), color);
            }
        });
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        _layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &Renderer,
    ) -> mouse::Interaction {
        match tree.state.downcast_ref::<State>().hovered {
            Some(_) => mouse::Interaction::Pointer,
            None => mouse::Interaction::None,
        }
    }
}

impl Grid<'_> {
    fn touched(
        &self,
        state: &mut State,
        event: touch::Event,
        bounds: Rectangle,
        shell: &mut Shell<'_, Message>,
    ) {
        match event {
            touch::Event::FingerPressed { id, position } if bounds.contains(position) => {
                state.glide.stop();
                state.finger = Some(Finger {
                    id,
                    start: position,
                    last: position,
                    is_scrolling: false,
                });
            }
            touch::Event::FingerMoved { id, position } => {
                let Some(finger) = state.finger.as_mut().filter(|finger| finger.id == id) else {
                    return;
                };
                finger.is_scrolling |= position.distance(finger.start) > TAP_DISTANCE;
                if finger.is_scrolling {
                    let Vector { y, .. } = finger.last - position;
                    finger.last = position;
                    shell.publish(Message::ScrollBy(y));
                }
            }
            touch::Event::FingerLifted { id, position } => {
                let Some(finger) = state.finger.take_if(|finger| finger.id == id) else {
                    return;
                };
                if !finger.is_scrolling
                    && let Some(index) = self.tile_under(position, bounds)
                {
                    shell.publish(Message::Open(index));
                }
            }
            touch::Event::FingerLost { .. } => state.finger = None,
            touch::Event::FingerPressed { .. } => {}
        }
    }
}

impl<'a> From<Grid<'a>> for Element<'a, Message> {
    fn from(grid: Grid<'a>) -> Self {
        Element::new(grid)
    }
}
