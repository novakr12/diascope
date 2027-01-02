use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use diascope::db::Db;
use diascope::scanner::Scanner;
use diascope::server::{AppState, build_router};
use diascope::thumbs::ThumbCache;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;
use tokio_rustls::rustls::client::danger::{
    HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier,
};
use tokio_rustls::rustls::crypto::{
    CryptoProvider, verify_tls12_signature, verify_tls13_signature,
};
use tokio_rustls::rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use tokio_rustls::rustls::{
    self, CertificateError, ClientConfig, DigitallySignedStruct, SignatureScheme,
    SupportedProtocolVersion,
};

pub use crate::temp_dir::TempDir;

/// Relative path of the PNG fixture inside the library.
pub const PHOTO_REL: &str = "IMG_0001.png";
/// Relative path of the fake clip inside the nested `Trips/2026-12` folder.
pub const VIDEO_REL: &str = "Trips/2026-12/clip.mp4";
pub const DEADLINE: Duration = Duration::from_secs(30);

pub struct Fixture {
    pub base: TempDir,
    pub root: PathBuf,
    pub state: AppState,
    pub scanner: Scanner,
    addr: SocketAddr,
    server: JoinHandle<()>,
}

impl Fixture {
    pub async fn start() -> Self {
        Self::start_with(build_router).await
    }

    pub async fn start_with(build: fn(AppState) -> Router) -> Self {
        let base = TempDir::new();
        let root = base.path().join("library");
        std::fs::create_dir_all(root.join("Trips/2026-12")).expect("create library");
        write_png(&root.join(PHOTO_REL), 0);
        std::fs::write(root.join(VIDEO_REL), video_payload()).expect("write clip");

        let cache = base.path().join("cache");
        std::fs::create_dir_all(&cache).expect("create cache");
        let db = Db::open(&cache.join("library.sqlite")).expect("open index");
        let scanner = Scanner::new(db, root.clone());
        scanner.scan_once().await.expect("scan library");
        let thumbs = Arc::new(ThumbCache::new(cache.join("thumbs")));
        let state = AppState::new(root.clone(), scanner.clone(), thumbs);

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("local address");
        let app = build(state.clone());
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Self {
            base,
            root,
            state,
            scanner,
            addr,
            server,
        }
    }

    pub async fn get(&self, path: &str) -> RawResponse {
        self.get_with(path, &[]).await
    }

    pub async fn get_with(&self, path: &str, headers: &[(&str, &str)]) -> RawResponse {
        self.send("GET", path, headers).await
    }

    pub async fn send(&self, method: &str, path: &str, headers: &[(&str, &str)]) -> RawResponse {
        send_request(self.addr, method, path, headers).await
    }

    pub async fn open_events(&self) -> EventReader {
        EventReader::open(self.addr).await
    }

    pub fn cached_thumbs(&self) -> Vec<String> {
        ThumbCache::new(self.base.path().join("cache/thumbs")).cached_ids()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
    }
}

#[cfg(target_os = "linux")]
pub fn use_private_settings() {
    static PRIVATE: std::sync::Once = std::sync::Once::new();
    PRIVATE.call_once(|| {
        let home = Path::new(env!("CARGO_TARGET_TMPDIR"));
        for name in ["XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_DATA_HOME"] {
            let _ = std::fs::remove_dir_all(home.join(name));
            unsafe { std::env::set_var(name, home.join(name)) };
        }
    });
}

pub fn write_png(path: &Path, shade: u8) {
    let image = image::RgbImage::from_fn(64, 48, |x, y| {
        image::Rgb([(x * 4) as u8, (y * 5) as u8, shade])
    });
    image
        .save_with_format(path, image::ImageFormat::Png)
        .expect("write png");
}

/// Deterministic 64 byte payload standing in for a real video file.
pub fn video_payload() -> Vec<u8> {
    (0..64u8)
        .map(|value| value.wrapping_mul(7) ^ 0x5a)
        .collect()
}

pub async fn wait_until(what: &str, mut ready: impl FnMut() -> bool) {
    let limit = tokio::time::Instant::now() + DEADLINE;
    while !ready() {
        assert!(tokio::time::Instant::now() < limit, "timed out: {what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// A parsed HTTP/1.1 response.
pub struct RawResponse {
    pub status: u16,
    pub body: Vec<u8>,
    headers: HashMap<String, String>,
}

impl RawResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).map(String::as_str)
    }

    pub fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).expect("JSON body")
    }
}

pub async fn send_request(
    addr: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
) -> RawResponse {
    let exchange = async {
        let mut stream = open_request(addr, method, path, headers).await;
        let mut raw = Vec::new();
        stream.read_to_end(&mut raw).await.expect("read response");
        raw
    };
    let raw = tokio::time::timeout(DEADLINE, exchange).await;
    parse_response(&raw.expect("request timed out"))
}

/// Accepts only the certificate the share link names, like the phone app.
#[derive(Debug)]
struct Pinned(String, Arc<CryptoProvider>);

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        certificate: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let hash = Sha256::digest(certificate);
        let hash: String = hash[..16]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        if hash == self.0 {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(CertificateError::ApplicationVerificationFailure.into())
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let algorithms = &self.1.signature_verification_algorithms;
        verify_tls12_signature(message, certificate, signature, algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let algorithms = &self.1.signature_verification_algorithms;
        verify_tls13_signature(message, certificate, signature, algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.1.signature_verification_algorithms.supported_schemes()
    }
}

pub async fn encrypt(
    stream: TcpStream,
    cert: &str,
    version: &'static SupportedProtocolVersion,
) -> std::io::Result<TlsStream<TcpStream>> {
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ClientConfig::builder_with_provider(provider.clone())
        .with_protocol_versions(&[version])
        .expect("TLS version")
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Pinned(cert.to_owned(), provider)))
        .with_no_client_auth();
    let name = ServerName::try_from("diascope").expect("name");
    TlsConnector::from(Arc::new(config))
        .connect(name, stream)
        .await
}

pub async fn read_response(stream: &mut (impl AsyncRead + Unpin)) -> RawResponse {
    let mut raw = Vec::new();
    let _ = stream.read_to_end(&mut raw).await;
    parse_response(&raw)
}

pub async fn open_request(
    addr: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
) -> TcpStream {
    let mut request = format!("{method} {path} HTTP/1.1\r\nConnection: close\r\n");
    if !headers.iter().any(|(name, _)| *name == "Host") {
        request.push_str(&format!("Host: {addr}\r\n"));
    }
    for (name, value) in headers {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    request.push_str("\r\n");

    let mut stream = TcpStream::connect(addr).await.expect("connect");
    stream
        .write_all(request.as_bytes())
        .await
        .expect("send request");
    stream
}

fn parse_response(raw: &[u8]) -> RawResponse {
    let split = raw
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .expect("header terminator");
    let head = String::from_utf8_lossy(&raw[..split]).into_owned();
    let mut lines = head.split("\r\n");
    let status = lines
        .next()
        .and_then(|line| line.split(' ').nth(1))
        .and_then(|code| code.parse().ok())
        .expect("status code");
    let headers = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_owned()))
        .collect();
    RawResponse {
        status,
        headers,
        body: raw[split + 4..].to_vec(),
    }
}

pub struct EventReader(BufReader<TcpStream>);

impl EventReader {
    pub async fn open(addr: SocketAddr) -> Self {
        Self::open_with(addr, &[]).await
    }

    pub async fn open_with(addr: SocketAddr, headers: &[(&str, &str)]) -> Self {
        Self(BufReader::new(
            open_request(addr, "GET", "/api/events", headers).await,
        ))
    }

    pub async fn next(&mut self) -> Option<(String, serde_json::Value)> {
        tokio::time::timeout(DEADLINE, self.read_message())
            .await
            .expect("no message in time")
    }

    async fn read_message(&mut self) -> Option<(String, serde_json::Value)> {
        let mut name = String::new();
        loop {
            let mut line = String::new();
            if self.0.read_line(&mut line).await.unwrap_or(0) == 0 {
                return None;
            }
            if let Some(value) = line.strip_prefix("event: ") {
                name = value.trim().to_owned();
            }
            if let Some(value) = line.strip_prefix("data: ") {
                return Some((name, serde_json::from_str(value).expect("JSON data")));
            }
        }
    }

    #[cfg(target_os = "linux")]
    pub async fn next_named(&mut self, name: &str) -> serde_json::Value {
        loop {
            let (found, data) = self.next().await.expect("the stream ended");
            if found == name {
                return data;
            }
        }
    }
}
