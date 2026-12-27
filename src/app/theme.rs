use std::sync::LazyLock;

use iced::border::Radius;
use iced::theme::{Custom, Palette as IcedPalette};
use iced::widget::{button, container, scrollable, text_input, toggler};
use iced::{Background, Border, Color, Shadow, Theme};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Palette {
    pub surface: Color,
    pub panel: Color,
    pub raised: Color,
    pub hover: Color,
    pub active: Color,
    pub selected: Color,
    pub line: Color,
    pub line_strong: Color,
    pub text: Color,
    pub muted: Color,
    pub faint: Color,
    pub tile: Color,
    pub focus: Color,
    pub ring: Color,
    pub scrollbar: Color,
    pub ok: Color,
    pub on_ok: Color,
    pub danger: Color,
    pub scrim: Color,
}

pub const DARK: Palette = Palette {
    surface: Color::from_rgb8(14, 14, 16),
    panel: Color::from_rgb8(19, 19, 22),
    raised: Color::from_rgb8(26, 26, 30),
    hover: Color::from_rgb8(35, 35, 41),
    active: Color::from_rgb8(44, 44, 51),
    selected: Color::from_rgb8(44, 44, 51),
    line: Color::from_rgba8(255, 255, 255, 0.075),
    line_strong: Color::from_rgba8(255, 255, 255, 0.15),
    text: Color::from_rgb8(237, 237, 240),
    muted: Color::from_rgb8(162, 162, 172),
    faint: Color::from_rgb8(124, 124, 134),
    tile: Color::from_rgb8(26, 26, 30),
    focus: Color::from_rgb8(121, 168, 255),
    ring: Color::from_rgba8(255, 255, 255, 0.42),
    scrollbar: Color::from_rgba8(255, 255, 255, 0.2),
    ok: Color::from_rgb8(61, 220, 132),
    on_ok: Color::from_rgb8(11, 43, 26),
    danger: Color::from_rgb8(248, 113, 113),
    scrim: Color::from_rgba8(0, 0, 0, 0.62),
};

pub const LIGHT: Palette = Palette {
    surface: Color::from_rgb8(251, 251, 250),
    panel: Color::WHITE,
    raised: Color::from_rgb8(241, 241, 239),
    hover: Color::from_rgb8(233, 233, 230),
    active: Color::from_rgb8(224, 224, 220),
    selected: Color::WHITE,
    line: Color::from_rgba8(0, 0, 0, 0.08),
    line_strong: Color::from_rgba8(0, 0, 0, 0.16),
    text: Color::from_rgb8(22, 22, 26),
    muted: Color::from_rgb8(92, 92, 102),
    faint: Color::from_rgb8(115, 115, 125),
    tile: Color::from_rgb8(241, 241, 239),
    focus: Color::from_rgb8(37, 99, 235),
    ring: Color::from_rgba8(0, 0, 0, 0.42),
    scrollbar: Color::from_rgba8(0, 0, 0, 0.22),
    ok: Color::from_rgb8(24, 160, 88),
    on_ok: Color::WHITE,
    danger: Color::from_rgb8(220, 38, 38),
    scrim: Color::from_rgba8(40, 40, 44, 0.42),
};

pub const VIEWER: Palette = Palette {
    surface: Color::from_rgb8(8, 8, 10),
    panel: Color::from_rgb8(18, 18, 21),
    line: Color::from_rgba8(255, 255, 255, 0.12),
    ..DARK
};

pub fn iced_theme(palette: &Palette) -> Theme {
    static THEMES: LazyLock<[Theme; 2]> = LazyLock::new(|| {
        [("Diascope Dark", DARK), ("Diascope Light", LIGHT)].map(|(name, palette)| {
            let colors = IcedPalette {
                background: palette.surface,
                text: palette.text,
                primary: palette.focus,
                success: palette.ok,
                warning: palette.muted,
                danger: palette.danger,
            };
            Theme::Custom(Custom::new(name.to_owned(), colors).into())
        })
    });
    THEMES[usize::from(*palette == LIGHT)].clone()
}

fn outline(color: Color, radius: impl Into<Radius>) -> Border {
    Border {
        color,
        width: 1.0,
        radius: radius.into(),
    }
}

fn faded(color: Color, opacity: f32) -> Color {
    color.scale_alpha(opacity)
}

pub fn filled(color: Color, radius: f32) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        border: Border::default().rounded(radius),
        ..container::background(color)
    }
}

pub fn outlined(fill: Color, line: Color, radius: f32) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        border: outline(line, radius),
        ..container::background(fill)
    }
}

pub fn quiet_button(
    palette: Palette,
    is_on: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let (background, line, text_color) = match status {
            button::Status::Hovered => (palette.hover, Color::TRANSPARENT, palette.text),
            button::Status::Pressed => (palette.active, Color::TRANSPARENT, palette.text),
            _ if is_on => (palette.raised, palette.line_strong, palette.text),
            button::Status::Active => (Color::TRANSPARENT, Color::TRANSPARENT, palette.muted),
            button::Status::Disabled => (
                Color::TRANSPARENT,
                Color::TRANSPARENT,
                faded(palette.muted, 0.4),
            ),
        };
        button_style(background, outline(line, 9.0), text_color)
    }
}

pub fn raised_button(palette: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let (background, line, text_color) = match status {
            button::Status::Hovered => (palette.hover, palette.line_strong, palette.text),
            button::Status::Pressed => (palette.active, palette.line_strong, palette.text),
            button::Status::Active => (palette.raised, palette.line, palette.muted),
            button::Status::Disabled => (palette.raised, palette.line, faded(palette.muted, 0.4)),
        };
        button_style(background, outline(line, 9.0), text_color)
    }
}

pub fn primary_button(palette: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let opacity = match status {
            button::Status::Active => 1.0,
            button::Status::Hovered => 0.86,
            button::Status::Pressed => 0.74,
            button::Status::Disabled => 0.4,
        };
        let border = Border::default().rounded(9.0);
        button_style(faded(palette.text, opacity), border, palette.surface)
    }
}

pub fn segment_button(
    palette: Palette,
    is_on: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let is_hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        let text_color = if is_on || is_hovered {
            palette.text
        } else {
            palette.muted
        };
        let background = if is_on {
            palette.selected
        } else {
            Color::TRANSPARENT
        };
        button_style(background, Border::default().rounded(7.0), text_color)
    }
}

pub fn floating_button(radius: f32) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let (opacity, text_color) = match status {
            button::Status::Active => (0.55, Color::WHITE),
            button::Status::Hovered => (0.8, Color::WHITE),
            button::Status::Pressed => (0.95, Color::WHITE),
            button::Status::Disabled => (0.25, faded(Color::WHITE, 0.25)),
        };
        let line = faded(text_color, 0.16);
        button_style(faded(FLOATING, opacity), outline(line, radius), text_color)
    }
}

pub const FLOATING: Color = Color::from_rgb8(10, 10, 12);

fn button_style(background: Color, border: Border, text_color: Color) -> button::Style {
    button::Style {
        background: Some(background.into()),
        text_color,
        border,
        ..button::Style::default()
    }
}

pub fn search_input(palette: Palette) -> impl Fn(&Theme, text_input::Status) -> text_input::Style {
    move |_, status| {
        let (background, line) = match status {
            text_input::Status::Focused { .. } => (palette.panel, palette.focus),
            text_input::Status::Hovered => (palette.raised, palette.line_strong),
            _ => (palette.raised, Color::TRANSPARENT),
        };
        text_input::Style {
            background: background.into(),
            border: outline(line, 10.0),
            icon: palette.muted,
            placeholder: palette.faint,
            value: palette.text,
            selection: faded(palette.focus, 0.35),
        }
    }
}

pub fn switch(palette: Palette) -> impl Fn(&Theme, toggler::Status) -> toggler::Style {
    move |_, status| {
        let (is_on, opacity) = match status {
            toggler::Status::Active { is_toggled } => (is_toggled, 1.0),
            toggler::Status::Hovered { is_toggled } => (is_toggled, 0.86),
            toggler::Status::Disabled { is_toggled } => (is_toggled, 0.5),
        };
        let (background, knob, line) = if is_on {
            (palette.ok, palette.on_ok, Color::TRANSPARENT)
        } else {
            (palette.active, palette.muted, palette.line_strong)
        };
        toggler::Style {
            background: faded(background, opacity).into(),
            background_border_width: 1.0,
            background_border_color: line,
            foreground: faded(knob, opacity).into(),
            foreground_border_width: 0.0,
            foreground_border_color: Color::TRANSPARENT,
            text_color: None,
            border_radius: None,
            padding_ratio: 0.14,
        }
    }
}

pub fn scroll_area(palette: Palette) -> impl Fn(&Theme, scrollable::Status) -> scrollable::Style {
    move |_, status| {
        let color = match status {
            scrollable::Status::Dragged { .. } => palette.muted,
            _ => palette.scrollbar,
        };
        let rail = scrollable::Rail {
            background: None,
            border: Border::default(),
            scroller: scrollable::Scroller {
                background: color.into(),
                border: Border::default().rounded(3.0),
            },
        };
        scrollable::Style {
            container: container::Style::default(),
            vertical_rail: rail,
            horizontal_rail: rail,
            gap: None,
            auto_scroll: scrollable::AutoScroll {
                background: Background::Color(palette.panel),
                border: Border::default(),
                shadow: Shadow::default(),
                icon: palette.muted,
            },
        }
    }
}
