mod library_support;
use library_support::*;

use std::process::Command;

use diascope::db::{MediaItem, MediaQuery};
use diascope::thumbs::{ThumbCache, ThumbSize};
use image::{ImageFormat, Rgb, RgbImage, Rgba, RgbaImage};

const SIZES: [ThumbSize; 2] = [ThumbSize::Sm, ThumbSize::Lg];

const TURNED: [[usize; 4]; 8] = [
    [0, 1, 2, 3],
    [1, 0, 3, 2],
    [3, 2, 1, 0],
    [2, 3, 0, 1],
    [0, 2, 1, 3],
    [2, 0, 3, 1],
    [3, 1, 2, 0],
    [1, 3, 0, 2],
];

async fn thumb(
    sandbox: &Sandbox,
    item: &MediaItem,
    size: ThumbSize,
) -> Result<(Vec<u8>, &'static str), String> {
    ThumbCache::new(&sandbox.cache)
        .get_or_generate(&sandbox.root, item, size)
        .await
}

fn shrunk_to(width: u32, height: u32, edge: u32) -> (u32, u32) {
    let longest = width.max(height);
    if longest <= edge {
        return (width, height);
    }
    let short = |side: u32| {
        let side = f64::from(side) * f64::from(edge) / f64::from(longest);
        (side.round() as u32).max(1)
    };
    if width >= height {
        (edge, short(height))
    } else {
        (short(width), edge)
    }
}

fn turned(width: u32, height: u32, orientation: u16) -> (u32, u32) {
    if (5..=8).contains(&orientation) {
        (height, width)
    } else {
        (width, height)
    }
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn set_jpeg_size(jpeg: &mut [u8], marker: &[u8]) {
    let at = jpeg
        .windows(2)
        .position(|pair| pair == marker)
        .expect("jpeg size marker");
    jpeg[at + 5..at + 7].copy_from_slice(&65535u16.to_be_bytes());
    jpeg[at + 7..at + 9].copy_from_slice(&65535u16.to_be_bytes());
}

#[tokio::test]
async fn every_exif_orientation_is_turned_upright() {
    let sandbox = Sandbox::new();
    let big = quarters(1000, 600);
    sandbox.write("big.jpg", encode(&big.clone().into(), ImageFormat::Jpeg));
    sandbox.write("big.png", encode(&big.into(), ImageFormat::Png));
    let small = quarters(100, 60);
    sandbox.write("small.jpg", encode(&small.into(), ImageFormat::Jpeg));

    let pictures = [
        ("big.jpg", (1000u32, 600u32), (480u32, 288u32)),
        ("big.png", (1000, 600), (480, 288)),
        ("small.jpg", (100, 60), (100, 60)),
    ];

    for (name, full, reduced) in pictures {
        for orientation in 1..=8u16 {
            let mut item = photo_item(name);
            item.orientation = orientation;
            item.mtime_ns = i64::from(orientation);
            for size in SIZES {
                let (bytes, _) = thumb(&sandbox, &item, size)
                    .await
                    .unwrap_or_else(|err| panic!("{name} o{orientation} {size:?}: {err}"));
                let image = decode(&bytes);
                let base = match size {
                    ThumbSize::Sm => reduced,
                    ThumbSize::Lg | ThumbSize::Original(_) => full,
                };
                let (width, height) = turned(base.0, base.1, orientation);
                assert_eq!(
                    (image.width(), image.height()),
                    (width, height),
                    "{name} o{orientation} {size:?}"
                );
                let expected = TURNED[usize::from(orientation - 1)].map(|at| CORNERS[at]);
                assert_colors(
                    corners(&image),
                    expected,
                    24,
                    &format!("{name} o{orientation} {size:?}"),
                );
            }
        }
    }
}

#[tokio::test]
async fn jpeg_variants_decode_at_reduced_scale() {
    let sandbox = Sandbox::new();
    let variants: [(&str, &[u8], i32); 4] = [
        (
            "baseline.jpg",
            include_bytes!("library_support/fixtures/baseline.jpg"),
            24,
        ),
        (
            "progressive.jpg",
            include_bytes!("library_support/fixtures/progressive.jpg"),
            24,
        ),
        (
            "restart.jpg",
            include_bytes!("library_support/fixtures/restart.jpg"),
            24,
        ),
        (
            "cmyk.jpg",
            include_bytes!("library_support/fixtures/cmyk.jpg"),
            60,
        ),
    ];

    for (name, bytes, tolerance) in variants {
        sandbox.write(name, bytes);
        let item = photo_item(name);
        let (sm, mime) = thumb(&sandbox, &item, ThumbSize::Sm)
            .await
            .unwrap_or_else(|err| panic!("{name}: {err}"));
        assert_eq!(mime, "image/jpeg");
        let image = decode(&sm);
        assert_eq!((image.width(), image.height()), (480, 288), "{name}");
        assert_colors(corners(&image), CORNERS, tolerance, name);

        let (lg, _) = thumb(&sandbox, &item, ThumbSize::Lg)
            .await
            .unwrap_or_else(|err| panic!("{name}: {err}"));
        let image = decode(&lg);
        assert_eq!((image.width(), image.height()), (1000, 600), "{name}");
    }

    sandbox.write(
        "gray.jpg",
        include_bytes!("library_support/fixtures/gray.jpg"),
    );
    let item = photo_item("gray.jpg");
    let (sm, _) = thumb(&sandbox, &item, ThumbSize::Sm).await.expect("gray");
    let image = decode(&sm);
    assert_eq!((image.width(), image.height()), (480, 288));
    let gray = |value: u8| [value; 3];
    let found = corners(&image);
    let expected = [gray(87), gray(130), gray(52), gray(202)];
    assert_colors(found, expected, 24, "gray");
    for (index, corner) in found.into_iter().enumerate() {
        assert_color(corner, [corner[0]; 3], 2, &format!("gray corner {index}"));
    }
    let (lg, _) = thumb(&sandbox, &item, ThumbSize::Lg)
        .await
        .expect("gray large");
    let image = decode(&lg);
    assert_eq!((image.width(), image.height()), (1000, 600));
}

#[tokio::test]
async fn sizes_never_exceed_the_limit_and_never_reach_zero() {
    let sandbox = Sandbox::new();
    let shapes = [
        (1u32, 1u32),
        (1, 3000),
        (3000, 1),
        (2, 2),
        (7, 5),
        (479, 480),
        (481, 480),
        (1601, 3),
        (1999, 1333),
        (3000, 10),
    ];

    for (width, height) in shapes {
        let picture = quarters(width, height);
        for (extension, format) in [("jpg", ImageFormat::Jpeg), ("png", ImageFormat::Png)] {
            let name = format!("{width}x{height}.{extension}");
            sandbox.write(&name, encode(&picture.clone().into(), format));
            let item = photo_item(&name);
            for size in SIZES {
                let (bytes, _) = thumb(&sandbox, &item, size)
                    .await
                    .unwrap_or_else(|err| panic!("{name} {size:?}: {err}"));
                let image = decode(&bytes);
                let expected = shrunk_to(width, height, size.max_edge());
                assert_eq!((image.width(), image.height()), expected, "{name} {size:?}");
            }
        }
    }
}

#[tokio::test]
async fn reduced_scale_never_loses_visible_detail() {
    let sandbox = Sandbox::new();
    for (name, width, height) in [("wide.jpg", 1000, 24), ("tall.jpg", 24, 1000)] {
        let stripes = RgbImage::from_fn(width, height, |x, y| {
            let along = if width > height { x } else { y };
            Rgb([if along / 2 % 2 == 0 { 255 } else { 0 }; 3])
        });
        sandbox.write(name, encode(&stripes.into(), ImageFormat::Jpeg));
        let answer = thumb(&sandbox, &photo_item(name), ThumbSize::Sm).await;
        let image = decode(&answer.expect(name).0);
        assert_eq!(image.width().max(image.height()), 480);
        let bright = image.pixels().filter(|pixel| pixel.0[1] > 200).count();
        let dark = image.pixels().filter(|pixel| pixel.0[1] < 55).count();
        let tenth = image.pixels().len() / 10;
        assert!(bright > tenth && dark > tenth, "{name}: {bright} {dark}");
    }
}

#[tokio::test]
async fn transparent_pixels_show_the_gallery_background() {
    let sandbox = Sandbox::new();
    let background = [0x0e, 0x0e, 0x10];
    let right = [230, 220, 40];
    for (name, width, height) in [("small.png", 60u32, 40u32), ("wide.png", 1000, 600)] {
        let picture = RgbaImage::from_fn(width, height, |x, _| {
            if x * 2 >= width {
                Rgba([230, 220, 40, 255])
            } else {
                Rgba([255, 0, 0, 0])
            }
        });
        sandbox.write(name, encode(&picture.into(), ImageFormat::Png));
        let item = photo_item(name);
        let sizes = if width < 500 { &SIZES[..] } else { &SIZES[..1] };
        for &size in sizes {
            let (bytes, _) = thumb(&sandbox, &item, size).await.expect(name);
            let image = decode(&bytes);
            let expected_size = shrunk_to(width, height, size.max_edge());
            assert_eq!(
                (image.width(), image.height()),
                expected_size,
                "{name} {size:?}"
            );
            let expected = [background, right, background, right];
            assert_colors(corners(&image), expected, 24, &format!("{name} {size:?}"));
        }
    }
}

#[tokio::test]
async fn content_decides_the_format_not_the_extension() {
    let sandbox = Sandbox::new();
    let picture = quarters(600, 400);
    sandbox.write(
        "photo.jpg",
        encode(&picture.clone().into(), ImageFormat::Png),
    );
    sandbox.write("photo.png", encode(&picture.into(), ImageFormat::Jpeg));

    for name in ["photo.jpg", "photo.png"] {
        let item = photo_item(name);
        let (sm, mime) = thumb(&sandbox, &item, ThumbSize::Sm).await.expect(name);
        assert_eq!(mime, "image/jpeg", "{name}");
        let image = decode(&sm);
        assert_eq!((image.width(), image.height()), (480, 320), "{name}");
        assert_colors(corners(&image), CORNERS, 24, name);

        let (lg, mime) = thumb(&sandbox, &item, ThumbSize::Lg).await.expect(name);
        assert_eq!(mime, "image/jpeg", "{name}");
        let image = decode(&lg);
        assert_eq!((image.width(), image.height()), (600, 400), "{name}");
    }
}

#[tokio::test]
async fn damaged_photos_fail_cleanly_or_show_what_is_left() {
    let sandbox = Sandbox::new();
    let baseline = include_bytes!("library_support/fixtures/baseline.jpg");
    let random: Vec<u8> = (0..10u8)
        .map(|i| i.wrapping_mul(37).wrapping_add(11))
        .collect();
    let damaged = [
        ("empty.jpg", Vec::new()),
        ("random.jpg", random),
        ("text.jpg", b"this is not a photo, only text".to_vec()),
        ("cut.jpg", baseline[..30].to_vec()),
    ];

    for (name, bytes) in damaged {
        sandbox.write(name, bytes);
        let item = photo_item(name);
        for size in SIZES {
            let outcome = thumb(&sandbox, &item, size).await;
            assert!(outcome.is_err(), "{name} {size:?} gave {outcome:?}");
        }
    }
    assert!(
        cache_files(&sandbox).is_empty(),
        "{:?}",
        cache_files(&sandbox)
    );

    let whole: [(&str, &[u8]); 3] = [
        ("baseline.jpg", baseline),
        (
            "progressive.jpg",
            include_bytes!("library_support/fixtures/progressive.jpg"),
        ),
        (
            "restart.jpg",
            include_bytes!("library_support/fixtures/restart.jpg"),
        ),
    ];
    for (name, bytes) in whole {
        let rel = format!("cut_{name}");
        sandbox.write(&rel, &bytes[..bytes.len() * 2 / 3]);
        let item = photo_item(&rel);
        for size in SIZES {
            let (thumbnail, _) = thumb(&sandbox, &item, size)
                .await
                .unwrap_or_else(|err| panic!("{rel} {size:?}: {err}"));
            let image = decode(&thumbnail);
            assert_color(
                corners(&image)[0],
                CORNERS[0],
                60,
                &format!("{rel} {size:?}"),
            );
        }
    }

    let missing = photo_item("missing.png");
    for size in SIZES {
        let outcome = thumb(&sandbox, &missing, size).await;
        assert!(outcome.is_err(), "missing {size:?} gave {outcome:?}");
    }
    std::fs::write(sandbox.outside("secret.png"), png(1)).expect("write secret");
    let escape = photo_item("../secret.png");
    for size in SIZES {
        let outcome = thumb(&sandbox, &escape, size).await;
        assert!(outcome.is_err(), "escape {size:?} gave {outcome:?}");
    }
}

#[tokio::test]
async fn absurd_dimensions_are_refused() {
    let sandbox = Sandbox::new();

    let mut huge_png = png(1);
    huge_png[16..20].copy_from_slice(&100_000u32.to_be_bytes());
    huge_png[20..24].copy_from_slice(&100_000u32.to_be_bytes());
    let crc = crc32(&huge_png[12..29]);
    huge_png[29..33].copy_from_slice(&crc.to_be_bytes());
    sandbox.write("huge.png", &huge_png);

    let mut huge_baseline = include_bytes!("library_support/fixtures/baseline.jpg").to_vec();
    set_jpeg_size(&mut huge_baseline, &[0xFF, 0xC0]);
    sandbox.write("huge_baseline.jpg", &huge_baseline);

    let mut huge_progressive = include_bytes!("library_support/fixtures/progressive.jpg").to_vec();
    set_jpeg_size(&mut huge_progressive, &[0xFF, 0xC2]);
    sandbox.write("huge_progressive.jpg", &huge_progressive);

    for name in ["huge.png", "huge_baseline.jpg", "huge_progressive.jpg"] {
        let item = photo_item(name);
        for size in SIZES {
            let outcome = thumb(&sandbox, &item, size).await;
            assert!(outcome.is_err(), "{name} {size:?} gave {outcome:?}");
        }
    }
}

#[tokio::test]
async fn originals_are_upright_and_fit_the_limit() {
    let sandbox = Sandbox::new();
    let cache = ThumbCache::new(&sandbox.cache);
    let original = async |item: &MediaItem| cache.original(&sandbox.root, item, u32::MAX).await;

    let picture = quarters(2000, 1200);
    sandbox.write(
        "photo.jpg",
        encode(&picture.clone().into(), ImageFormat::Jpeg),
    );
    sandbox.write("photo.png", encode(&picture.into(), ImageFormat::Png));
    for name in ["photo.jpg", "photo.png"] {
        for orientation in 1..=8u16 {
            let mut item = photo_item(name);
            item.orientation = orientation;
            let what = format!("{name} o{orientation}");
            let image = original(&item).await.expect(&what);
            assert_eq!(
                image.dimensions(),
                turned(2000, 1200, orientation),
                "{what}"
            );
            let expected = TURNED[usize::from(orientation - 1)].map(|at| CORNERS[at]);
            assert_colors(corners(&image), expected, 24, &what);
            let smaller = cache.original(&sandbox.root, &item, 1000).await;
            let image = smaller.expect(&what);
            assert_eq!(image.dimensions(), turned(1000, 600, orientation), "{what}");
            assert_colors(corners(&image), expected, 24, &what);
        }
    }

    let wide = quarters(9000, 30);
    sandbox.write("wide.jpg", encode(&wide.clone().into(), ImageFormat::Jpeg));
    sandbox.write("wide.png", encode(&wide.into(), ImageFormat::Png));
    for name in ["wide.jpg", "wide.png"] {
        let image = original(&photo_item(name)).await.expect(name);
        assert_eq!(image.dimensions(), shrunk_to(9000, 30, 8192), "{name}");
    }

    let baseline = include_bytes!("library_support/fixtures/baseline.jpg");
    sandbox.write("cut.jpg", &baseline[..baseline.len() * 2 / 3]);
    let image = original(&photo_item("cut.jpg")).await.expect("cut photo");
    assert_color(corners(&image)[0], CORNERS[0], 60, "cut photo");

    sandbox.write("text.jpg", b"this is not a photo, only text");
    for name in ["text.jpg", "missing.jpg", "../cache"] {
        assert!(original(&photo_item(name)).await.is_err(), "{name}");
    }
    assert!(cache_files(&sandbox).is_empty(), "nothing is saved");
}

#[tokio::test]
async fn photos_of_an_iphone_are_whole_and_upright() {
    let sandbox = Sandbox::new();
    sandbox.write("tiled.heic", include_bytes!("photos/tiled.heic"));
    sandbox.write("tiled.avif", include_bytes!("photos/tiled.avif"));
    let scanner = sandbox.scanner();
    scanner.scan_once().await.expect("scan");
    let items = query_all(scanner.db(), &MediaQuery::default());
    assert_eq!(items.len(), 2);
    let has_libheif = ["heif-dec", "heif-convert"]
        .iter()
        .any(|program| Command::new(program).arg("--version").output().is_ok());
    for item in &items {
        assert_eq!((item.width, item.height), (192, 256), "{}", item.rel_path);
        let jpeg = match thumb(&sandbox, item, ThumbSize::Lg).await {
            Ok((jpeg, _)) => jpeg,
            Err(err) if !has_libheif => {
                eprintln!("skipped: {err}");
                continue;
            }
            Err(err) => panic!("{err}"),
        };
        let picture = decode(&jpeg);
        assert_eq!(picture.dimensions(), (192, 256), "{}", item.rel_path);
        let expected = [[200, 30, 30], [30, 160, 30], [30, 30, 200], [220, 200, 30]];
        assert_colors(corners(&picture), expected, 24, &item.rel_path);
    }
}
