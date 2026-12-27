use std::process::{Command, Stdio};

use tokio_util::sync::CancellationToken;

use super::listener::serve_until;
use super::state::AppState;
use super::{bind_with_fallback, build_router};
use crate::config::{Config, update_settings};
use crate::share::detect_share_urls;

pub async fn serve(config: Config) -> Result<(), String> {
    let state = AppState::open(&config)?;
    let (listener, port) =
        bind_with_fallback(&config.host, config.port, !config.explicit_port).await?;
    let local = listener
        .local_addr()
        .map_err(|err| format!("cannot read local address: {err}"))?;
    let url = format!("http://{local}");

    println!("diascope: library {}", state.library().root_display());
    println!("diascope: cache {}", config.cache_dir.display());
    if port != config.port {
        println!("diascope: port {} is busy, serving on {port}", config.port);
    }
    println!("diascope: serving at {url}");
    if config.share_lan {
        announce_share(&state).await;
    }
    if config.open_browser {
        open_browser(&url);
    }

    tokio::select! {
        result = serve_until(listener, build_router(state), None, CancellationToken::new()) => {
            result.map_err(|err| format!("server error: {err}"))
        }
        () = shutdown_signal() => Ok(()),
    }
}

/// Start the LAN / Tailscale listener, reporting the tokenized URLs it is
/// reachable at.
async fn announce_share(state: &AppState) {
    match state.enable_share().await {
        Ok(session) => {
            let urls = detect_share_urls(&session);
            if urls.is_empty() {
                println!(
                    "diascope: no LAN or Tailscale address found, put this computer's address in {}",
                    session.link("ADDRESS")
                );
            }
            for share in urls {
                println!("diascope: sharing at {} ({})", share.url, share.label);
            }
            let key = state.share_key();
            update_settings(move |settings| settings.share_key = key).await;
        }
        Err(err) => eprintln!("diascope: cannot share on the local network: {err}"),
    }
}

/// Best-effort launch of the default browser (used by `--open`).
fn open_browser(url: &str) {
    #[cfg(target_os = "macos")]
    let program = "open";
    #[cfg(target_os = "windows")]
    let program = "cmd";
    #[cfg(all(unix, not(target_os = "macos")))]
    let program = "xdg-open";

    let mut command = Command::new(program);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        command
            .args(["/C", "start", "", url])
            .creation_flags(crate::CREATE_NO_WINDOW);
    }
    #[cfg(not(target_os = "windows"))]
    command.arg(url);
    let _ = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

/// Resolves when the process receives Ctrl+C or (on Unix) `SIGTERM`.
async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut signal) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            signal.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }
}
