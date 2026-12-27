//! LAN / Tailscale sharing helpers.
//!
//! * [`detect_share_urls`] finds the addresses a phone on the same Wi-Fi (or on
//!   the user's tailnet) can reach, and [`qr_modules`] makes a QR code of one.
//! * [`ShareHandle`] owns the optional listener that serves the read-only
//!   gallery to other devices.

use std::fmt::Display;
use std::net::Ipv4Addr;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;
use tokio::task::JoinHandle;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::crypto::ring;
use tokio_rustls::rustls::pki_types::pem::PemObject;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer};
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
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShareUrl {
    /// Human readable label for the UI.
    pub label: &'static str,
    /// Clean address to show the user: `http://192.168.1.20:8420`.
    pub display_url: String,
    /// Address to open or encode in the QR code, carrying the session key:
    /// `http://192.168.1.20:8420/open#token=…&cert=…`.
    pub url: String,
}

/// What another device needs to know about a running Share listener.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShareSession {
    pub port: u16,
    pub token: String,
    /// Hash of the certificate, so that the phone app knows this computer.
    pub cert: String,
}

impl ShareSession {
    /// Browsers never send what follows the `#`, so the key stays private when
    /// the link is opened without encryption.
    pub fn link(&self, address: impl Display) -> String {
        let Self { port, token, cert } = self;
        format!("http://{address}:{port}/open#token={token}&cert={cert}")
    }
}

/// The secrets of the share, kept until sharing is switched off.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShareKey {
    token: String,
    /// Self-signed certificate and its private key as PEM.
    certificate: String,
}

/// A [`ShareKey`] ready to be used by the listener.
pub struct ShareIdentity {
    pub token: String,
    pub cert: String,
    pub acceptor: TlsAcceptor,
}

impl ShareKey {
    pub fn new() -> Result<Self, String> {
        let created = rcgen::generate_simple_self_signed(vec!["diascope".to_owned()])
            .map_err(|err| format!("cannot create a certificate: {err}"))?;
        Ok(Self {
            token: generate_share_token()?,
            certificate: created.cert.pem() + &created.signing_key.serialize_pem(),
        })
    }

    pub fn open(&self) -> Result<ShareIdentity, String> {
        if !is_share_token(&self.token) {
            return Err("the saved share key is damaged".to_owned());
        }
        let damaged = |err: &dyn Display| format!("the saved certificate is damaged: {err}");
        let pem = self.certificate.as_bytes();
        let certificate = CertificateDer::from_pem_slice(pem).map_err(|err| damaged(&err))?;
        let private = PrivateKeyDer::from_pem_slice(pem).map_err(|err| damaged(&err))?;
        let cert = hex(&Sha256::digest(&certificate)[..16]);
        #[allow(
            deprecated,
            reason = "ring only lacks post-quantum algorithms, the others need cmake to build"
        )]
        let provider = ring::default_provider();
        let config = ServerConfig::builder_with_provider(Arc::new(provider))
            .with_safe_default_protocol_versions()
            .map_err(|err| damaged(&err))?
            .with_no_client_auth()
            .with_single_cert(vec![certificate], private)
            .map_err(|err| damaged(&err))?;
        Ok(ShareIdentity {
            token: self.token.clone(),
            cert,
            acceptor: TlsAcceptor::from(Arc::new(config)),
        })
    }
}

/// A fresh 32 character lowercase hex session key for the Share listener.
fn generate_share_token() -> Result<String, String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|err| format!("cannot read random bytes: {err}"))?;
    Ok(hex(&bytes))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn is_share_token(token: &str) -> bool {
    token.len() == 32 && token.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Every address other devices can use to reach Diascope on `port`, with the
/// session key that lets them in.
///
/// The best physical RFC1918 address (Wi-Fi first) comes first, then a
/// Tailscale address when the machine is on a tailnet.
/// Docker, VPN, `tun`, `wg` and other virtual interfaces are skipped.
pub fn detect_share_urls(session: &ShareSession) -> Vec<ShareUrl> {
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
        urls.push(share_url("Local Wi-Fi / LAN", ip, session));
    }
    if let Some(ip) = tailscale {
        urls.push(share_url("Tailscale", ip, session));
    }
    urls
}

fn share_url(label: &'static str, ip: Ipv4Addr, session: &ShareSession) -> ShareUrl {
    ShareUrl {
        label,
        display_url: format!("http://{ip}:{}", session.port),
        url: session.link(ip),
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
    session: ShareSession,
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
        let running = self.running.lock().await;
        running.as_ref().map(|share| share.session.port)
    }

    pub async fn start(
        &self,
        host: &str,
        app: Router,
        preferred: u16,
        identity: ShareIdentity,
    ) -> Result<ShareSession, String> {
        let mut running = self.running.lock().await;
        if let Some(share) = running.as_ref() {
            return Ok(share.session.clone());
        }
        let (listener, port) = bind_with_fallback(host, preferred, true).await?;
        let session = ShareSession {
            port,
            token: identity.token,
            cert: identity.cert,
        };
        let stop = CancellationToken::new();
        let server = tokio::spawn(serve_until(
            listener,
            app,
            Some(identity.acceptor),
            stop.clone(),
        ));
        *running = Some(RunningShare {
            session: session.clone(),
            stop,
            server,
        });
        Ok(session)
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

    #[test]
    fn a_session_token_is_thirty_two_hex_characters_and_never_the_same() {
        let first = generate_share_token().expect("token");
        let second = generate_share_token().expect("token");
        assert_eq!(first.len(), 32, "{first}");
        assert!(
            first
                .chars()
                .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)),
            "{first}"
        );
        assert_ne!(first, second);
    }

    #[test]
    fn the_link_carries_the_key_and_the_shown_address_does_not() {
        let session = ShareSession {
            port: 8420,
            token: "abc".to_owned(),
            cert: "def".to_owned(),
        };
        let shared = share_url("Tailscale", Ipv4Addr::new(100, 64, 0, 1), &session);
        assert_eq!(shared.display_url, "http://100.64.0.1:8420");
        assert_eq!(shared.url, "http://100.64.0.1:8420/open#token=abc&cert=def");
    }

    #[test]
    fn a_saved_key_gives_the_same_identity_and_a_damaged_one_none() {
        let key = ShareKey::new().expect("key");
        let saved = serde_json::to_string(&key).expect("save");
        let key: ShareKey = serde_json::from_str(&saved).expect("load");
        let (first, again) = (key.open().expect("open"), key.open().expect("again"));
        assert_eq!((&first.token, &first.cert), (&again.token, &again.cert));
        assert!(is_share_token(&first.cert));
        assert_ne!(ShareKey::new().unwrap().open().unwrap().cert, first.cert);

        let short = ShareKey {
            token: "short".to_owned(),
            ..key.clone()
        };
        let cut = ShareKey {
            certificate: key.certificate[..200].to_owned(),
            ..key
        };
        assert!(short.open().is_err() && cut.open().is_err());
    }
}
