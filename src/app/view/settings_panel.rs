use diascope::config::{GridDensity, MemoryMode, ThemeChoice};
use iced::widget::{
    Space, button, column, container, mouse_area, opaque, row, stack, text, text_input, toggler,
};
use iced::{Alignment, Element, Length};

use super::top_bar::MARKLESS_WINDOW;
use super::{medium, rule, scroll_area, semibold, tip};
use crate::app::theme::{self, Palette};
use crate::app::{App, Message, format};

const WIDTH: f32 = 316.0;
const TOP: f32 = 60.0;
const PORT_WIDTH: f32 = 84.0;

const THEMES: [(&str, Option<ThemeChoice>); 3] = [
    ("System", None),
    ("Dark", Some(ThemeChoice::Dark)),
    ("Light", Some(ThemeChoice::Light)),
];
const DENSITIES: [(&str, GridDensity); 3] = [
    ("Compact", GridDensity::Compact),
    ("Normal", GridDensity::Normal),
    ("Large", GridDensity::Large),
];
const MEMORIES: [(&str, MemoryMode); 3] = [
    ("Low", MemoryMode::Low),
    ("Balanced", MemoryMode::Balanced),
    ("High", MemoryMode::High),
];

impl App {
    pub(super) fn settings_layer(&self) -> Element<'_, Message> {
        let palette = self.palette();
        let outside = Space::new().width(Length::Fill).height(Length::Fill);
        let outside = opaque(mouse_area(outside).on_press(Message::ToggleSettingsPanel));
        let content = container(self.settings_content()).padding([14, 16]);
        let panel = scroll_area(content, palette).width(WIDTH);
        let panel = container(panel)
            .max_height(self.size.height - TOP - 12.0)
            .padding(1)
            .style(theme::outlined(palette.panel, palette.line_strong, 14.0));
        let place = container(opaque(panel))
            .padding(iced::padding::top(TOP).right(12))
            .align_right(Length::Fill);
        stack![outside, place].into()
    }

    fn settings_content(&self) -> Element<'_, Message> {
        let palette = self.palette();
        let appearance = column![
            heading("Appearance", palette),
            segmented(&THEMES, self.theme_choice, palette, Message::SetTheme),
        ]
        .spacing(8);
        let grid = column![
            heading("Grid size", palette),
            segmented(
                &DENSITIES,
                self.grid_density,
                palette,
                Message::SetGridDensity
            ),
        ]
        .spacing(8);
        let memory = column![
            heading("Memory cache", palette),
            segmented(&MEMORIES, self.memory_mode, palette, Message::SetMemoryMode),
            hint("Low (~16 MB) · Balanced (~64 MB) · High (~192 MB)", palette),
        ]
        .spacing(8);
        let video = column![
            heading("Video", palette),
            switch_row(
                "Autoplay videos",
                self.autoplay_videos,
                palette,
                Message::SetAutoplayVideos
            ),
            switch_row(
                "Start videos muted",
                self.start_videos_muted,
                palette,
                Message::SetStartVideosMuted
            ),
            switch_row(
                "Hardware acceleration",
                self.hardware_accel,
                palette,
                Message::SetHardwareAccel
            ),
        ]
        .spacing(10);
        let watching = column![
            switch_row(
                "Watch folder automatically",
                self.watch_folder,
                palette,
                Message::SetWatchFolder
            ),
            hint("Applies when switching folders or restarting", palette),
        ]
        .spacing(6);
        let library = column![
            heading("Library & Network", palette),
            watching,
            (self.size.width < MARKLESS_WINDOW).then(|| self.rescan_row(palette)),
            self.share_port_row(palette),
        ]
        .spacing(10);
        let cache = column![
            heading("Thumbnail cache", palette),
            self.thumb_cache_row(palette),
        ]
        .spacing(8);
        column![
            appearance,
            rule(palette),
            grid,
            rule(palette),
            memory,
            rule(palette),
            video,
            rule(palette),
            library,
            rule(palette),
            cache,
        ]
        .spacing(12)
        .into()
    }

    fn share_port_row(&self, palette: Palette) -> Element<'_, Message> {
        let input = text_input("8420", &self.share_port_input)
            .width(PORT_WIDTH)
            .size(12.5)
            .padding([6, 9])
            .style(theme::search_input(palette))
            .on_input(Message::SharePortChanged)
            .on_submit(Message::ApplySharePort);
        let apply = raised("Apply", palette, Message::ApplySharePort);
        row![
            text("Share port").size(12.5).width(Length::Fill),
            tip(input, "Port for other devices on your network", palette),
            apply,
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .into()
    }

    fn rescan_row(&self, palette: Palette) -> Element<'_, Message> {
        let label = if self.is_scanning {
            "Scanning…"
        } else {
            "Rescan"
        };
        row![
            text("Look for new photos")
                .size(12.5)
                .color(palette.muted)
                .width(Length::Fill),
            raised(
                label,
                palette,
                (!self.is_scanning).then_some(Message::Rescan)
            ),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .into()
    }

    fn thumb_cache_row(&self, palette: Palette) -> Element<'_, Message> {
        let usage = match self.cache_bytes {
            Some(bytes) => format!("{} on disk", format::bytes(bytes)),
            None => "Checking…".to_owned(),
        };
        let clear = raised("Clear", palette, Message::ClearThumbCache);
        row![
            text(usage)
                .size(12.5)
                .color(palette.muted)
                .width(Length::Fill),
            clear,
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .into()
    }
}

fn heading<'a>(label: &'a str, palette: Palette) -> Element<'a, Message> {
    text(label)
        .size(11.5)
        .font(semibold())
        .color(palette.muted)
        .into()
}

fn hint<'a>(words: &'a str, palette: Palette) -> Element<'a, Message> {
    text(words).size(11).color(palette.faint).into()
}

fn segmented<'a, T: Copy + PartialEq>(
    options: &[(&'a str, T)],
    current: T,
    palette: Palette,
    message: fn(T) -> Message,
) -> Element<'a, Message> {
    let buttons = options.iter().map(|&(label, value)| {
        let is_on = value == current;
        let label = text(label).size(12.5).font(medium());
        button(container(label).center(Length::Fill))
            .width(Length::Fill)
            .height(28)
            .padding([0, 6])
            .style(theme::segment_button(palette, is_on))
            .on_press_maybe((!is_on).then(|| message(value)))
            .into()
    });
    container(row(buttons).spacing(2))
        .padding(3)
        .style(theme::filled(palette.raised, 10.0))
        .into()
}

fn switch_row<'a>(
    label: &'a str,
    is_on: bool,
    palette: Palette,
    message: fn(bool) -> Message,
) -> Element<'a, Message> {
    let switch = toggler(is_on)
        .size(22)
        .style(theme::switch(palette))
        .on_toggle(message);
    row![
        text(label).size(12.5).width(Length::Fill),
        tip(switch, label, palette),
    ]
    .spacing(8)
    .align_y(Alignment::Center)
    .into()
}

fn raised<'a>(
    label: &'a str,
    palette: Palette,
    message: impl Into<Option<Message>>,
) -> Element<'a, Message> {
    button(text(label).size(12.5).font(medium()))
        .padding([7, 12])
        .style(theme::raised_button(palette))
        .on_press_maybe(message.into())
        .into()
}
