mod folder_list;
mod photo;
mod share_panel;
mod sidebar;
#[cfg(test)]
mod tests;
mod top_bar;

use std::time::Duration;

use diascope::share::qr_modules;
use iced::widget::image::Handle;
use iced::widget::scrollable::{Direction, Scrollbar};
use iced::widget::text::{LineHeight, Wrapping};
use iced::widget::tooltip::Position;
use iced::widget::{
    Scrollable, Space, button, column, container, row, scrollable, stack, text, tooltip,
};
use iced::{Alignment, Color, Element, Font, Length, font};

use super::flight::Flying;
use super::grid::Grid;
use super::icons::{Icon, symbol};
use super::theme::{self, Palette};
use super::viewer::Viewer;
use super::{App, Load, Message, format};

const COMPACT_WINDOW: f32 = 900.0;
pub const PHOTO_BAR: f32 = 56.0;
const QR_CODE_SIZE: usize = 212;
const QUIET_ZONE: usize = 4;
const TIP_DELAY: Duration = Duration::from_millis(400);

struct Notice<'a> {
    title: &'static str,
    text: String,
    action: Option<(&'a str, Message)>,
}

impl App {
    pub(super) fn view(&self) -> Element<'_, Message> {
        let page = match &self.viewer {
            Some(viewer) if self.flight.is_none() => self.photo_page(viewer),
            _ => self.library_page(),
        };
        let flying = self.flight.as_ref().map(|flight| Flying {
            flight,
            picture: self
                .viewer
                .as_ref()
                .and_then(Viewer::preview)
                .or(flight.picture.as_ref()),
            tile: self.flying_tile(),
            scale: self.scale,
        });
        stack![page, flying, self.toast()].into()
    }

    fn is_compact(&self) -> bool {
        self.size.width < COMPACT_WINDOW
    }

    fn library_page(&self) -> Element<'_, Message> {
        let palette = self.palette();
        let sidebar = self.has_sidebar().then(|| self.sidebar());
        let grid = Grid {
            timeline: &self.timeline,
            thumbnails: &self.thumbnails,
            scroll: self.scroll,
            scale: self.scale,
            selected: self.selected,
            away: self.flight.as_ref().map(|flight| flight.id),
            palette,
        };
        let notice = self.timeline.items.is_empty().then(|| self.notice());
        let photos = container(stack![grid, notice]).padding(iced::padding::left(14));
        let library = column![self.top_bar(), rule(palette), row![sidebar, photos]];
        stack![library, self.share.is_open.then(|| self.share_layer())].into()
    }

    fn describe_empty_grid(&self) -> Notice<'_> {
        let (title, text, action) = match &self.load {
            Load::Loading => ("Loading library…", String::new(), None),
            Load::Failed(err) => (
                "Could not load the library",
                err.clone(),
                Some(("Try again", Message::Retry)),
            ),
            Load::Ready if self.is_filtered() => (
                "No matches",
                "Nothing here matches the search or filter.".to_owned(),
                Some(("Clear filters", Message::ClearFilters)),
            ),
            Load::Ready if self.is_scanning => {
                let text = match self.stats.total_photos + self.stats.total_videos {
                    0 => "New photos appear here as they are found.".to_owned(),
                    found => format!("{} items found so far.", format::count(found)),
                };
                ("Indexing your library…", text, None)
            }
            Load::Ready => (
                "No photos here yet",
                "Choose a folder with photos and videos.".to_owned(),
                Some(("Change folder…", Message::PickFolder)),
            ),
        };
        Notice {
            title,
            text,
            action,
        }
    }

    fn notice(&self) -> Element<'_, Message> {
        let palette = self.palette();
        let Notice {
            title,
            text: details,
            action,
        } = self.describe_empty_grid();
        let action = action.map(|(label, message)| {
            button(text(label).size(12.5).font(semibold()))
                .padding([9, 14])
                .style(theme::primary_button(palette))
                .on_press(message)
        });
        let words = column![
            text(title).size(15).font(semibold()),
            text(details)
                .size(12.5)
                .color(palette.muted)
                .wrapping(Wrapping::WordOrGlyph)
                .center(),
        ]
        .spacing(6)
        .max_width(300)
        .align_x(Alignment::Center);
        let notice = column![
            symbol(Icon::Brand, 34.0, self.scale).color(palette.faint),
            words,
            action
        ]
        .spacing(16)
        .align_x(Alignment::Center);
        container(notice).center(Length::Fill).padding(20).into()
    }

    fn toast(&self) -> Option<Element<'_, Message>> {
        let (palette, bottom) = match self.viewer {
            Some(_) => (theme::VIEWER, 52),
            None => (self.palette(), 24),
        };
        let toast = text(self.toast.as_deref()?)
            .size(12.5)
            .font(medium())
            .color(palette.surface)
            .wrapping(Wrapping::WordOrGlyph);
        let four_lines = container(toast).max_height(65).clip(true);
        let toast = container(four_lines)
            .max_width(480)
            .padding([8, 14])
            .style(theme::filled(palette.text, 10.0));
        let place = container(toast)
            .padding(iced::padding::all(24).bottom(bottom))
            .center_x(Length::Fill)
            .align_bottom(Length::Fill);
        Some(place.into())
    }

    fn icon_button<'a>(
        &self,
        icon: Icon,
        hint: &'a str,
        palette: Palette,
        is_on: bool,
        message: Option<Message>,
    ) -> Element<'a, Message> {
        let button = button(container(symbol(icon, 18.0, self.scale)).center(Length::Fill))
            .width(34)
            .height(34)
            .padding(0)
            .style(theme::quiet_button(palette, is_on))
            .on_press_maybe(message);
        tip(button, hint, palette)
    }
}

fn medium() -> Font {
    Font {
        weight: font::Weight::Medium,
        ..Font::DEFAULT
    }
}

fn semibold() -> Font {
    Font {
        weight: font::Weight::Semibold,
        ..Font::DEFAULT
    }
}

fn rule<'a>(palette: Palette) -> Element<'a, Message> {
    container(Space::new().width(Length::Fill).height(1))
        .style(theme::filled(palette.line, 0.0))
        .into()
}

fn name_line<'a>(name: &str, size: f32, font: Font, color: Color) -> Element<'a, Message> {
    let name = text(format::one_line(name).into_owned())
        .size(size)
        .font(font)
        .color(color)
        .line_height(LineHeight::Absolute((size * 1.4).round().into()))
        .wrapping(Wrapping::None);
    container(name).width(Length::Fill).clip(true).into()
}

fn scroll_area<'a>(
    content: impl Into<Element<'a, Message>>,
    palette: Palette,
) -> Scrollable<'a, Message> {
    let bar = Scrollbar::new().width(6).scroller_width(6).margin(2);
    scrollable(content)
        .direction(Direction::Vertical(bar))
        .style(theme::scroll_area(palette))
}

fn tip<'a>(
    content: impl Into<Element<'a, Message>>,
    hint: impl text::IntoFragment<'a>,
    palette: Palette,
) -> Element<'a, Message> {
    tip_at(Position::Bottom, content, hint, palette)
}

fn tip_at<'a>(
    position: Position,
    content: impl Into<Element<'a, Message>>,
    hint: impl text::IntoFragment<'a>,
    palette: Palette,
) -> Element<'a, Message> {
    let hint = text(hint)
        .size(11.5)
        .color(palette.text)
        .wrapping(Wrapping::WordOrGlyph);
    tooltip(content, container(hint).max_width(420), position)
        .gap(6)
        .padding(7)
        .delay(TIP_DELAY)
        .style(theme::outlined(palette.raised, palette.line_strong, 7.0))
        .into()
}

pub fn qr_code(text: &str) -> Option<Handle> {
    let (width, dark) = qr_modules(text)?;
    let modules = width + 2 * QUIET_ZONE;
    let pixels_per_module = (QR_CODE_SIZE / modules).max(1);
    let side = modules * pixels_per_module;
    let is_dark = |x: usize, y: usize| {
        let module = |pixel: usize| (pixel / pixels_per_module).checked_sub(QUIET_ZONE);
        let (Some(column), Some(row)) = (module(x), module(y)) else {
            return false;
        };
        column < width && row < width && dark[row * width + column]
    };
    let pixels: Vec<u8> = (0..side * side)
        .flat_map(|pixel| {
            let shade = if is_dark(pixel % side, pixel / side) {
                0
            } else {
                255
            };
            [shade, shade, shade, 255]
        })
        .collect();
    Some(Handle::from_rgba(side as u32, side as u32, pixels))
}
