//! LAN / Tailscale sharing helpers.
//!
//! * [`detect_share_urls`] finds the addresses a phone on the same Wi-Fi (or on
//!   the user's tailnet) can reach, and [`qr_modules`] makes a QR code of one.
//! * [`ShareHandle`] owns the optional listener that serves the read-only
//!   gallery to other devices.

use std::net::Ipv4Addr;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use tokio::sync::Mutex;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::server::{bind_with_fallback, serve_until};

/// Interface name fragments that never carry a usable LAN address.
const VIRTUAL_IFACE_HINTS: &[&str] = &[
    "docker",
    "veth",
    "br-",
    "virbr",
    "vmnet",
    "vboxnet",
    "tun",
    "tap",
    "wg",
    "tailscale",
    "utun",
    "zt",
    "dummy",
    "virtual",
    "vethernet",
    "hyper-v",
    "podman",
    "cni",
    "flannel",
    "kube",
];

/// One way to reach the library from another device.
#[derive(Debug, Clone)]
pub struct ShareUrl {
    /// Human readable label for the UI.
    pub label: &'static str,
    /// Address to open on the other device.
    pub url: String,
}

/// Every address other devices can use to reach Diascope on `port`.
///
/// The best physical RFC1918 address (Wi-Fi first) comes first, then a
/// Tailscale address when the machine is on a tailnet.
/// Docker, VPN, `tun`, `wg` and other virtual interfaces are skipped.
pub fn detect_share_urls(port: u16) -> Vec<ShareUrl> {
    let mut best_lan: Option<(u8, Ipv4Addr)> = None;
    let mut tailscale: Option<Ipv4Addr> = None;

    if let Ok(interfaces) = if_addrs::get_if_addrs() {
        for interface in interfaces {
            let if_addrs::IfAddr::V4(v4) = interface.addr else {
                continue;
            };
            let ip = v4.ip;
            if ip.is_loopback()
                || ip.is_unspecified()
                || ip.is_link_local()
                || ip.is_multicast()
                || ip.is_broadcast()
            {
                continue;
            }

            if is_tailscale_ip(ip) {
                if tailscale.is_none() {
                    tailscale = Some(ip);
                }
                continue;
            }

            if !is_private_ipv4(ip) || is_virtual_interface(&interface.name) {
                continue;
            }

            let score = interface_score(&interface.name, ip);
            match best_lan {
                Some((best, _)) if best >= score => {}
                _ => best_lan = Some((score, ip)),
            }
        }
    }

    let mut urls = Vec::new();
    if let Some((_, ip)) = best_lan {
        urls.push(share_url("Local Wi-Fi / LAN", ip, port));
    }
    if let Some(ip) = tailscale {
        urls.push(share_url("Tailscale", ip, port));
    }
    urls
}

fn share_url(label: &'static str, ip: Ipv4Addr, port: u16) -> ShareUrl {
    ShareUrl {
        label,
        url: format!("http://{ip}:{port}"),
    }
}

/// The QR code of `text` as its width in modules and which of them are dark.
pub fn qr_modules(text: &str) -> Option<(usize, Vec<bool>)> {
    let code = qrcode::QrCode::new(text.as_bytes()).ok()?;
    let is_dark = |color| color == qrcode::Color::Dark;
    Some((
        code.width(),
        code.to_colors().into_iter().map(is_dark).collect(),
    ))
}

/// Whether `ip` is a Tailscale address (`100.64.0.0/10`).
fn is_tailscale_ip(ip: Ipv4Addr) -> bool {
    let octets = ip.octets();
    octets[0] == 100 && (64..=127).contains(&octets[1])
}

/// Whether `ip` is one of the RFC1918 private ranges.
fn is_private_ipv4(ip: Ipv4Addr) -> bool {
    let octets = ip.octets();
    octets[0] == 10
        || (octets[0] == 172 && (16..=31).contains(&octets[1]))
        || (octets[0] == 192 && octets[1] == 168)
}

/// Whether an interface name belongs to a container, VPN or other virtual NIC.
fn is_virtual_interface(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    VIRTUAL_IFACE_HINTS.iter().any(|hint| lower.contains(hint))
}

/// Rank interfaces so Wi-Fi wins over Ethernet and 192.168/16 over 10/8.
fn interface_score(name: &str, ip: Ipv4Addr) -> u8 {
    let lower = name.to_ascii_lowercase();
    let wifi = lower.starts_with("wl") || lower.contains("wifi") || lower.contains("wi-fi");
    let wired = lower.starts_with("en") || lower.contains("eth");

    let name_score: u8 = match (wifi, wired) {
        (true, _) => 2,
        (false, true) => 1,
        _ => 0,
    };

    let octets = ip.octets();
    let subnet_score: u8 = match (octets[0], octets[1]) {
        (192, 168) => 2,
        (10, _) => 1,
        _ => 0,
    };

    name_score * 4 + subnet_score
}

const STOP_LIMIT: Duration = Duration::from_secs(1);

struct RunningShare {
    port: u16,
    stop: CancellationToken,
    server: JoinHandle<std::io::Result<()>>,
}

/// Owner of the optional LAN / Tailscale listener. Cheap to clone.
#[derive(Clone, Default)]
pub struct ShareHandle {
    running: Arc<Mutex<Option<RunningShare>>>,
}

impl ShareHandle {
    /// Port the share listener is bound to, if it is running.
    pub async fn port(&self) -> Option<u16> {
        self.running.lock().await.as_ref().map(|share| share.port)
    }

    pub async fn start(&self, host: &str, app: Router, preferred: u16) -> Result<u16, String> {
        let mut running = self.running.lock().await;
        if let Some(share) = running.as_ref() {
            return Ok(share.port);
        }
        let (listener, port) = bind_with_fallback(host, preferred, true).await?;
        let stop = CancellationToken::new();
        let server = tokio::spawn(serve_until(listener, app, stop.clone()));
        *running = Some(RunningShare { port, stop, server });
        Ok(port)
    }

    pub async fn stop(&self) {
        let mut running = self.running.lock().await;
        if let Some(share) = running.take() {
            share.stop.cancel();
            let _ = tokio::time::timeout(STOP_LIMIT, share.server).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_tailscale_and_private_ranges() {
        assert!(is_tailscale_ip(Ipv4Addr::new(100, 64, 0, 1)));
        assert!(is_tailscale_ip(Ipv4Addr::new(100, 127, 255, 254)));
        assert!(!is_tailscale_ip(Ipv4Addr::new(100, 63, 0, 1)));
        assert!(!is_tailscale_ip(Ipv4Addr::new(100, 128, 0, 1)));

        assert!(is_private_ipv4(Ipv4Addr::new(192, 168, 1, 20)));
        assert!(is_private_ipv4(Ipv4Addr::new(10, 0, 0, 5)));
        assert!(is_private_ipv4(Ipv4Addr::new(172, 16, 4, 1)));
        assert!(!is_private_ipv4(Ipv4Addr::new(172, 32, 4, 1)));
        assert!(!is_private_ipv4(Ipv4Addr::new(8, 8, 8, 8)));
    }

    #[test]
    fn skips_virtual_interfaces() {
        for name in ["docker0", "veth1a2b", "wg0", "tailscale0", "tun0", "utun3"] {
            assert!(is_virtual_interface(name), "{name}");
        }
        for name in ["wlan0", "enp3s0", "eth0", "Wi-Fi"] {
            assert!(!is_virtual_interface(name), "{name}");
        }
    }

    #[test]
    fn prefers_wifi_over_ethernet() {
        let wifi = interface_score("wlan0", Ipv4Addr::new(192, 168, 1, 20));
        let ethernet = interface_score("eth0", Ipv4Addr::new(192, 168, 1, 20));
        assert!(wifi > ethernet);
    }

    #[test]
    fn a_qr_code_is_a_square_of_modules() {
        let (width, modules) = qr_modules("http://192.168.1.20:8420").expect("QR code");
        assert_eq!(modules.len(), width * width);
        let finder_row = [true, true, true, true, true, true, true, false];
        assert_eq!(modules[..8], finder_row);
        assert_eq!(qr_modules(&"x".repeat(5000)), None, "too long");
    }
}
