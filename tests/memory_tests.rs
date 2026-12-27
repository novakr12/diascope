#![cfg(target_os = "linux")]

mod server_process;
#[path = "server_tests/temp_dir.rs"]
mod temp_dir;

use std::io::Read;
use std::path::Path;

use diascope::db::media_id;
use server_process::ServerProcess;
use temp_dir::TempDir;

const HUGE_PHOTOS: usize = 6;
const PEAK_LIMIT_MB: u64 = 300;

#[test]
fn huge_photos_requested_at_once_stay_within_memory() {
    let base = TempDir::new();
    let library = base.path().join("library");
    let names = write_photos(&library, HUGE_PHOTOS, 12_000, 8_400);
    let server = ServerProcess::start(&library, base.path());

    let server = &server;
    std::thread::scope(|scope| {
        for name in &names {
            scope.spawn(move || {
                let answer = server.get(&format!("/api/thumb/{}?size=sm", media_id(name)));
                assert!(answer.starts_with("HTTP/1.1 200"), "{name}");
                assert!(answer.contains("content-type: image/jpeg"), "{name}");
            });
        }
    });

    let peak = peak_memory_mb(server.child.id());
    assert!(peak < PEAK_LIMIT_MB, "peak memory was {peak} MB");
}

#[test]
fn abandoned_thumbnails_do_not_delay_the_visible_ones() {
    const ABANDONED: usize = 80;
    let base = TempDir::new();
    let library = base.path().join("library");
    let names = write_photos(&library, ABANDONED + 1, 4_000, 3_000);
    let (visible, scrolled_past) = names.split_last().expect("photos");
    let server = ServerProcess::start(&library, base.path());

    let thumbs = base.path().join("cache/thumbs");
    let made = || std::fs::read_dir(&thumbs).map_or(0, Iterator::count);

    let mut waiting: Vec<_> = scrolled_past
        .iter()
        .map(|name| server.open(&format!("/api/thumb/{}?size=sm", media_id(name))))
        .collect();
    let mut first = waiting.remove(0);
    first.read_exact(&mut [0; 1]).expect("first thumbnail");
    drop(waiting);
    let made_before = made();

    let answer = server.get(&format!("/api/thumb/{}?size=sm", media_id(visible)));
    assert!(answer.starts_with("HTTP/1.1 200"));
    let (left, late) = (ABANDONED - made_before, made() - made_before);
    assert!(
        late <= left / 2 + 8,
        "{late} of {left} thumbnails came first"
    );
}

fn peak_memory_mb(pid: u32) -> u64 {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).expect("process status");
    let line = status.lines().find(|line| line.starts_with("VmHWM:"));
    let kilobytes = line.and_then(|line| line.split_whitespace().nth(1));
    kilobytes
        .expect("peak memory")
        .parse::<u64>()
        .expect("number")
        / 1024
}

fn write_photos(library: &Path, count: usize, width: u16, height: u16) -> Vec<String> {
    std::fs::create_dir_all(library).expect("create library");
    let jpeg = plain_jpeg(width, height);
    let names: Vec<String> = (0..count).map(|n| format!("IMG_{n:04}.jpg")).collect();
    for name in &names {
        std::fs::write(library.join(name), &jpeg).expect("write photo");
    }
    names
}

fn plain_jpeg(width: u16, height: u16) -> Vec<u8> {
    let mut block = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_pixel(8, 8, image::Rgb([90, 120, 150]))
        .write_to(&mut block, image::ImageFormat::Jpeg)
        .expect("encode block");
    let block = block.into_inner();
    let find = |marker: u8| {
        block
            .windows(2)
            .position(|pair| pair == [0xFF, marker])
            .expect("JPEG marker")
    };
    let (frame, scan, end) = (find(0xC0), find(0xDA), find(0xD9));
    let scan_length = usize::from(u16::from_be_bytes([block[scan + 2], block[scan + 3]]));
    let pixels = scan + 2 + scan_length;

    let mut jpeg = block[..scan].to_vec();
    jpeg[frame + 5..frame + 7].copy_from_slice(&height.to_be_bytes());
    jpeg[frame + 7..frame + 9].copy_from_slice(&width.to_be_bytes());
    jpeg.extend([0xFF, 0xDD, 0, 4, 0, 1]);
    jpeg.extend(&block[scan..pixels]);
    let blocks = usize::from(width).div_ceil(8) * usize::from(height).div_ceil(8);
    for n in 0..blocks {
        if n > 0 {
            jpeg.extend([0xFF, 0xD0 + ((n - 1) % 8) as u8]);
        }
        jpeg.extend(&block[pixels..end]);
    }
    jpeg.extend([0xFF, 0xD9]);
    jpeg
}
