use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const PICKER_TITLE: &str = "Choose Photo Folder";
#[cfg(target_os = "windows")]
const CANNOT_OPEN: &str = "The system could not open this file.";

pub async fn pick_folder(initial: PathBuf) -> Option<PathBuf> {
    #[cfg(target_os = "linux")]
    if let Ok(answer) = ask_portal(&initial).await {
        return answer;
    }
    tokio::task::spawn_blocking(move || ask_program(&initial))
        .await
        .ok()?
}

#[cfg(target_os = "linux")]
async fn ask_portal(initial: &Path) -> ashpd::Result<Option<PathBuf>> {
    use ashpd::desktop::file_chooser::OpenFileRequest;
    let request = OpenFileRequest::default()
        .title(PICKER_TITLE)
        .directory(true)
        .current_folder::<&Path>(initial.is_dir().then_some(initial))?;
    match request.send().await.and_then(|request| request.response()) {
        Ok(picked) => Ok(picked.uris().first().and_then(|uri| path_of(uri.as_str()))),
        Err(ashpd::Error::Response(_)) => Ok(None),
        Err(err) => Err(err),
    }
}

#[cfg(target_os = "linux")]
fn path_of(uri: &str) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let path = uri.strip_prefix("file://")?;
    let path = path.strip_prefix("localhost").unwrap_or(path);
    let mut bytes = Vec::with_capacity(path.len());
    let mut rest = path.bytes();
    while let Some(byte) = rest.next() {
        if byte == b'%' {
            let mut digit = || char::from(rest.next()?).to_digit(16);
            bytes.push((digit()? * 16 + digit()?) as u8);
        } else {
            bytes.push(byte);
        }
    }
    bytes
        .starts_with(b"/")
        .then(|| std::ffi::OsString::from_vec(bytes).into())
}

#[cfg(target_os = "linux")]
fn uri_of(path: &Path) -> String {
    use std::fmt::Write;
    use std::os::unix::ffi::OsStrExt;
    let mut uri = "file://".to_owned();
    for byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~".contains(byte) {
            uri.push(char::from(*byte));
        } else {
            let _ = write!(uri, "%{byte:02X}");
        }
    }
    uri
}

#[cfg(target_os = "linux")]
fn ask_program(initial: &Path) -> Option<PathBuf> {
    let mut kdialog = Command::new("kdialog");
    kdialog.args(["--title", PICKER_TITLE, "--getexistingdirectory"]);
    let mut zenity = Command::new("zenity");
    zenity.args(["--file-selection", "--directory", "--title", PICKER_TITLE]);
    if initial.is_dir() {
        kdialog.arg(initial);
        let mut start = std::ffi::OsString::from("--filename=");
        start.push(initial.join(""));
        zenity.arg(start);
    }
    answer_of(kdialog).or_else(|_| answer_of(zenity)).ok()?
}

#[cfg(target_os = "linux")]
fn answer_of(mut picker: Command) -> std::io::Result<Option<PathBuf>> {
    use std::os::unix::ffi::OsStringExt;
    let mut output = picker.stdin(Stdio::null()).stderr(Stdio::null()).output()?;
    match output.status.code() {
        Some(0) => {
            output.stdout.pop_if(|byte| *byte == b'\n');
            let path = PathBuf::from(std::ffi::OsString::from_vec(output.stdout));
            Ok(path.is_absolute().then_some(path))
        }
        Some(1) => Ok(None),
        _ => Err(std::io::Error::other("the folder picker failed")),
    }
}

#[cfg(target_os = "windows")]
fn ask_program(initial: &Path) -> Option<PathBuf> {
    let script = "[Console]::OutputEncoding = New-Object System.Text.UTF8Encoding $false; \
         Add-Type -AssemblyName System.Windows.Forms; \
         $dialog = New-Object System.Windows.Forms.FolderBrowserDialog; \
         $dialog.Description = $env:DIASCOPE_TITLE; \
         $dialog.SelectedPath = $env:DIASCOPE_FOLDER; \
         if ($dialog.ShowDialog() -eq 'OK') { [Console]::Out.Write($dialog.SelectedPath) }";
    let output = windows_program(r"System32\WindowsPowerShell\v1.0\powershell.exe")?
        .args(["-NoProfile", "-STA", "-Command", script])
        .env("DIASCOPE_TITLE", PICKER_TITLE)
        .env("DIASCOPE_FOLDER", without_prefix(initial))
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let path = PathBuf::from(String::from_utf8(output.stdout).ok()?);
    path.is_absolute().then_some(path)
}

#[cfg(target_os = "windows")]
fn windows_program(path: &str) -> Option<Command> {
    use std::os::windows::process::CommandExt;
    let folder = PathBuf::from(std::env::var_os("SystemRoot")?);
    let mut command = Command::new(folder.is_absolute().then(|| folder.join(path))?);
    command.creation_flags(diascope::CREATE_NO_WINDOW);
    Some(command)
}

#[cfg(target_os = "windows")]
fn without_prefix(path: &Path) -> std::ffi::OsString {
    use std::path::{Component, Prefix};
    let mut parts = path.components();
    let prefix = match parts.next() {
        Some(Component::Prefix(prefix)) => prefix.kind(),
        _ => return path.into(),
    };
    let mut plain = std::ffi::OsString::new();
    match prefix {
        Prefix::VerbatimDisk(drive) => plain.push(format!("{}:", char::from(drive))),
        Prefix::VerbatimUNC(server, share) => {
            plain.push(r"\\");
            plain.push(server);
            plain.push(r"\");
            plain.push(share);
        }
        _ => return path.into(),
    }
    plain.push(parts.as_path());
    plain
}

#[cfg(target_os = "linux")]
pub fn open(path: PathBuf) -> Result<(), String> {
    let mut opener = Command::new("xdg-open");
    opener
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    match opener.spawn() {
        Ok(mut child) => {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            Ok(())
        }
        Err(_) => Err("xdg-open is not installed.".to_owned()),
    }
}

#[cfg(target_os = "windows")]
pub fn open(path: PathBuf) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "shell32")]
    unsafe extern "system" {
        fn ShellExecuteW(
            window: *mut std::ffi::c_void,
            operation: *const u16,
            file: *const u16,
            parameters: *const u16,
            folder: *const u16,
            show: i32,
        ) -> isize;
    }
    const SW_SHOWNORMAL: i32 = 1;
    const LAST_ERROR: isize = 32;
    let file: Vec<u16> = without_prefix(&path).encode_wide().chain([0]).collect();
    let none = std::ptr::null;
    let code = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            none(),
            file.as_ptr(),
            none(),
            none(),
            SW_SHOWNORMAL,
        )
    };
    if code > LAST_ERROR {
        Ok(())
    } else {
        Err(CANNOT_OPEN.to_owned())
    }
}

#[cfg(target_os = "linux")]
pub fn show_in_folder(path: PathBuf) -> Result<(), String> {
    let selected = tokio::runtime::Handle::current().block_on(select_in_file_manager(&path));
    if selected.is_ok() {
        return Ok(());
    }
    let folder = path.parent().unwrap_or(&path);
    open(folder.to_owned()).map_err(|_| "The system could not open the folder.".to_owned())
}

#[cfg(target_os = "linux")]
async fn select_in_file_manager(path: &Path) -> ashpd::zbus::Result<()> {
    let bus = ashpd::zbus::Connection::session().await?;
    let name = "org.freedesktop.FileManager1";
    let (files, startup_id) = ([uri_of(path)], "");
    let body = (&files[..], startup_id);
    bus.call_method(
        Some(name),
        "/org/freedesktop/FileManager1",
        Some(name),
        "ShowItems",
        &body,
    )
    .await?;
    Ok(())
}

#[cfg(target_os = "windows")]
pub fn show_in_folder(path: PathBuf) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    let mut selected = std::ffi::OsString::from("/select,\"");
    selected.push(without_prefix(&path));
    selected.push("\"");
    windows_program("explorer.exe")
        .and_then(|mut explorer| explorer.raw_arg(selected).spawn().ok())
        .map(drop)
        .ok_or_else(|| "The system could not open the folder.".to_owned())
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    use super::*;

    #[test]
    fn uris_become_paths() {
        let path = |path: &str| Some(PathBuf::from(path));
        assert_eq!(
            path_of("file:///home/me/My%20Photos"),
            path("/home/me/My Photos")
        );
        assert_eq!(path_of("file://localhost/tmp/a%23b"), path("/tmp/a#b"));
        for uri in [
            "https://example.com/a",
            "file://relative",
            "file:///a%2",
            "file:///a%zz",
        ] {
            assert_eq!(path_of(uri), None, "{uri}");
        }
    }

    #[test]
    fn any_file_name_survives_as_a_uri() {
        for name in [
            &b"/a b/100% #1?.jpg"[..],
            b"/-rf \"quoted\" 'name'.jpg",
            b"/line\nbreak.jpg",
            b"/not utf-8 \xff\xfe.jpg",
            "/ljeto ž 📷.jpg".as_bytes(),
        ] {
            let path = Path::new(OsStr::from_bytes(name));
            let uri = uri_of(path);
            assert!(uri.bytes().all(|byte| byte.is_ascii_graphic()), "{uri}");
            assert_eq!(path_of(&uri).as_deref(), Some(path));
        }
        assert_eq!(
            uri_of(Path::new("/a b/ž#1.jpg")),
            "file:///a%20b/%C5%BE%231.jpg"
        );
    }

    #[test]
    fn closing_a_picker_counts_as_an_answer() {
        let answer = |script: &str| {
            let mut shell = Command::new("sh");
            shell.args(["-c", script]);
            answer_of(shell).ok()
        };
        assert_eq!(answer("exit 1"), Some(None));
        assert_eq!(answer("exit 255"), None);
        assert_eq!(
            answer("printf '/a b \\n'"),
            Some(Some(PathBuf::from("/a b ")))
        );
        assert_eq!(answer("true"), Some(None));
        assert!(answer_of(Command::new("diascope-no-such-picker")).is_err());
    }
}
