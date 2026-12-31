use std::time::Instant;

use fast_image_resize::FilterType;
use iced::advanced::graphics::core::touch;
use iced::advanced::image::{Image, Renderer as _};
use iced::advanced::renderer::{Quad, Renderer as _};
use iced::advanced::widget::Tree;
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, renderer};
use iced::widget::image::Handle;
use iced::{Color, Element, Event, Length, Rectangle, Renderer, Size, Theme, mouse, window};

use super::Message;
use super::motion::{Motion, between};
use super::viewer::{Picture, STAGE_COLOR};

const FLIGHT_MS: u64 = 220;
const FLIGHT_MAX_EDGE: u32 = 960;
const NO_PICTURE: Color = Color::from_rgb8(40, 40, 44);

#[derive(Debug)]
pub struct Flight {
    pub id: u64,
    pub handle: Option<Handle>,
    photo: Rectangle,
    is_closing: bool,
    darkest: f32,
    motion: Motion,
}

impl Flight {
    pub fn opening(id: u64, photo: Rectangle, handle: Option<Handle>) -> Self {
        Self {
            id,
            handle,
            photo,
            is_closing: false,
            darkest: 1.0,
            motion: Motion::new(FLIGHT_MS),
        }
    }

    pub fn closing(id: u64, photo: Rectangle, handle: Option<Handle>, darkest: f32) -> Self {
        Self {
            is_closing: true,
            darkest,
            ..Self::opening(id, photo, handle)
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

// Downscale to FLIGHT_MAX_EDGE for the open/close zoom animation so huge photos stay smooth.
pub fn handle_of(picture: &Picture) -> Handle {
    let (width, height) = picture.0.dimensions();
    let resized = if width.max(height) > FLIGHT_MAX_EDGE {
        let share = FLIGHT_MAX_EDGE as f32 / width.max(height) as f32;
        let target = (
            ((width as f32 * share).round() as u32).max(1),
            ((height as f32 * share).round() as u32).max(1),
        );
        super::thumbnails::resized(
            &picture.0,
            target,
            fast_image_resize::ResizeOptions::new(),
            FilterType::Bilinear,
        )
        .ok()
    } else {
        None
    };
    let image = resized.as_ref().unwrap_or(&picture.0);
    let mut pixels = Vec::with_capacity((image.width() * image.height() * 4) as usize);
    for &[r, g, b] in image.as_raw().as_chunks::<3>().0 {
        pixels.extend_from_slice(&[r, g, b, 255]);
    }
    Handle::from_rgba(image.width(), image.height(), pixels)
}

pub struct Flying<'a> {
    pub flight: &'a Flight,
    pub handle: Option<&'a Handle>,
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
        let place_logical = place * (1.0 / self.scale);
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
            match self.handle {
                Some(handle @ Handle::Rgba { width, height, .. }) if *width > 0 && *height > 0 => {
                    let whole = covering(Size::new(*width as f32, *height as f32), place_logical);
                    if let Some(clip) = place_logical.intersection(&bounds) {
                        let image = Image {
                            filter_method: iced::advanced::image::FilterMethod::Linear,
                            snap: true,
                            ..Image::new(handle.clone())
                        };
                        renderer.with_layer(clip, |renderer| {
                            renderer.draw_image(image, whole, clip);
                        });
                    }
                }
                _ => fill(renderer, place_logical, NO_PICTURE),
            }
        });
    }
}

fn covering(picture: Size, place: Rectangle) -> Rectangle {
    let size = picture * (place.width / picture.width).max(place.height / picture.height);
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
        let picture = Size::new(640.0, 427.0);
        for step in 0..200 {
            let side = |least: f32| (least + step as f32 * 3.7).round();
            let place = Rectangle::new(Point::new(-20.0, 30.0), Size::new(side(7.0), side(5.0)));
            let whole = covering(picture, place);
            assert!(
                whole.width >= place.width - 0.01 && whole.height >= place.height - 0.01,
                "{place:?} {whole:?}"
            );
            assert!(
                (whole.center_x() - place.center_x()).abs() <= 0.01
                    && (whole.center_y() - place.center_y()).abs() <= 0.01,
                "{place:?} {whole:?}"
            );
        }
    }
}
