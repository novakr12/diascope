#![cfg(target_os = "linux")]

mod library_support;
use library_support::*;

use std::sync::Arc;

use diascope::thumbs::{ThumbCache, ThumbSize};
use image::{DynamicImage, GrayImage, ImageFormat, Luma, RgbImage};

fn peak_mib() -> usize {
    let status = std::fs::read_to_string("/proc/self/status").expect("process status");
    let peak = status.lines().find_map(|line| line.strip_prefix("VmHWM:"));
    let kib = peak.and_then(|peak| peak.split_whitespace().next());
    kib.expect("peak").parse::<usize>().expect("number") / 1024
}

fn gray_200_megapixels() -> Vec<u8> {
    let tile = DynamicImage::from(GrayImage::from_pixel(8, 8, Luma([128])));
    let mut jpeg = encode(&tile, ImageFormat::Jpeg);
    assert!(jpeg.ends_with(&[0b0010_1011, 0xFF, 0xD9]));
    jpeg.truncate(jpeg.len() - 3);
    let frame = jpeg.windows(2).position(|pair| pair == [0xFF, 0xC0]);
    let size = frame.expect("frame header") + 5;
    jpeg[size..size + 2].copy_from_slice(&12_240u16.to_be_bytes());
    jpeg[size + 2..size + 4].copy_from_slice(&16_320u16.to_be_bytes());
    let blocks = 16_320 / 8 * 12_240 / 8;
    jpeg.extend([0x28, 0xA2, 0x8A].repeat(blocks / 4));
    jpeg.extend([0xFF, 0xD9]);
    jpeg
}

#[tokio::test(flavor = "multi_thread")]
async fn huge_photos_need_little_memory() {
    let sandbox = Sandbox::new();
    let cache = ThumbCache::new(&sandbox.cache);
    sandbox.write("200mp.jpg", gray_200_megapixels());
    let before = peak_mib();
    for (size, expected) in [(ThumbSize::Sm, (480, 360)), (ThumbSize::Lg, (1600, 1200))] {
        let item = photo_item("200mp.jpg");
        let answer = cache.get_or_generate(&sandbox.root, &item, size).await;
        let (jpeg, _) = answer.expect("200 megapixel thumbnail");
        let thumb = image::load_from_memory(&jpeg).expect("decode thumbnail");
        assert_eq!((thumb.width(), thumb.height()), expected);
    }
    let used = peak_mib() - before;
    assert!(used < 100, "200 megapixel JPEG took {used} MiB");

    let png = DynamicImage::from(RgbImage::new(5000, 4000));
    sandbox.write("big.png", encode(&png, ImageFormat::Png));
    drop(png);
    let before = peak_mib();
    let cache = Arc::new(cache);
    let jobs: Vec<_> = (0..8)
        .map(|mtime_ns| {
            let (cache, root) = (Arc::clone(&cache), sandbox.root.clone());
            let mut item = photo_item("big.png");
            item.mtime_ns = mtime_ns;
            tokio::spawn(async move { cache.get_or_generate(&root, &item, ThumbSize::Sm).await })
        })
        .collect();
    for job in jobs {
        job.await.expect("job").expect("thumbnail");
    }
    let used = peak_mib() - before;
    assert!(used < 300, "8 big PNGs at once took {used} MiB");
}
