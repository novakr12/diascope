use diascope::config::VERSION;
use diascope::db::MediaKind;
use iced::widget::text::LineHeight;
use iced::widget::{Space, button, container, row, stack, text, text_input};
use iced::{Alignment, Color, Element, Length, Padding};

use super::{medium, semibold, tip};
use crate::app::icons::{Icon, symbol};
use crate::app::theme;
use crate::app::{App, Message, SEARCH_INPUT};

const NAMELESS_WINDOW: f32 = 720.0;
pub(super) const MARKLESS_WINDOW: f32 = 560.0;
const KINDS: [(&str, Option<MediaKind>); 3] = [
    ("All", None),
    ("Photos", Some(MediaKind::Photo)),
    ("Videos", Some(MediaKind::Video)),
];

impl App {
    pub(super) fn top_bar(&self) -> Element<'_, Message> {
        let palette = self.palette();
        let menu = if self.has_sidebar() {
            "Hide folders"
        } else {
            "Show folders"
        };
        let menu = self.icon_button(
            Icon::Menu,
            menu,
            palette,
            false,
            Some(Message::ToggleSidebar),
        );
        let (icon, hint) = if palette == theme::LIGHT {
            (Icon::Moon, "Switch to dark theme")
        } else {
            (Icon::Sun, "Switch to light theme")
        };
        let theme = self.icon_button(icon, hint, palette, false, Some(Message::ToggleTheme));
        let settings = self.icon_button(
            Icon::Settings,
            "Settings",
            palette,
            self.settings_open,
            Some(Message::ToggleSettingsPanel),
        );
        let starred = {
            let is_on = self.query.starred_only;
            let btn = button(
                container(
                    text(if is_on { "★" } else { "☆" })
                        .size(15)
                        .color(if is_on {
                            Color::from_rgb8(0xFB, 0xBF, 0x24)
                        } else {
                            palette.muted
                        }),
                )
                .center(Length::Fill),
            )
            .width(32)
            .height(32)
            .padding(0)
            .style(theme::quiet_button(palette, is_on))
            .on_press(Message::ToggleStarFilter);
            tip(btn, "Favorites", palette)
        };
        let has_room = self.size.width >= MARKLESS_WINDOW;
        row![
            menu,
            has_room.then(|| self.brand()),
            container(self.search_field()).width(Length::Fill),
            self.kind_switch(),
            starred,
            has_room.then(|| self.rescan_button()),
            self.share_button(),
            has_room.then_some(theme),
            settings,
        ]
        .spacing(8)
        .padding([10, 12])
        .align_y(Alignment::Center)
        .into()
    }

    fn brand(&self) -> Element<'_, Message> {
        let palette = self.palette();
        let name = text("Diascope").size(14).font(semibold());
        let version = container(text!("v{VERSION}").size(10).color(palette.muted))
            .padding([1, 6])
            .style(theme::outlined(
                Color::TRANSPARENT,
                palette.line_strong,
                8.0,
            ));
        row![
            symbol(Icon::Brand, 20.0, self.scale),
            (self.size.width >= NAMELESS_WINDOW).then_some(name),
            (!self.is_compact()).then_some(version),
        ]
        .spacing(8)
        .padding([0, 6])
        .align_y(Alignment::Center)
        .into()
    }

    fn search_field(&self) -> Element<'_, Message> {
        let palette = self.palette();
        let has_room = self.size.width >= NAMELESS_WINDOW;
        let narrow = self.size.width < MARKLESS_WINDOW;
        let placeholder = if has_room {
            "Search photos, cameras…"
        } else {
            "Search"
        };
        let padding = if narrow {
            Padding::from([8, 10]).right(if self.search.is_empty() { 10 } else { 30 })
        } else {
            Padding::from([8, 34])
        };
        let input = text_input(placeholder, &self.search)
            .id(SEARCH_INPUT)
            .size(13)
            .line_height(LineHeight::Absolute(18.into()))
            .padding(padding)
            .style(theme::search_input(palette))
            .on_input(Message::SearchChanged)
            .on_submit(Message::SearchPaused(self.search_edits));
        let end: Option<Element<'_, Message>> = if !self.search.is_empty() {
            let clear =
                button(container(symbol(Icon::Close, 14.0, self.scale)).center(Length::Fill))
                    .width(24)
                    .height(24)
                    .padding(0)
                    .style(theme::quiet_button(palette, false))
                    .on_press(Message::ClearSearch);
            Some(tip(clear, "Clear search", palette))
        } else if self.is_compact() {
            None
        } else {
            let key = container(text("/").size(10).color(palette.muted))
                .padding([1, 6])
                .style(theme::outlined(
                    Color::TRANSPARENT,
                    palette.line_strong,
                    5.0,
                ));
            Some(key.into())
        };
        let decoration = if narrow {
            row![Space::new().width(Length::Fill), end]
                .padding(iced::padding::right(5))
                .height(Length::Fill)
                .align_y(Alignment::Center)
        } else {
            let glass = symbol(Icon::Search, 16.0, self.scale).color(palette.faint);
            row![glass, Space::new().width(Length::Fill), end]
                .padding(iced::padding::left(11).right(5))
                .height(Length::Fill)
                .align_y(Alignment::Center)
        };
        container(stack![input, decoration]).max_width(400).into()
    }

    fn kind_switch(&self) -> Element<'_, Message> {
        let palette = self.palette();
        let padding = if self.size.width < MARKLESS_WINDOW {
            6
        } else if self.is_compact() {
            9
        } else {
            12
        };
        let buttons = KINDS.map(|(label, kind)| {
            let is_on = kind == self.query.kind;
            let label = text(label).size(12.5).font(medium());
            button(container(label).center_y(Length::Fill))
                .height(28)
                .padding([0, padding])
                .style(theme::segment_button(palette, is_on))
                .on_press_maybe((!is_on).then_some(Message::SetKind(kind)))
                .into()
        });
        container(row(buttons))
            .padding(3)
            .style(theme::filled(palette.raised, 10.0))
            .into()
    }

    fn rescan_button(&self) -> Element<'_, Message> {
        let palette = self.palette();
        let (label, hint) = if self.is_scanning {
            ("Scanning…", "Looking for new photos")
        } else {
            ("Rescan", "Look for new photos")
        };
        let message = (!self.is_scanning).then_some(Message::Rescan);
        if self.is_compact() {
            let hint = if self.is_scanning { label } else { hint };
            return self.icon_button(Icon::Rescan, hint, palette, self.is_scanning, message);
        }
        let content = row![
            symbol(Icon::Rescan, 16.0, self.scale),
            text(label).size(12.5).font(medium()),
        ]
        .spacing(6)
        .align_y(Alignment::Center);
        let button = button(container(content).center(Length::Fill))
            .width(112)
            .height(34)
            .padding(0)
            .style(theme::quiet_button(palette, self.is_scanning))
            .on_press_maybe(message);
        tip(button, hint, palette)
    }

    fn share_button(&self) -> Element<'_, Message> {
        let palette = self.palette();
        let is_shared = self.share.session.is_some();
        let dot = container(Space::new().width(6).height(6)).style(theme::filled(palette.ok, 3.0));
        let icon = stack![
            container(symbol(Icon::Share, 16.0, self.scale)).padding([0, 2]),
            is_shared.then(|| container(dot).align_right(Length::Fill)),
        ];
        let label = (!self.is_compact()).then(|| text("Share").size(12.5).font(medium()));
        let content = row![icon, label].spacing(5).align_y(Alignment::Center);
        let width = if self.is_compact() { 34 } else { 80 };
        let button = button(container(content).center(Length::Fill))
            .width(width)
            .height(34)
            .padding(0)
            .style(theme::quiet_button(palette, self.share.is_open))
            .on_press(Message::ToggleSharePanel);
        let hint = if is_shared {
            "Shared on your network"
        } else {
            "Share on network"
        };
        tip(button, hint, palette)
    }
}
