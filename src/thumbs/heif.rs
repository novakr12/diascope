use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use image::DynamicImage;

use crate::scanner::run_command_with_timeout;

const PHOTO: &str = "photo.jpg";
const FIRST_PHOTO: &str = "photo-1.jpg";

struct Folder(PathBuf);

impl Folder {
    fn new() -> std::io::Result<Self> {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        loop {
            let ticket = COUNTER.fetch_add(1, Ordering::Relaxed);
            let name = format!("diascope-heif-{}-{ticket}", std::process::id());
            let path = std::env::temp_dir().join(name);
            match create_private(&path) {
                Err(err) if err.kind() == ErrorKind::AlreadyExists => {}
                created => return created.map(|()| Self(path)),
            }
        }
    }
}

#[cfg(unix)]
fn create_private(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().mode(0o700).create(path)
}

#[cfg(not(unix))]
fn create_private(path: &Path) -> std::io::Result<()> {
    std::fs::create_dir(path)
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
pub(super) fn decode(path: &Path, timeout: Duration) -> Result<DynamicImage, String> {
    let cannot = |reason: &str| format!("cannot decode {}: {reason}", path.display());
    let size = imagesize::size(path).map_err(|err| cannot(&err.to_string()))?;
    let mut is_installed = false;
    for program in ["heif-dec", "heif-convert", "ffmpeg"] {
        let folder = Folder::new().map_err(|err| cannot(&err.to_string()))?;
        let mut command = Command::new(program);
        if program == "ffmpeg" {
            command
                .args(["-loglevel", "error", "-threads", "2", "-i"])
                .arg(path)
                .args(["-frames:v", "1", "-q:v", "2"]);
        } else {
            command.args(["-q", "95"]).arg(path);
        }
        command.arg(folder.0.join(PHOTO));
        match run_command_with_timeout(command, timeout) {
            Err(err) if err.kind() == ErrorKind::NotFound => continue,
            _ => is_installed = true,
        }
        let photo = [PHOTO, FIRST_PHOTO]
            .iter()
            .find_map(|name| image::open(folder.0.join(name)).ok())
            .filter(|photo| {
                (photo.width() as usize, photo.height() as usize) == (size.width, size.height)
            });
        if let Some(photo) = photo {
            return Ok(photo);
        }
    }
    Err(cannot(if is_installed {
        "the installed heif-dec or ffmpeg cannot read this photo"
    } else {
        "install heif-dec (libheif) or ffmpeg 8.1 or newer for HEIC and AVIF photos"
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_or_broken_photo_is_an_error() {
        let folder = Folder::new().unwrap();
        let path = folder.0.join("broken.heic");
        assert!(decode(&path, Duration::from_secs(20)).is_err());
        std::fs::write(&path, b"no photo").unwrap();
        assert!(decode(&path, Duration::from_secs(20)).is_err());
    }
}
