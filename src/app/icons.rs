use std::cell::RefCell;
use std::collections::HashMap;

use iced::advanced::image::{Handle, Image, Renderer as _};
use iced::advanced::widget::Tree;
use iced::advanced::{Layout, Widget, layout, renderer};
use iced::{Color, Element, Length, Point, Rectangle, Renderer, Size, Theme, mouse, window};
use resvg::tiny_skia::Pixmap;
use resvg::usvg::{Options, Resolvers, Transform, Tree as Svg};

const WINDOW_ICON: &str = include_str!("../../web/icon.svg");
const WINDOW_ICON_SIZE: u32 = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Icon {
    Menu,
    Brand,
    Search,
    Close,
    Rescan,
    Share,
    Sun,
    Moon,
    Folder,
    ChevronLeft,
    ChevronRight,
    ChevronDown,
    Zoom,
    OpenWithSystem,
    Details,
    Copy,
    Settings,
    Play,
    Pause,
    Volume,
    Mute,
}

impl Icon {
    fn stroke_and_shapes(self) -> (f32, &'static str) {
        match self {
            Self::Menu => (1.75, r#"<path d="M4 7h16M4 12h16M4 17h16"/>"#),
            Self::Brand => (
                1.6,
                r#"<circle cx="12" cy="12" r="9.2"/>
                <path d="M17.2 4.41V19.59M8.03 20.3 21.17 12.71M2.83 12.71 15.97 20.3M6.8 19.59V4.41M15.97 3.7 2.83 11.29M21.17 11.29 8.03 3.7"/>"#,
            ),
            Self::Search => (
                1.9,
                r#"<circle cx="11" cy="11" r="6.5"/><path d="M16 16l4.5 4.5"/>"#,
            ),
            Self::Close => (1.85, r#"<path d="M6 6l12 12M18 6L6 18"/>"#),
            Self::Rescan => (
                1.8,
                r#"<path d="M4.5 12a7.5 7.5 0 0 1 12.8-5.3M17.5 2.8v4h-4M19.5 12a7.5 7.5 0 0 1-12.8 5.3M6.5 21.2v-4h4"/>"#,
            ),
            Self::Share => (
                1.75,
                r#"<circle cx="17.4" cy="5.6" r="2.4"/><circle cx="6.6" cy="12" r="2.4"/><circle cx="17.4" cy="18.4" r="2.4"/>
                <path d="M8.75 10.85 15.25 6.75M8.75 13.15l6.5 4.1"/>"#,
            ),
            Self::Sun => (
                1.75,
                r#"<circle cx="12" cy="12" r="4.2"/>
                <path d="M12 2.6v2.1M12 19.3v2.1M4.2 4.2l1.5 1.5M18.3 18.3l1.5 1.5M2.6 12h2.1M19.3 12h2.1M4.2 19.8l1.5-1.5M18.3 5.7l1.5-1.5"/>"#,
            ),
            Self::Moon => (
                1.75,
                r#"<path d="M20.5 14.6A8.6 8.6 0 0 1 9.4 3.5a8.6 8.6 0 1 0 11.1 11.1z"/>"#,
            ),
            Self::Folder => (
                1.75,
                r#"<path d="M3.7 7.4a2 2 0 0 1 2-2h2.9l2 2.4h7.7a2 2 0 0 1 2 2v7.8a2 2 0 0 1-2 2H5.7a2 2 0 0 1-2-2z"/>"#,
            ),
            Self::ChevronLeft => (1.9, r#"<path d="M14.5 5.5 8 12l6.5 6.5"/>"#),
            Self::ChevronRight => (1.9, r#"<path d="M9.5 5.5 16 12l-6.5 6.5"/>"#),
            Self::ChevronDown => (1.9, r#"<path d="M5.5 9.5 12 16l6.5-6.5"/>"#),
            Self::Zoom => (
                1.75,
                r#"<circle cx="10.5" cy="10.5" r="6.5"/><path d="M10.5 8v5M8 10.5h5M15.4 15.4l4.6 4.6"/>"#,
            ),
            Self::OpenWithSystem => (
                1.75,
                r#"<path d="M14 4.5h5.5V10M19.5 4.5 11 13M18 14v3.5a2 2 0 0 1-2 2H6.5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2H10"/>"#,
            ),
            Self::Details => (
                1.75,
                r##"<circle cx="12" cy="12" r="8.6"/><path d="M12 11.2v5.2"/><circle cx="12" cy="8.1" r="0.95" fill="#fff" stroke="none"/>"##,
            ),
            Self::Copy => (
                1.8,
                r#"<rect x="9" y="9" width="11" height="11" rx="2.5"/>
                <path d="M15 6.2V5.4A2.4 2.4 0 0 0 12.6 3H5.4A2.4 2.4 0 0 0 3 5.4v7.2A2.4 2.4 0 0 0 5.4 15h.8"/>"#,
            ),
            Self::Settings => (
                1.75,
                r#"<circle cx="12" cy="12" r="3.2"/><path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09a1.65 1.65 0 0 0-1-1.51 1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09a1.65 1.65 0 0 0 1.51-1 1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33h.01a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51h.01a1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82v.01a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z"/>"#,
            ),
            Self::Play => (1.2, r##"<path d="M9 5.6 19 12 9 18.4z" fill="#fff"/>"##),
            Self::Pause => (2.0, r#"<path d="M8 5.5v13M16 5.5v13"/>"#),
            Self::Volume => (
                1.8,
                r#"<path d="M5 9.5h3.5L13 5.8v12.4L8.5 14.5H5zM16.5 9a4.5 4.5 0 0 1 0 6M19 6.5a8 8 0 0 1 0 11"/>"#,
            ),
            Self::Mute => (
                1.8,
                r#"<path d="M5 9.5h3.5L13 5.8v12.4L8.5 14.5H5zM16.5 9.5l5 5M21.5 9.5l-5 5"/>"#,
            ),
        }
    }
}

fn rasterize(svg: &str, pixels: u32) -> Option<Pixmap> {
    let svg = Svg::from_str(svg, &Options::default(), &Resolvers::default()).ok()?;
    let mut picture = Pixmap::new(pixels, pixels)?;
    let scale = pixels as f32 / svg.size().width();
    resvg::render(
        &svg,
        Transform::from_scale(scale, scale),
        &mut picture.as_mut(),
    );
    Some(picture)
}

fn draw(icon: Icon, pixels: u32, color: [u8; 4]) -> Handle {
    let (stroke, shapes) = icon.stroke_and_shapes();
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="{stroke}" stroke-linecap="round" stroke-linejoin="round">{shapes}</svg>"##
    );
    let [red, green, blue, opacity] = color;
    let rgba: Vec<u8> = rasterize(&svg, pixels)
        .iter()
        .flat_map(|picture| picture.pixels())
        .flat_map(|pixel| {
            let alpha = u16::from(pixel.alpha()) * u16::from(opacity) / 255;
            [red, green, blue, alpha as u8]
        })
        .collect();
    Handle::from_rgba(pixels, pixels, rgba)
}

fn in_pixels(size: f32, scale: f32) -> u32 {
    (size * scale).round().max(1.0) as u32
}

pub fn handle(icon: Icon, size: f32, scale: f32, color: Color) -> Handle {
    type Drawn = HashMap<(Icon, u32, [u8; 4]), Handle>;
    thread_local! {
        static DRAWN: RefCell<Drawn> = RefCell::default();
    }
    let (pixels, color) = (in_pixels(size, scale), color.into_rgba8());
    DRAWN.with_borrow_mut(|drawn| {
        drawn
            .entry((icon, pixels, color))
            .or_insert_with(|| draw(icon, pixels, color))
            .clone()
    })
}

pub fn window_icon() -> Option<window::Icon> {
    let rgba = rasterize(WINDOW_ICON, WINDOW_ICON_SIZE)?.take_demultiplied();
    window::icon::from_rgba(rgba, WINDOW_ICON_SIZE, WINDOW_ICON_SIZE).ok()
}

pub fn place(icon: Icon, size: f32, scale: f32, color: Color, at: Point) -> (Image, Rectangle) {
    let side = in_pixels(size, scale) as f32 / scale;
    let pixel = |position: f32| (position * scale).round() / scale;
    let spot = Rectangle::new(Point::new(pixel(at.x), pixel(at.y)), Size::new(side, side));
    (Image::new(handle(icon, size, scale, color)), spot)
}

pub struct Symbol {
    icon: Icon,
    size: f32,
    scale: f32,
    color: Option<Color>,
}

pub fn symbol(icon: Icon, size: f32, scale: f32) -> Symbol {
    Symbol {
        icon,
        size,
        scale,
        color: None,
    }
}

impl Symbol {
    pub fn color(self, color: Color) -> Self {
        Self {
            color: Some(color),
            ..self
        }
    }
}

impl<Message> Widget<Message, Theme, Renderer> for Symbol {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fixed(self.size), Length::Fixed(self.size))
    }

    fn layout(&mut self, _: &mut Tree, _: &Renderer, _: &layout::Limits) -> layout::Node {
        layout::Node::new(Size::new(self.size, self.size))
    }

    fn draw(
        &self,
        _tree: &Tree,
        renderer: &mut Renderer,
        _theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let color = self.color.unwrap_or(style.text_color);
        let (image, spot) = place(self.icon, self.size, self.scale, color, layout.position());
        renderer.draw_image(image, spot, *viewport);
    }
}

impl<'a, Message: 'a> From<Symbol> for Element<'a, Message> {
    fn from(symbol: Symbol) -> Self {
        Element::new(symbol)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ICONS: [Icon; 21] = [
        Icon::Menu,
        Icon::Brand,
        Icon::Search,
        Icon::Close,
        Icon::Rescan,
        Icon::Share,
        Icon::Sun,
        Icon::Moon,
        Icon::Folder,
        Icon::ChevronLeft,
        Icon::ChevronRight,
        Icon::ChevronDown,
        Icon::Zoom,
        Icon::OpenWithSystem,
        Icon::Details,
        Icon::Copy,
        Icon::Settings,
        Icon::Play,
        Icon::Pause,
        Icon::Volume,
        Icon::Mute,
    ];

    fn pixels(handle: &Handle) -> (u32, u32, &[u8]) {
        let Handle::Rgba {
            width,
            height,
            pixels,
            ..
        } = handle
        else {
            panic!("an icon is drawn in pixels");
        };
        (*width, *height, pixels)
    }

    #[test]
    fn every_icon_is_drawn_in_its_color_and_exact_size() {
        for icon in ICONS {
            let icon = handle(icon, 18.0, 1.5, Color::from_rgb8(200, 100, 50));
            let (width, height, pixels) = pixels(&icon);
            assert_eq!((width, height, pixels.len()), (27, 27, 27 * 27 * 4));
            let solid = pixels.chunks(4).filter(|pixel| pixel[3] > 200).count();
            assert!(solid > 5, "{solid} solid pixels");
            assert!(pixels.chunks(4).all(|pixel| pixel[..3] == [200, 100, 50]));
        }
    }

    #[test]
    fn the_same_icon_is_drawn_only_once() {
        let icon = |size, color| handle(Icon::Play, size, 2.0, color);
        assert_eq!(icon(18.0, Color::WHITE), icon(18.0, Color::WHITE));
        assert_ne!(icon(18.0, Color::WHITE), icon(18.0, Color::BLACK));
        assert_ne!(icon(18.0, Color::WHITE), icon(20.0, Color::WHITE));
    }

    #[test]
    fn a_transparent_color_makes_a_fainter_icon() {
        let icon = handle(Icon::Play, 24.0, 1.0, Color::from_rgba8(0, 0, 0, 0.5));
        let (_, _, pixels) = pixels(&icon);
        assert_eq!(pixels.chunks(4).map(|pixel| pixel[3]).max(), Some(128));
    }

    #[test]
    fn the_window_has_an_icon() {
        assert!(window_icon().is_some());
    }
}
