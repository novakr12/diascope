use crate::core::image as raster;
use crate::core::{Rectangle, Size};
use crate::graphics;

use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::RefCell;
use std::collections::hash_map;

#[derive(Debug)]
pub struct Pipeline {
    cache: RefCell<Cache>,
}

impl Pipeline {
    pub fn new() -> Self {
        Self {
            cache: RefCell::new(Cache::default()),
        }
    }

    pub fn load(
        &self,
        handle: &raster::Handle,
    ) -> Result<raster::Allocation, raster::Error> {
        let mut cache = self.cache.borrow_mut();
        let image = cache.allocate(handle)?;

        #[allow(unsafe_code)]
        Ok(unsafe {
            raster::allocate(handle, Size::new(image.width(), image.height()))
        })
    }

    pub fn dimensions(&self, handle: &raster::Handle) -> Option<Size<u32>> {
        let mut cache = self.cache.borrow_mut();
        let image = cache.allocate(handle).ok()?;

        Some(Size::new(image.width(), image.height()))
    }

    pub fn draw(
        &mut self,
        handle: &raster::Handle,
        filter_method: raster::FilterMethod,
        bounds: Rectangle,
        opacity: f32,
        pixels: &mut tiny_skia::PixmapMut<'_>,
        transform: tiny_skia::Transform,
        clip_mask: Option<&tiny_skia::Mask>,
    ) {
        let mut cache = self.cache.borrow_mut();

        let Ok(image) = cache.allocate(handle) else {
            return;
        };

        let width_scale = bounds.width / image.width() as f32;
        let height_scale = bounds.height / image.height() as f32;

        let transform = transform
            .pre_translate(bounds.x, bounds.y)
            .pre_scale(width_scale, height_scale);

        let quality = match filter_method {
            raster::FilterMethod::Linear => tiny_skia::FilterQuality::Bilinear,
            raster::FilterMethod::Nearest => tiny_skia::FilterQuality::Nearest,
        };

        pixels.draw_pixmap(
            0,
            0,
            image,
            &tiny_skia::PixmapPaint {
                quality,
                opacity,
                ..Default::default()
            },
            transform,
            clip_mask,
        );
    }

    pub fn copy(
        &mut self,
        handle: &raster::Handle,
        bounds: Rectangle,
        clip_bounds: Rectangle,
        target: &mut tiny_skia::PixmapMut<'_>,
    ) -> bool {
        let raster::Handle::Rgba {
            id,
            width,
            height,
            pixels,
        } = handle
        else {
            return false;
        };
        let has_same_size = (bounds.width - *width as f32).abs() < 0.01
            && (bounds.height - *height as f32).abs() < 0.01;
        if !has_same_size || !self.cache.borrow_mut().is_opaque(*id, pixels) {
            return false;
        }

        let (x, y) = (bounds.x.round() as i32, bounds.y.round() as i32);
        let clip_right = (clip_bounds.x + clip_bounds.width).round() as i32;
        let clip_bottom = (clip_bounds.y + clip_bounds.height).round() as i32;
        let left = x.max(clip_bounds.x.round() as i32).max(0);
        let top = y.max(clip_bounds.y.round() as i32).max(0);
        let right = (x + *width as i32)
            .min(clip_right)
            .min(target.width() as i32);
        let bottom = (y + *height as i32)
            .min(clip_bottom)
            .min(target.height() as i32);
        if left >= right || top >= bottom {
            return true;
        }

        let target_width = target.width() as usize;
        let target: &mut [u32] = bytemuck::cast_slice_mut(target.data_mut());
        let length = (right - left) as usize;
        for row in top..bottom {
            let from =
                (row - y) as usize * *width as usize + (left - x) as usize;
            let to = row as usize * target_width + left as usize;
            let source = pixels[from * 4..(from + length) * 4].chunks_exact(4);
            for (target, p) in target[to..to + length].iter_mut().zip(source) {
                *target = u32::from_ne_bytes([p[2], p[1], p[0], 255]);
            }
        }
        true
    }

    pub fn trim_cache(&mut self) {
        self.cache.borrow_mut().trim();
    }
}

#[derive(Debug, Default)]
struct Cache {
    entries: FxHashMap<raster::Id, Option<Entry>>,
    opaque: FxHashMap<raster::Id, bool>,
    hits: FxHashSet<raster::Id>,
}

impl Cache {
    pub fn allocate(
        &mut self,
        handle: &raster::Handle,
    ) -> Result<tiny_skia::PixmapRef<'_>, raster::Error> {
        let id = handle.id();

        if let hash_map::Entry::Vacant(entry) = self.entries.entry(id) {
            let image = match graphics::image::load(handle) {
                Ok(image) => image,
                Err(error) => {
                    let _ = entry.insert(None);

                    return Err(error);
                }
            };

            if image.width() == 0 || image.height() == 0 {
                return Err(raster::Error::Empty);
            }

            let mut buffer =
                vec![0u32; image.width() as usize * image.height() as usize];

            for (i, pixel) in image.pixels().enumerate() {
                let [r, g, b, a] = pixel.0;

                buffer[i] = bytemuck::cast(
                    tiny_skia::ColorU8::from_rgba(b, g, r, a).premultiply(),
                );
            }

            let _ = entry.insert(Some(Entry {
                width: image.width(),
                height: image.height(),
                pixels: buffer,
            }));
        }

        let _ = self.hits.insert(id);

        Ok(self
            .entries
            .get(&id)
            .unwrap()
            .as_ref()
            .map(|entry| {
                tiny_skia::PixmapRef::from_bytes(
                    bytemuck::cast_slice(&entry.pixels),
                    entry.width,
                    entry.height,
                )
                .expect("Build pixmap from image bytes")
            })
            .expect("Image should be allocated"))
    }

    fn is_opaque(&mut self, id: raster::Id, pixels: &[u8]) -> bool {
        let _ = self.hits.insert(id);
        *self.opaque.entry(id).or_insert_with(|| {
            pixels.chunks_exact(4).all(|pixel| pixel[3] == 255)
        })
    }

    fn trim(&mut self) {
        self.entries.retain(|key, _| self.hits.contains(key));
        self.opaque.retain(|key, _| self.hits.contains(key));
        self.hits.clear();
    }
}

#[derive(Debug)]
struct Entry {
    width: u32,
    height: u32,
    pixels: Vec<u32>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{Point, Size};

    const RED: [u8; 4] = [255, 0, 0, 255];

    fn drawn(
        bounds: Rectangle,
        clip: Rectangle,
        alpha: u8,
    ) -> (bool, tiny_skia::Pixmap) {
        let mut pixels = tiny_skia::Pixmap::new(20, 20).unwrap();
        let mut pipeline = Pipeline::new();
        let image = [[255, 0, 0, alpha]; 12].concat();
        let handle = raster::Handle::from_rgba(4, 3, image);
        let is_copied =
            pipeline.copy(&handle, bounds, clip, &mut pixels.as_mut());
        if !is_copied {
            pipeline.draw(
                &handle,
                raster::FilterMethod::Linear,
                bounds,
                1.0,
                &mut pixels.as_mut(),
                tiny_skia::Transform::identity(),
                None,
            );
        }
        (is_copied, pixels)
    }

    fn painted(pixels: &tiny_skia::Pixmap) -> Rectangle {
        let spots: Vec<(f32, f32)> = (0..400)
            .filter(|spot| pixels.pixels()[*spot as usize].alpha() > 0)
            .map(|spot| ((spot % 20) as f32, (spot / 20) as f32))
            .collect();
        let (x, y) = spots[0];
        let (right, bottom) = spots[spots.len() - 1];
        Rectangle::new(
            Point::new(x, y),
            Size::new(right - x + 1.0, bottom - y + 1.0),
        )
    }

    fn area(x: f32, y: f32, width: f32, height: f32) -> Rectangle {
        Rectangle::new(Point::new(x, y), Size::new(width, height))
    }

    #[test]
    fn copies_opaque_images_of_the_same_size_within_the_clip() {
        let (is_copied, pixels) =
            drawn(area(2.0, 5.0, 4.0, 3.0), area(3.0, 0.0, 20.0, 7.0), 255);
        assert!(is_copied);
        assert_eq!(painted(&pixels), area(3.0, 5.0, 3.0, 2.0));
        let blue_first = pixels.data()[(5 * 20 + 3) * 4..][..4].to_vec();
        assert_eq!(blue_first, [RED[2], RED[1], RED[0], RED[3]]);
    }

    #[test]
    fn images_outside_the_window_are_cut_off() {
        let window = area(0.0, 0.0, 20.0, 20.0);
        let (_, pixels) = drawn(area(-2.0, 18.0, 4.0, 3.0), window, 255);
        assert_eq!(painted(&pixels), area(0.0, 18.0, 2.0, 2.0));
        let (is_copied, pixels) =
            drawn(area(30.0, 30.0, 4.0, 3.0), window, 255);
        assert!(
            is_copied && pixels.pixels().iter().all(|pixel| pixel.alpha() == 0)
        );
    }

    #[test]
    fn transparent_and_scaled_images_are_blended() {
        let window = area(0.0, 0.0, 20.0, 20.0);
        assert!(!drawn(area(2.0, 5.0, 4.0, 3.0), window, 128).0);
        assert!(!drawn(area(2.0, 5.0, 8.0, 6.0), window, 255).0);
    }

    #[test]
    fn enlarged_images_start_where_they_should() {
        let window = area(0.0, 0.0, 20.0, 20.0);
        let (_, pixels) = drawn(area(7.0, 5.0, 12.0, 9.0), window, 255);
        assert_eq!(painted(&pixels), area(7.0, 5.0, 12.0, 9.0));
    }

    #[test]
    fn icons_stay_sharp_at_every_scale_factor() {
        let icon = (0..18 * 18_u32)
            .flat_map(|n| [255, 255, 255, ((n % 18 + n / 18) % 2 * 255) as u8])
            .collect::<Vec<_>>();
        let handle = raster::Handle::from_rgba(18, 18, icon);
        for scale in [1.0_f32, 1.25, 1.5, 1.75, 2.0] {
            for at in 0..60_u32 {
                let bounds = Rectangle::new(
                    Point::new(at as f32 / scale, 3.0 / scale),
                    Size::new(18.0 / scale, 18.0 / scale),
                );
                let mut pixels = tiny_skia::Pixmap::new(80, 24).unwrap();
                Pipeline::new().draw(
                    &handle,
                    raster::FilterMethod::Linear,
                    bounds,
                    1.0,
                    &mut pixels.as_mut(),
                    tiny_skia::Transform::from_scale(scale, scale),
                    None,
                );
                for n in 0..18 * 18 {
                    let (x, y) = (n % 18, n / 18);
                    let alpha = pixels.pixel(at + x, 3 + y).unwrap().alpha();
                    let expected = ((x + y) % 2 * 255) as u8;
                    assert!(
                        alpha.abs_diff(expected) < 6,
                        "scale {scale}, position {at}"
                    );
                }
            }
        }
    }
}
