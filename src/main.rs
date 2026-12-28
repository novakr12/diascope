#![cfg_attr(all(windows, feature = "desktop"), windows_subsystem = "windows")]
//! Diascope binary: resolves the command line, then runs one of two modes.
//!
//! * **Desktop** (the default): the main thread owns the native window, the
//!   library is read on the Tokio workers.
//! * **Headless** (`--serve`, `DIASCOPE_SERVE=1`, or a build without the
//!   `desktop` feature): the server owns the process and its signals.

use std::time::Duration;

use diascope::config::{CliOutcome, Config};
use diascope::server;
use tokio::runtime::Runtime;

#[cfg(all(feature = "desktop", any(target_os = "linux", target_os = "windows")))]
mod app;

const SHUTDOWN_LIMIT: Duration = Duration::from_millis(500);

fn main() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    return_memory_after_bursts();
    #[cfg(all(windows, feature = "desktop"))]
    print_in_the_terminal();

    if let Err(err) = run() {
        eprintln!("diascope: {err}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let config = match diascope::config::parse_args(text_args()?)? {
        CliOutcome::Run(config) => config,
        CliOutcome::PrintHelp(text) | CliOutcome::PrintVersion(text) => {
            println!("{}", text.trim_end());
            return Ok(());
        }
    };

    let runtime = build_runtime()?;
    let outcome = if config.serve_only {
        runtime.block_on(server::serve(config))
    } else {
        run_desktop(&runtime, config)
    };
    runtime.shutdown_timeout(SHUTDOWN_LIMIT);
    outcome
}

fn text_args() -> Result<Vec<String>, String> {
    std::env::args_os()
        .map(|arg| {
            arg.into_string()
                .map_err(|arg| format!("{} is not valid text", arg.display()))
        })
        .collect()
}

fn build_runtime() -> Result<Runtime, String> {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .max_blocking_threads(32)
        .enable_all()
        .build()
        .map_err(|err| format!("cannot start the async runtime: {err}"))
}

#[cfg(all(feature = "desktop", any(target_os = "linux", target_os = "windows")))]
fn run_desktop(runtime: &Runtime, config: Config) -> Result<(), String> {
    app::run(runtime, &config)
}

#[cfg(not(all(feature = "desktop", any(target_os = "linux", target_os = "windows"))))]
fn run_desktop(_runtime: &Runtime, _config: Config) -> Result<(), String> {
    Err("this build has no window, start it with --serve".to_owned())
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn return_memory_after_bursts() {
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 2);
        libc::mallopt(libc::M_MMAP_THRESHOLD, 2 * 1024 * 1024);
    }
}

#[cfg(all(windows, feature = "desktop"))]
fn print_in_the_terminal() {
    use windows_sys::Win32::Storage::FileSystem::{FILE_TYPE_UNKNOWN, GetFileType};
    use windows_sys::Win32::System::Console::{
        ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE,
        SetStdHandle,
    };

    unsafe {
        let redirected: Vec<_> = [STD_OUTPUT_HANDLE, STD_ERROR_HANDLE]
            .map(|stream| (stream, GetStdHandle(stream)))
            .into_iter()
            .filter(|(_, handle)| GetFileType(*handle) != FILE_TYPE_UNKNOWN)
            .collect();
        AttachConsole(ATTACH_PARENT_PROCESS);
        for (stream, handle) in redirected {
            SetStdHandle(stream, handle);
        }
    }
}
