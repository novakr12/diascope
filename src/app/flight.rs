use std::sync::Arc;
use std::time::Instant;

use fast_image_resize::FilterType;
use iced::advanced::graphics::core::touch;
use iced::advanced::image::{Image, Renderer as _};
use iced::advanced::renderer::{Quad, Renderer as _};
use iced::advanced::widget::Tree;
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, renderer};
use iced::widget::image::Handle;
use iced::{Color, Element, Event, Length, Rectangle, Renderer, Size, Theme, mouse, window};
use image::{RgbImage, buffer::ConvertBuffer};

use super::Message;
use super::motion::{Motion, between};
use super::viewer::{Picture, STAGE_COLOR, cut_out};

const FLIGHT_MS: u64 = 220;
const NO_PICTURE: Color = Color::from_rgb8(40, 40, 44);

#[derive(Debug)]
pub struct Flight {
    pub id: u64,
    pub picture: Option<Picture>,
    photo: Rectangle,
    is_closing: bool,
    darkest: f32,
    motion: Motion,
}

impl Flight {
    pub fn opening(id: u64, photo: Rectangle, picture: Option<Picture>) -> Self {
        Self {
            id,
            picture,
            photo,
            is_closing: false,
            darkest: 1.0,
            motion: Motion::new(FLIGHT_MS),
        }
    }

    pub fn closing(id: u64, photo: Rectangle, picture: Option<Picture>, darkest: f32) -> Self {
        Self {
            is_closing: true,
            darkest,
            ..Self::opening(id, photo, picture)
        }
    }

    pub fn tick(&mut self, now: Instant) {
        self.motion.tick(now);
    }

    pub fn is_over(&self) -> bool {
        self.motion.is_over()
    }

    fn openness(&self) -> f32 {
        if self.is_closing {
            1.0 - self.motion.share()
        } else {
            self.motion.share()
        }
    }

    pub fn darkness(&self) -> f32 {
        self.darkest * self.openness()
    }

    pub fn place(&self, tile: Rectangle) -> Rectangle {
        let at = |from, to| between(from, to, self.openness());
        Rectangle {
            x: at(tile.x, self.photo.x),
            y: at(tile.y, self.photo.y),
            width: at(tile.width, self.photo.width),
            height: at(tile.height, self.photo.height),
        }
    }
}

pub fn picture_of(handle: &Handle) -> Option<Picture> {
    let Handle::Rgba {
        width,
        height,
        pixels,
        ..
    } = handle
    else {
        return None;
    };
    let image = image::ImageBuffer::<image::Rgba<u8>, _>::from_raw(*width, *height, &pixels[..])?;
    let image: RgbImage = image.convert();
    Some(Picture(Arc::new(image)))
}

pub struct Flying<'a> {
    pub flight: &'a Flight,
    pub picture: Option<&'a Picture>,
    pub tile: Option<Rectangle>,
    pub scale: f32,
}

impl Widget<Message, Theme, Renderer> for Flying<'_> {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(&mut self, _: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node {
        layout::Node::new(limits.max())
    }

    fn update(
        &mut self,
        _tree: &mut Tree,
        event: &Event,
        _layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _renderer: &Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        match event {
            Event::Window(window::Event::RedrawRequested(now)) => {
                shell.publish(Message::Frame(*now));
                shell.request_redraw();
            }
            Event::Mouse(mouse::Event::ButtonPressed(_) | mouse::Event::WheelScrolled { .. })
            | Event::Touch(touch::Event::FingerPressed { .. })
                if !self.flight.is_closing =>
            {
                shell.capture_event();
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
        let Some(tile) = self.tile else {
            return;
        };
        let bounds = layout.bounds();
        let place = self.flight.place(tile) * self.scale;
        let place = Rectangle {
            x: place.x.round(),
            y: place.y.round(),
            width: place.width.round().max(1.0),
            height: place.height.round().max(1.0),
        };
        let fill = |renderer: &mut Renderer, bounds, color| {
            let quad = Quad {
                bounds,
                ..Quad::default()
            };
            renderer.fill_quad(quad, color);
        };
        renderer.with_layer(bounds, |renderer| {
            let shade = STAGE_COLOR.scale_alpha(self.flight.darkness());
            fill(renderer, bounds, shade);
            let Some(Picture(picture)) = self.picture else {
                fill(renderer, place * (1.0 / self.scale), NO_PICTURE);
                return;
            };
            let window = bounds.size() * self.scale;
            let whole = covering(picture, place);
            if let Some(frame) = cut_out(picture, whole, place, window, FilterType::Bilinear) {
                let place = frame.place * (1.0 / self.scale);
                renderer.draw_image(Image::new(frame.handle), place, bounds);
            }
        });
    }
}

fn covering(picture: &RgbImage, place: Rectangle) -> Rectangle {
    let size = Size::new(picture.width() as f32, picture.height() as f32);
    let size = size * (place.width / size.width).max(place.height / size.height);
    Rectangle {
        x: place.center_x() - size.width / 2.0,
        y: place.center_y() - size.height / 2.0,
        width: size.width,
        height: size.height,
    }
}

impl<'a> From<Flying<'a>> for Element<'a, Message> {
    fn from(flying: Flying<'a>) -> Self {
        Element::new(flying)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use iced::Point;

    use super::*;

    const TILE: Rectangle = Rectangle {
        x: 40.0,
        y: 300.0,
        width: 90.0,
        height: 60.0,
    };
    const PHOTO: Rectangle = Rectangle {
        x: 100.0,
        y: 56.0,
        width: 900.0,
        height: 600.0,
    };

    #[test]
    fn flies_from_the_tile_to_the_middle_and_back() {
        let start = Instant::now();
        let end = start + Duration::from_millis(FLIGHT_MS);
        let mut flight = Flight::opening(1, PHOTO, None);
        flight.tick(start);
        assert_eq!((flight.place(TILE), flight.darkness()), (TILE, 0.0));
        flight.tick(end);
        assert_eq!((flight.place(TILE), flight.darkness()), (PHOTO, 1.0));
        assert!(flight.is_over());

        let mut flight = Flight::closing(1, PHOTO, None, 0.5);
        flight.tick(start);
        assert_eq!((flight.place(TILE), flight.darkness()), (PHOTO, 0.5));
        flight.tick(end);
        assert_eq!((flight.place(TILE), flight.darkness()), (TILE, 0.0));
    }

    #[test]
    fn the_picture_fills_every_place_on_its_way() {
        let picture = RgbImage::from_pixel(640, 427, image::Rgb([9, 9, 9]));
        let window = Size::new(500.0, 400.0);
        for step in 0..200 {
            let side = |least: f32| (least + step as f32 * 3.7).round();
            let place = Rectangle::new(Point::new(-20.0, 30.0), Size::new(side(7.0), side(5.0)));
            let whole = covering(&picture, place);
            let frame = cut_out(&picture, whole, place, window, FilterType::Bilinear);
            let shown = place.intersection(&Rectangle::with_size(window));
            assert_eq!(frame.map(|frame| frame.place), shown, "{place:?}");
        }
    }
}
