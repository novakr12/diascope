use iced::advanced::graphics::core::touch;
use iced::advanced::image::Renderer as _;
use iced::advanced::renderer::{Quad, Renderer as _};
use iced::advanced::text::{self, Renderer as _, Text};
use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, renderer};
use iced::{
    Border, Color, Element, Event, Font, Length, Point, Rectangle, Renderer, Size, Theme,
    alignment, mouse,
};

use super::semibold;
use crate::app::Message;
use crate::app::folders::Row;
use crate::app::icons::{self, Icon};
use crate::app::theme::Palette;

const ROW_HEIGHT: f32 = 30.0;
const SIDE: f32 = 8.0;
const INDENT: f32 = 14.0;
const DEEPEST_INDENT: usize = 8;
const ARROW: f32 = 12.0;
const ARROW_AREA: f32 = 26.0;
const DIGIT: f32 = 6.6;
const TAP_DISTANCE: f32 = 8.0;
const UNWRAPPED: Size = Size::new(1e5, ROW_HEIGHT);

pub struct FolderList<'a> {
    pub rows: &'a [Row],
    pub selected: Option<&'a str>,
    pub scale: f32,
    pub palette: Palette,
}

#[derive(Default)]
struct State {
    hovered: Option<usize>,
    pressed: Option<Press>,
}

struct Press {
    row: usize,
    finger: Option<Point>,
}

fn indent_of(row: &Row) -> f32 {
    row.depth.min(DEEPEST_INDENT) as f32 * INDENT
}

impl FolderList<'_> {
    fn place(&self, index: usize, bounds: Rectangle) -> Rectangle {
        Rectangle {
            x: bounds.x + SIDE,
            y: bounds.y + index as f32 * ROW_HEIGHT,
            width: bounds.width - 2.0 * SIDE,
            height: ROW_HEIGHT,
        }
    }

    fn row_under(&self, cursor: mouse::Cursor, bounds: Rectangle) -> Option<usize> {
        let point = cursor.position_in(bounds)?;
        let index = (point.y / ROW_HEIGHT) as usize;
        (index < self.rows.len()).then_some(index)
    }

    fn message(&self, index: usize, cursor: mouse::Cursor, bounds: Rectangle) -> Message {
        let row = &self.rows[index];
        let arrow_end = self.place(index, bounds).x + indent_of(row) + ARROW_AREA;
        let is_on_arrow = cursor.position().is_some_and(|point| point.x < arrow_end);
        if row.has_children && is_on_arrow {
            Message::ToggleFolder(row.path.clone())
        } else {
            Message::SelectFolder((!row.path.is_empty()).then(|| row.path.clone()))
        }
    }

    fn names_end(&self, bounds: Rectangle) -> f32 {
        let widest_count = self.rows.first().map_or(0, |root| root.count.len());
        bounds.x + bounds.width - 2.0 * SIDE - widest_count as f32 * DIGIT - 8.0
    }

    fn is_selected(&self, row: &Row) -> bool {
        self.selected.unwrap_or_default() == row.path
    }

    fn draw_row(&self, renderer: &mut Renderer, row: &Row, is_hovered: bool, place: Rectangle) {
        let background = match (self.is_selected(row), is_hovered) {
            (true, _) => self.palette.hover,
            (false, true) => self.palette.raised,
            (false, false) => Color::TRANSPARENT,
        };
        let pill = Quad {
            bounds: Rectangle {
                y: place.y + 1.0,
                height: place.height - 2.0,
                ..place
            },
            border: Border::default().rounded(7.0),
            ..Quad::default()
        };
        renderer.fill_quad(pill, background);
        if row.has_children {
            let icon = if row.is_expanded {
                Icon::ChevronDown
            } else {
                Icon::ChevronRight
            };
            let at = Point::new(
                place.x + indent_of(row) + 8.0,
                place.center_y() - ARROW / 2.0,
            );
            let (image, spot) = icons::place(icon, ARROW, self.scale, self.palette.faint, at);
            renderer.draw_image(image, spot, place);
        }
        let count = line_of(&row.count, 11.0, Font::DEFAULT, text::Alignment::Right);
        let at = Point::new(place.x + place.width - SIDE, place.center_y());
        renderer.fill_text(count, at, self.palette.muted, place);
    }

    fn draw_name(&self, renderer: &mut Renderer, row: &Row, is_hovered: bool, place: Rectangle) {
        let (font, color) = match (self.is_selected(row), is_hovered) {
            (true, _) => (semibold(), self.palette.text),
            (false, true) => (Font::DEFAULT, self.palette.text),
            (false, false) => (Font::DEFAULT, self.palette.muted),
        };
        let name = line_of(&row.name, 12.5, font, text::Alignment::Left);
        let at = Point::new(place.x + indent_of(row) + ARROW_AREA, place.center_y());
        renderer.fill_text(name, at, color, place);
    }
}

fn line_of(content: &str, size: f32, font: Font, align_x: text::Alignment) -> Text {
    Text {
        content: content.to_owned(),
        bounds: UNWRAPPED,
        size: size.into(),
        line_height: text::LineHeight::default(),
        font,
        align_x,
        align_y: alignment::Vertical::Center,
        shaping: text::Shaping::Auto,
        wrapping: text::Wrapping::None,
    }
}

impl Widget<Message, Theme, Renderer> for FolderList<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Shrink)
    }

    fn layout(&mut self, _: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node {
        let height = self.rows.len() as f32 * ROW_HEIGHT + SIDE;
        layout::Node::new(Size::new(limits.max().width, height))
    }

    fn operate(
        &mut self,
        _tree: &mut Tree,
        layout: Layout<'_>,
        _renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        for (index, row) in self.rows.iter().enumerate() {
            operation.text(None, self.place(index, layout.bounds()), &row.name);
        }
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
        let hovered = self.row_under(cursor, bounds);
        if hovered != state.hovered {
            state.hovered = hovered;
            shell.request_redraw();
        }
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                state.pressed = hovered.map(|row| Press { row, finger: None });
            }
            Event::Touch(touch::Event::FingerPressed { position, .. }) => {
                let finger = Some(*position);
                state.pressed = hovered.map(|row| Press { row, finger });
            }
            Event::Touch(touch::Event::FingerMoved { position, .. }) => {
                state.pressed.take_if(|press| {
                    press
                        .finger
                        .is_some_and(|start| start.distance(*position) > TAP_DISTANCE)
                });
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
            | Event::Touch(touch::Event::FingerLifted { .. }) => {
                if let Some(Press { row, .. }) = state.pressed.take()
                    && hovered == Some(row)
                {
                    shell.publish(self.message(row, cursor, bounds));
                    shell.capture_event();
                }
            }
            Event::Touch(touch::Event::FingerLost { .. }) => state.pressed = None,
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
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let hovered = self.row_under(cursor, bounds);
        let first = ((viewport.y - bounds.y) / ROW_HEIGHT).max(0.0) as usize;
        let last = ((viewport.y + viewport.height - bounds.y) / ROW_HEIGHT).ceil() as usize;
        let shown = || {
            (first..last.min(self.rows.len())).map(|index| {
                (
                    &self.rows[index],
                    hovered == Some(index),
                    self.place(index, bounds),
                )
            })
        };
        for (row, is_hovered, place) in shown() {
            self.draw_row(renderer, row, is_hovered, place);
        }
        let names = Rectangle {
            width: self.names_end(bounds) - viewport.x,
            ..*viewport
        };
        renderer.with_layer(names, |renderer| {
            for (row, is_hovered, place) in shown() {
                self.draw_name(renderer, row, is_hovered, place);
            }
        });
    }

    fn mouse_interaction(
        &self,
        _tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &Renderer,
    ) -> mouse::Interaction {
        match self.row_under(cursor, layout.bounds()) {
            Some(_) => mouse::Interaction::Pointer,
            None => mouse::Interaction::None,
        }
    }
}

impl<'a> From<FolderList<'a>> for Element<'a, Message> {
    fn from(list: FolderList<'a>) -> Self {
        Element::new(list)
    }
}
