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
        let axis_aligned = transform.kx == 0.0
            && transform.ky == 0.0
            && transform.sx > 0.0
            && transform.sy > 0.0;

        if opacity == 1.0 && clip_mask.is_none() && axis_aligned {
            let window = Rectangle::with_size(Size::new(
                pixels.width() as f32,
                pixels.height() as f32,
            ));

            if self.copy_scaled(
                handle,
                filter_method,
                Rectangle {
                    x: bounds.x * transform.sx + transform.tx,
                    y: bounds.y * transform.sy + transform.ty,
                    width: bounds.width * transform.sx,
                    height: bounds.height * transform.sy,
                },
                window,
                pixels,
            ) {
                return;
            }
        }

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

    /// Draws a picture that is only scaled and translated straight from the
    /// handle's RGBA bytes, when it is opaque.
    ///
    /// Both `bounds` and `clip_bounds` are in physical pixels, just like in
    /// [`Pipeline::copy`]. This skips both the copy of the picture in
    /// [`Cache`] and `tiny_skia`'s general purpose pixmap blending. Returns
    /// `false` when the picture cannot be drawn this way.
    pub fn copy_scaled(
        &mut self,
        handle: &raster::Handle,
        filter_method: raster::FilterMethod,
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
        let length = u64::from(*width)
            .checked_mul(u64::from(*height))
            .and_then(|count| count.checked_mul(4))
            .and_then(|length| usize::try_from(length).ok());
        let Some(length) = length else {
            return false;
        };
        if *width == 0
            || *height == 0
            || pixels.len() < length
            || !self.cache.borrow_mut().is_opaque(*id, pixels)
        {
            return false;
        }

        let dst_x = bounds.x;
        let dst_y = bounds.y;
        let dst_width = bounds.width;
        let dst_height = bounds.height;
        if dst_width <= 0.0 || dst_height <= 0.0 {
            return true;
        }

        let clip_left = clip_bounds.x.round() as i32;
        let clip_top = clip_bounds.y.round() as i32;
        let clip_right = (clip_bounds.x + clip_bounds.width).round() as i32;
        let clip_bottom = (clip_bounds.y + clip_bounds.height).round() as i32;
        let left = (dst_x.round() as i32).max(clip_left).max(0);
        let top = (dst_y.round() as i32).max(clip_top).max(0);
        let right = ((dst_x + dst_width).round() as i32)
            .min(clip_right)
            .min(target.width() as i32);
        let bottom = ((dst_y + dst_height).round() as i32)
            .min(clip_bottom)
            .min(target.height() as i32);
        if left >= right || top >= bottom {
            return true;
        }

        draw_opaque_scaled(
            pixels,
            Size::new(*width, *height),
            filter_method,
            bounds,
            Rectangle {
                x: left as f32,
                y: top as f32,
                width: (right - left) as f32,
                height: (bottom - top) as f32,
            },
            target,
        );

        true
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
            let (source, _) =
                pixels[from * 4..(from + length) * 4].as_chunks::<4>();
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
        *self.opaque.entry(id).or_insert_with(|| is_opaque(pixels))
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

/// Whether every RGBA pixel of `pixels` is fully opaque.
///
/// The alpha bytes are and-ed together eight pixels at a time, so the hot loop
/// is branchless and auto-vectorizes.
fn is_opaque(pixels: &[u8]) -> bool {
    let (chunks, _) = pixels.as_chunks::<4>();
    let (batches, remainder) = chunks.as_chunks::<8>();
    batches
        .iter()
        .all(|batch| batch.iter().fold(0xFFu8, |acc, p| acc & p[3]) == 0xFF)
        && remainder.iter().all(|pixel| pixel[3] == 0xFF)
}

/// One whole source pixel in 16.16 fixed point.
const FIXED_ONE: f32 = 65536.0;

/// Writes an opaque picture that is only scaled and translated straight into
/// `target`.
///
/// `bounds` is the whole physical area the picture covers, while `region` is
/// the whole-pixel area of `target` that has to be written.
///
/// The source coordinate of every physical pixel is tracked in 16.16 fixed
/// point, whose fractional bits give the blend weights of the linear filter.
fn draw_opaque_scaled(
    source: &[u8],
    size: Size<u32>,
    filter_method: raster::FilterMethod,
    bounds: Rectangle,
    region: Rectangle,
    target: &mut tiny_skia::PixmapMut<'_>,
) {
    let dst_x = bounds.x;
    let dst_y = bounds.y;
    let dst_width = bounds.width;
    let dst_height = bounds.height;
    if dst_width <= 0.0 || dst_height <= 0.0 {
        return;
    }

    let left = region.x as i32;
    let top = region.y as i32;
    let right = (region.x + region.width) as i32;
    let bottom = (region.y + region.height) as i32;
    if left >= right || top >= bottom {
        return;
    }

    let (source, _) = source.as_chunks::<4>();
    let (width, height) = (size.width as usize, size.height as usize);
    let target_width = target.width() as usize;
    let length = (right - left) as usize;
    let target: &mut [u32] = bytemuck::cast_slice_mut(target.data_mut());

    // Source pixels per physical pixel, at the center of the first one drawn.
    let ratio_x = width as f32 / dst_width;
    let ratio_y = height as f32 / dst_height;
    let step_x = (ratio_x * FIXED_ONE) as i64;
    let step_y = (ratio_y * FIXED_ONE) as i64;
    let first_x = (left as f32 + 0.5 - dst_x) * ratio_x;
    let first_y = (top as f32 + 0.5 - dst_y) * ratio_y;

    match filter_method {
        raster::FilterMethod::Nearest => {
            let (last_x, last_y) = (width as i64 - 1, height as i64 - 1);
            let mut v = (first_y * FIXED_ONE) as i64;
            for row in top..bottom {
                let sy = (v >> 16).clamp(0, last_y) as usize;
                let line = &source[sy * width..][..width];
                let to = row as usize * target_width + left as usize;
                let mut u = (first_x * FIXED_ONE) as i64;
                for out in &mut target[to..to + length] {
                    let p = line[(u >> 16).clamp(0, last_x) as usize];
                    *out = u32::from_ne_bytes([p[2], p[1], p[0], 255]);
                    u += step_x;
                }
                v += step_y;
            }
        }
        raster::FilterMethod::Linear => {
            let last_x = (width as i64 - 1) << 16;
            let last_y = (height as i64 - 1) << 16;
            let mut v = ((first_y - 0.5) * FIXED_ONE) as i64;
            for row in top..bottom {
                let cv = v.clamp(0, last_y);
                let y0 = (cv >> 16) as usize;
                let y1 = (y0 + 1).min(height - 1);
                let wy = ((cv >> 8) & 0xFF) as u32;
                let inv_wy = 256 - wy;
                let upper = &source[y0 * width..][..width];
                let lower = &source[y1 * width..][..width];
                let to = row as usize * target_width + left as usize;
                let mut u = ((first_x - 0.5) * FIXED_ONE) as i64;
                for out in &mut target[to..to + length] {
                    let cu = u.clamp(0, last_x);
                    let x0 = (cu >> 16) as usize;
                    let x1 = (x0 + 1).min(width - 1);
                    let wx = ((cu >> 8) & 0xFF) as u32;
                    let inv_wx = 256 - wx;
                    let (w0, w1) = (inv_wx * inv_wy, wx * inv_wy);
                    let (w2, w3) = (inv_wx * wy, wx * wy);
                    let (a, b) = (upper[x0], upper[x1]);
                    let (c, d) = (lower[x0], lower[x1]);
                    let blend = |i: usize| -> u8 {
                        ((u32::from(a[i]) * w0
                            + u32::from(b[i]) * w1
                            + u32::from(c[i]) * w2
                            + u32::from(d[i]) * w3
                            + 32768)
                            >> 16) as u8
                    };
                    *out = u32::from_ne_bytes([
                        blend(2),
                        blend(1),
                        blend(0),
                        255,
                    ]);
                    u += step_x;
                }
                v += step_y;
            }
        }
    }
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
    fn scaled_images_stay_within_the_clip() {
        // A red and a blue pixel, blown up to four physical pixels.
        let image = [255, 0, 0, 255, 0, 0, 255, 255].to_vec();
        let handle = raster::Handle::from_rgba(2, 1, image);
        let mut pixels = tiny_skia::Pixmap::new(6, 1).unwrap();

        let is_copied = Pipeline::new().copy_scaled(
            &handle,
            raster::FilterMethod::Linear,
            area(0.0, 0.0, 4.0, 1.0),
            area(1.0, 0.0, 2.0, 1.0),
            &mut pixels.as_mut(),
        );
        assert!(is_copied);

        // Only the columns inside the clip get written.
        for x in [0_u32, 3, 4, 5] {
            let alpha = pixels.pixel(x, 0).unwrap().alpha();
            assert_eq!(alpha, 0, "column {x} should be untouched");
        }

        // The clipped columns still blend as if the picture was whole.
        //
        // `iced_tiny_skia` stores its pixels in `tiny_skia::Pixmap` in BGRA
        // byte order, so the raw bytes are read instead of going through
        // `PremultipliedColorU8`, where `red()` would return the blue byte
        // and `blue()` the red one.
        for (x, red, blue) in [(1_u32, 191, 64), (2, 64, 191)] {
            let [b, g, r, a] =
                pixels.data()[x as usize * 4..][..4].try_into().unwrap();
            assert_eq!(a, 255, "column {x}");
            assert_eq!(g, 0, "column {x}");
            assert!(
                r.abs_diff(red) <= 2,
                "column {x}: red is {r} instead of {red}"
            );
            assert!(
                b.abs_diff(blue) <= 2,
                "column {x}: blue is {b} instead of {blue}"
            );
        }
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
