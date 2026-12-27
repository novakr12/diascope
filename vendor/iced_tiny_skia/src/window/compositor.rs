use crate::core::{Color, Rectangle, Size};
use crate::graphics::compositor::{self, Information};
use crate::graphics::damage;
use crate::graphics::error::{self, Error};
use crate::graphics::{self, Shell, Viewport};
use crate::{Layer, Renderer, Settings};

use std::collections::VecDeque;
use std::num::NonZeroU32;

pub struct Compositor {
    context: softbuffer::Context<Box<dyn compositor::Display>>,
    settings: Settings,
}

pub struct Surface {
    window: softbuffer::Surface<
        Box<dyn compositor::Display>,
        Box<dyn compositor::Window>,
    >,
    clip_mask: tiny_skia::Mask,
    layer_stack: VecDeque<Vec<Layer>>,
    background_color: Color,
    max_age: u8,
}

impl crate::graphics::Compositor for Compositor {
    type Renderer = Renderer;
    type Surface = Surface;

    async fn with_backend(
        settings: graphics::Settings,
        display: impl compositor::Display,
        _compatible_window: impl compositor::Window,
        _shell: Shell,
        backend: Option<&str>,
    ) -> Result<Self, Error> {
        match backend {
            None | Some("tiny-skia") | Some("tiny_skia") => {
                Ok(new(settings.into(), display))
            }
            Some(backend) => Err(Error::GraphicsAdapterNotFound {
                backend: "tiny-skia",
                reason: error::Reason::DidNotMatch {
                    preferred_backend: backend.to_owned(),
                },
            }),
        }
    }

    fn create_renderer(&self) -> Self::Renderer {
        Renderer::new(
            self.settings.default_font,
            self.settings.default_text_size,
        )
    }

    fn create_surface<W: compositor::Window + Clone>(
        &mut self,
        window: W,
        width: u32,
        height: u32,
    ) -> Self::Surface {
        let window = softbuffer::Surface::new(
            &self.context,
            Box::new(window.clone()) as _,
        )
        .expect("Create softbuffer surface for window");

        let mut surface = Surface {
            window,
            clip_mask: tiny_skia::Mask::new(1, 1).expect("Create clip mask"),
            layer_stack: VecDeque::new(),
            background_color: Color::BLACK,
            max_age: 0,
        };

        if width > 0 && height > 0 {
            self.configure_surface(&mut surface, width, height);
        }

        surface
    }

    fn configure_surface(
        &mut self,
        surface: &mut Self::Surface,
        width: u32,
        height: u32,
    ) {
        surface
            .window
            .resize(
                NonZeroU32::new(width).expect("Non-zero width"),
                NonZeroU32::new(height).expect("Non-zero height"),
            )
            .expect("Resize surface");

        surface.clip_mask =
            tiny_skia::Mask::new(width, height).expect("Create clip mask");
        surface.layer_stack.clear();
    }

    fn information(&self) -> Information {
        Information {
            adapter: String::from("CPU"),
            backend: String::from("tiny-skia"),
        }
    }

    fn present(
        &mut self,
        renderer: &mut Self::Renderer,
        surface: &mut Self::Surface,
        viewport: &Viewport,
        background_color: Color,
        on_pre_present: impl FnOnce(),
    ) -> Result<(), compositor::SurfaceError> {
        present(
            renderer,
            surface,
            viewport,
            background_color,
            on_pre_present,
        )
    }

    fn screenshot(
        &mut self,
        renderer: &mut Self::Renderer,
        viewport: &Viewport,
        background_color: Color,
    ) -> Vec<u8> {
        screenshot(renderer, viewport, background_color)
    }
}

pub fn new(
    settings: Settings,
    display: impl compositor::Display,
) -> Compositor {
    #[allow(unsafe_code)]
    let context = softbuffer::Context::new(Box::new(display) as _)
        .expect("Create softbuffer context");

    Compositor { context, settings }
}

pub fn present(
    renderer: &mut Renderer,
    surface: &mut Surface,
    viewport: &Viewport,
    background_color: Color,
    on_pre_present: impl FnOnce(),
) -> Result<(), compositor::SurfaceError> {
    let physical_size = viewport.physical_size();

    let mut buffer = surface
        .window
        .buffer_mut()
        .map_err(|_| compositor::SurfaceError::Lost)?;

    let last_layers = {
        let age = buffer.age();

        surface.max_age = surface.max_age.max(age);
        surface.layer_stack.truncate(surface.max_age as usize);

        if age > 0 {
            surface.layer_stack.get(age as usize - 1)
        } else {
            None
        }
    };

    let damage = last_layers
        .and_then(|last_layers| {
            (surface.background_color == background_color).then(|| {
                changed_areas(
                    last_layers,
                    renderer.layers(),
                    viewport.logical_size(),
                )
            })
        })
        .unwrap_or_else(|| vec![Rectangle::with_size(viewport.logical_size())]);

    if damage.is_empty() {
        if let Some(last_layers) = last_layers {
            surface.layer_stack.push_front(last_layers.clone());
        }
    } else {
        surface.layer_stack.push_front(renderer.layers().to_vec());
        surface.background_color = background_color;

        let mut pixels = tiny_skia::PixmapMut::from_bytes(
            bytemuck::cast_slice_mut(&mut buffer),
            physical_size.width,
            physical_size.height,
        )
        .expect("Create pixel map");

        renderer.draw(
            &mut pixels,
            &mut surface.clip_mask,
            viewport,
            &damage,
            background_color,
        );
    }

    on_pre_present();
    buffer
        .present()
        .map_err(|_| compositor::SurfaceError::Lost)?;
    wait_for_screen();
    Ok(())
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn wait_for_screen() {
    #[link(name = "dwmapi")]
    unsafe extern "system" {
        fn DwmFlush() -> i32;
    }

    let _ = unsafe { DwmFlush() };
}

#[cfg(not(windows))]
fn wait_for_screen() {}

pub fn screenshot(
    renderer: &mut Renderer,
    viewport: &Viewport,
    background_color: Color,
) -> Vec<u8> {
    let size = viewport.physical_size();

    let mut offscreen_buffer: Vec<u32> =
        vec![0; size.width as usize * size.height as usize];

    let mut clip_mask = tiny_skia::Mask::new(size.width, size.height)
        .expect("Create clip mask");

    renderer.draw(
        &mut tiny_skia::PixmapMut::from_bytes(
            bytemuck::cast_slice_mut(&mut offscreen_buffer),
            size.width,
            size.height,
        )
        .expect("Create offscreen pixel map"),
        &mut clip_mask,
        viewport,
        &[Rectangle::with_size(Size::new(
            size.width as f32,
            size.height as f32,
        ))],
        background_color,
    );

    offscreen_buffer.iter().fold(
        Vec::with_capacity(offscreen_buffer.len() * 4),
        |mut acc, pixel| {
            const A_MASK: u32 = 0xFF_00_00_00;
            const R_MASK: u32 = 0x00_FF_00_00;
            const G_MASK: u32 = 0x00_00_FF_00;
            const B_MASK: u32 = 0x00_00_00_FF;

            let a = ((A_MASK & pixel) >> 24) as u8;
            let r = ((R_MASK & pixel) >> 16) as u8;
            let g = ((G_MASK & pixel) >> 8) as u8;
            let b = (B_MASK & pixel) as u8;

            acc.extend([r, g, b, a]);
            acc
        },
    )
}

fn changed_areas(
    previous: &[Layer],
    current: &[Layer],
    window: Size,
) -> Vec<Rectangle> {
    let damage = damage::diff(
        previous,
        current,
        |layer| vec![layer.bounds],
        Layer::damage,
    );
    merge_large(damage::group(damage, Rectangle::with_size(window)), window)
}

fn merge_large(damage: Vec<Rectangle>, window: Size) -> Vec<Rectangle> {
    let area: f32 = damage.iter().map(|r| r.width * r.height).sum();
    match damage.split_first() {
        Some((first, rest))
            if !rest.is_empty()
                && area > window.width * window.height * 0.35 =>
        {
            vec![rest.iter().fold(*first, |all, r| all.union(r))]
        }
        _ => damage,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::image::{self, Handle};
    use crate::core::renderer::{Quad, Renderer as _};
    use crate::core::text::{self, Renderer as _};
    use crate::core::{Border, Font, Pixels, Point, alignment};

    #[test]
    fn merges_only_repaints_that_cover_much_of_the_window() {
        let window = Size::new(100.0, 100.0);
        let small =
            vec![Rectangle::new(Point::ORIGIN, Size::new(10.0, 10.0)); 3];
        assert_eq!(merge_large(small.clone(), window), small);
        let big = vec![
            Rectangle::new(Point::ORIGIN, Size::new(60.0, 40.0)),
            Rectangle::new(Point::new(20.0, 50.0), Size::new(70.0, 30.0)),
        ];
        assert_eq!(
            merge_large(big, window),
            vec![Rectangle::new(Point::ORIGIN, Size::new(90.0, 80.0))]
        );
    }

    const ROUNDING: u8 = 2;
    const WINDOW: Size = Size::new(96.0, 64.0);
    const LAYERS: [Rectangle; 3] = [
        Rectangle {
            x: 0.0,
            y: 0.0,
            width: 96.0,
            height: 64.0,
        },
        Rectangle {
            x: 20.0,
            y: 14.0,
            width: 70.0,
            height: 50.0,
        },
        Rectangle {
            x: 20.0,
            y: 14.0,
            width: 70.0,
            height: 50.0,
        },
    ];

    #[derive(Clone)]
    struct Item {
        layer: usize,
        kind: u32,
        place: Rectangle,
        color: Color,
    }

    struct Random(u64);

    impl Random {
        fn below(&mut self, end: u32) -> u32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % u64::from(end)) as u32
        }

        fn color(&mut self) -> Color {
            let mut part = || self.below(256) as u8;
            Color::from_rgb8(part(), part(), part())
        }

        fn item(&mut self) -> Item {
            let at = Point::new(
                self.below(110) as f32 - 10.0,
                self.below(80) as f32 - 10.0,
            );
            let size = [8.0, 16.0, 24.0][self.below(3) as usize];
            Item {
                layer: self.below(3) as usize,
                kind: self.below(6),
                place: Rectangle::new(at, Size::new(size * 1.5, size)),
                color: self.color(),
            }
        }

        fn change(&mut self, items: &mut Vec<Item>) {
            let index = self.below(items.len() as u32) as usize;
            match self.below(5) {
                0 => items[index].color = self.color(),
                1 => items[index] = self.item(),
                2 => drop(items.remove(index)),
                3 => items.push(self.item()),
                _ => {
                    let distance = self.below(30) as f32 - 15.0;
                    for item in items.iter_mut().filter(|item| item.layer == 1)
                    {
                        item.place.y += distance;
                    }
                }
            }
        }
    }

    fn draw_item(
        renderer: &mut Renderer,
        item: &Item,
        photos: &[Handle; 2],
        scale: f32,
    ) {
        let Item { place, color, .. } = *item;
        let clip = LAYERS[item.layer];
        match item.kind {
            0 | 1 => {
                let border = Border {
                    color: Color::WHITE,
                    width: item.kind as f32,
                    radius: (item.kind as f32 * 3.0).into(),
                };
                let quad = Quad {
                    bounds: place,
                    border,
                    ..Quad::default()
                };
                renderer.fill_quad(quad, color);
            }
            2 | 3 => {
                let handle = photos[item.kind as usize - 2].clone();
                let size = Size::new(24.0 / scale, 16.0 / scale);
                let place = Rectangle::new(place.position(), size);
                image::Renderer::draw_image(
                    renderer,
                    image::Image::new(handle),
                    place,
                    clip,
                );
            }
            kind => {
                let (align_x, align_y) = if kind == 4 {
                    (text::Alignment::Left, alignment::Vertical::Top)
                } else {
                    (text::Alignment::Right, alignment::Vertical::Center)
                };
                let line = text::Text {
                    content: Renderer::CHECKMARK_ICON.to_string(),
                    bounds: Size::INFINITE,
                    size: Pixels(place.height),
                    line_height: text::LineHeight::default(),
                    font: Renderer::ICON_FONT,
                    align_x,
                    align_y,
                    shaping: text::Shaping::Basic,
                    wrapping: text::Wrapping::None,
                };
                renderer.fill_text(line, place.position(), color, clip);
            }
        }
    }

    fn scene(items: &[Item], photos: &[Handle; 2], scale: f32) -> Renderer {
        let mut renderer = Renderer::new(Font::DEFAULT, Pixels(16.0));
        renderer.reset(Rectangle::with_size(WINDOW));
        for (layer, bounds) in LAYERS.into_iter().enumerate() {
            renderer.with_layer(bounds, |renderer| {
                for item in items.iter().filter(|item| item.layer == layer) {
                    draw_item(renderer, item, photos, scale);
                }
            });
        }
        renderer
    }

    #[test]
    fn a_partial_repaint_looks_like_a_full_one() {
        let photo = |alpha: u8| {
            let pixels = (0..24 * 16_u32)
                .flat_map(|n| [n as u8, (n / 24 * 16) as u8, 90, alpha])
                .collect::<Vec<_>>();
            Handle::from_rgba(24, 16, pixels)
        };
        let photos = [photo(255), photo(120)];
        let window = Rectangle::with_size(WINDOW);
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let size = Size::new(
                (WINDOW.width * scale) as u32,
                (WINDOW.height * scale) as u32,
            );
            let viewport = Viewport::with_physical_size(size, scale);
            let mut mask =
                tiny_skia::Mask::new(size.width, size.height).unwrap();
            let mut paint = |renderer: &mut Renderer,
                             pixels: &mut tiny_skia::Pixmap,
                             damage: &[Rectangle]| {
                renderer.draw(
                    &mut pixels.as_mut(),
                    &mut mask,
                    &viewport,
                    damage,
                    Color::BLACK,
                );
            };
            for seed in 1..60_u64 {
                let mut random = Random(seed * 7_919);
                let mut items: Vec<_> =
                    (0..12).map(|_| random.item()).collect();
                let mut before = scene(&items, &photos, scale);
                random.change(&mut items);
                let mut after = scene(&items, &photos, scale);
                let new =
                    || tiny_skia::Pixmap::new(size.width, size.height).unwrap();
                let (mut partial, mut full) = (new(), new());

                paint(&mut before, &mut partial, &[window]);
                let damage =
                    changed_areas(before.layers(), after.layers(), WINDOW);
                paint(&mut after, &mut partial, &damage);
                paint(&mut after, &mut full, &[window]);

                let parts = partial.data().iter().zip(full.data());
                let wrong = parts
                    .enumerate()
                    .find(|(_, (a, b))| a.abs_diff(**b) > ROUNDING)
                    .map(|(index, _)| index as u32 / 4)
                    .map(|index| (index % size.width, index / size.width));
                assert_eq!(wrong, None, "scale {scale}, seed {seed}");
            }
        }
    }
}
