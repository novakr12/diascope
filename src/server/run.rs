use std::process::{Command, Stdio};

use tokio_util::sync::CancellationToken;

use super::listener::serve_until;
use super::state::AppState;
use super::{bind_with_fallback, build_router};
use crate::config::{Config, update_settings};
use crate::share::detect_share_urls;

pub async fn serve(mut config: Config) -> Result<(), String> {
    let (listener, port) =
        bind_with_fallback(&config.host, config.port, !config.explicit_port).await?;
    let local = listener
        .local_addr()
        .map_err(|err| format!("cannot read local address: {err}"))?;
    let url = format!("http://{local}");

    // The share listener takes the whole machine, so it cannot sit on the port
    // the local one already holds. Move it one up instead of colliding.
    if config.share_lan && config.share_port != 0 && config.share_port == port {
        let next = if port == u16::MAX { 1 } else { port + 1 };
        println!("diascope: port {port} is the local one, sharing on {next} instead");
        config.share_port = next;
    }

    let state = AppState::open(&config)?;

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
        open_browser(&browser_url(local));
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

/// Turn a bound socket address into a URL a browser on any OS can connect to.
/// Windows refuses connections to wildcard addresses like `0.0.0.0` or `[::]`.
fn browser_url(local: std::net::SocketAddr) -> String {
    if local.ip().is_unspecified() {
        let host = if local.is_ipv6() {
            "[::1]"
        } else {
            "127.0.0.1"
        };
        return format!("http://{host}:{}", local.port());
    }
    format!("http://{local}")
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
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            // Without `SIGTERM` the process must keep running, not shut down.
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }
}

#[cfg(test)]
mod tests {
    use super::browser_url;

    #[test]
    fn browser_url_maps_wildcard_hosts_to_loopback() {
        assert_eq!(
            browser_url("0.0.0.0:8420".parse().unwrap()),
            "http://127.0.0.1:8420"
        );
        assert_eq!(
            browser_url("[::]:8420".parse().unwrap()),
            "http://[::1]:8420"
        );
        assert_eq!(
            browser_url("192.168.1.5:8420".parse().unwrap()),
            "http://192.168.1.5:8420"
        );
    }
}
