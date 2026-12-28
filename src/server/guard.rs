use std::net::IpAddr;
use std::sync::Arc;

use axum::extract::{ConnectInfo, Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{Html, IntoResponse, Response};

use super::error::ApiError;
use super::listener::IsEncrypted;

/// Name of the cookie that carries the Share session key.
const SESSION_COOKIE: &str = "diascope_share";
/// Browsers send their cookies to `http` and `https` alike. This one never
/// leaves the encrypted connection.
const ENCRYPTED_COOKIE: &str = "__Host-diascope_share";
/// Header a Diascope client (the phone app) sends the session key in.
const SESSION_HEADER: &str = "x-diascope-token";
/// Marks requests that came through the share.
#[derive(Clone)]
pub(super) struct Shared;

const NO_REFERRER: HeaderValue = HeaderValue::from_static("no-referrer");
const NO_STORE: HeaderValue = HeaderValue::from_static("no-store");
/// Says what is missing, or offers how to open the library when the link has
/// its key after the `#`.
const OPEN_PAGE: &str = include_str!("open.html");

const PRIVATE_SUFFIXES: &[&str] = &[
    ".ts.net",
    ".local",
    ".lan",
    ".home",
    ".internal",
    ".localdomain",
    ".home.arpa",
];

/// Where a request found its session key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeySource {
    /// `X-Diascope-Token`.
    Header,
    /// The `diascope_share` cookie.
    Cookie,
    /// `?token=…`, which browsers would keep in the address bar and history.
    Query,
}

/// What to do with a request that carried the right key.
enum Admit {
    /// Hand the request to the next layer, maybe planting the cookie.
    Run { plant_cookie: bool },
    /// Swap the key for a cookie and send the browser to the clean URL.
    Adopt,
    /// Show the page that reads the key after the `#`.
    Open,
}

pub(super) async fn shared_requests(
    State(expected): State<Arc<String>>,
    request: Request,
    next: Next,
) -> Response {
    let is_encrypted = is_encrypted(&request);
    let is_home_page = is_page(&request, "/");
    let mut answer = match admit(&expected, &request) {
        Ok(Admit::Run { plant_cookie }) => {
            let mut answer = next.run(request).await;
            if plant_cookie {
                plant_session_cookie(answer.headers_mut(), &expected, is_encrypted);
            }
            answer
        }
        Ok(Admit::Adopt) => adopted_response(&expected, is_encrypted),
        Ok(Admit::Open) => open_page(StatusCode::OK),
        Err(refused) => {
            let refused = refused.into_response();
            if is_home_page && refused.status() == StatusCode::UNAUTHORIZED {
                open_page(StatusCode::UNAUTHORIZED)
            } else {
                refused
            }
        }
    };
    let headers = answer.headers_mut();
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers.insert(header::REFERRER_POLICY, NO_REFERRER);
    headers.insert(
        HeaderName::from_static("cross-origin-resource-policy"),
        HeaderValue::from_static("same-origin"),
    );
    answer
}

fn is_encrypted(request: &Request) -> bool {
    let connection = request.extensions().get::<ConnectInfo<IsEncrypted>>();
    connection.is_some_and(|ConnectInfo(connection)| connection.0)
}

fn open_page(status: StatusCode) -> Response {
    let headers = [(header::CACHE_CONTROL, NO_STORE)];
    (status, headers, Html(OPEN_PAGE)).into_response()
}

/// Keep out foreign host names, cross-site writes and requests without the
/// session key.
fn admit(expected: &str, request: &Request) -> Result<Admit, ApiError> {
    check(request.method(), request.headers())?;
    if is_page(request, "/open") {
        return Ok(Admit::Open);
    }

    let source = key_source(request, expected).ok_or_else(|| {
        ApiError::unauthorized("access token required: scan the Share QR code in Diascope")
    })?;

    let is_in_query = source == KeySource::Query;
    if is_in_query && is_page(request, "/") {
        return Ok(Admit::Adopt);
    }
    Ok(Admit::Run {
        plant_cookie: is_in_query,
    })
}

fn is_page(request: &Request, path: &str) -> bool {
    request.method() == Method::GET && request.uri().path() == path
}

/// Which part of the request carried the right key, if any.
fn key_source(request: &Request, expected: &str) -> Option<KeySource> {
    let headers = request.headers();
    if text_of(headers, SESSION_HEADER).is_some_and(|key| same_key(&key, expected)) {
        return Some(KeySource::Header);
    }
    if query_token(request.uri().query()).is_some_and(|key| same_key(&key, expected)) {
        return Some(KeySource::Query);
    }
    if cookie_token(headers, cookie_name(is_encrypted(request)))
        .is_some_and(|key| same_key(&key, expected))
    {
        return Some(KeySource::Cookie);
    }
    None
}

/// The value of the cookie `wanted` out of a `Cookie` header.
fn cookie_token(headers: &HeaderMap, wanted: &str) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|pair| pair.split_once('='))
        .find(|(name, _)| name.trim() == wanted)
        .map(|(_, value)| value.trim().to_owned())
}

/// The `token` value out of a query string.
fn query_token(query: Option<&str>) -> Option<String> {
    query?
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .find(|(name, _)| *name == "token")
        .map(|(_, value)| value.to_owned())
}

fn text_of(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(|value| value.trim().to_owned())
}

/// Compare two session keys without leaking how much of a wrong key matched.
fn same_key(candidate: &str, expected: &str) -> bool {
    let (a, b) = (candidate.as_bytes(), expected.as_bytes());
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn cookie_name(is_encrypted: bool) -> &'static str {
    if is_encrypted {
        ENCRYPTED_COOKIE
    } else {
        SESSION_COOKIE
    }
}

fn plant_session_cookie(headers: &mut HeaderMap, token: &str, is_encrypted: bool) {
    let name = cookie_name(is_encrypted);
    let secure = if is_encrypted { "; Secure" } else { "" };
    let cookie =
        format!("{name}={token}; HttpOnly; SameSite=Lax; Path=/; Max-Age=31536000{secure}");
    if let Ok(cookie) = HeaderValue::from_str(&cookie) {
        headers.append(header::SET_COOKIE, cookie);
    }
}

/// Send the browser to `/` with the key in a cookie instead of the URL.
fn adopted_response(token: &str, is_encrypted: bool) -> Response {
    let mut answer = StatusCode::SEE_OTHER.into_response();
    let headers = answer.headers_mut();
    headers.insert(header::LOCATION, HeaderValue::from_static("/"));
    headers.insert(header::CACHE_CONTROL, NO_STORE);
    plant_session_cookie(headers, token, is_encrypted);
    answer
}

fn check(method: &Method, headers: &HeaderMap) -> Result<(), ApiError> {
    let host = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if !is_private_name(name_of(&host)) {
        return Err(ApiError::forbidden(
            "unknown host name: open Diascope by its IP address or Tailscale name",
        ));
    }
    if !matches!(*method, Method::GET | Method::HEAD) {
        return Err(ApiError::forbidden("shared library is read-only"));
    }

    let same_origin = headers.get(header::ORIGIN).is_none_or(|origin| {
        let origin_host = origin.to_str().ok().and_then(|text| text.split_once("://"));
        origin_host.is_some_and(|(_, origin_host)| origin_host.eq_ignore_ascii_case(&host))
    });
    if !method.is_safe() && !same_origin {
        return Err(ApiError::forbidden("request from another web site"));
    }
    Ok(())
}

fn name_of(host: &str) -> &str {
    if let Some((address, _)) = host.strip_prefix('[').and_then(|rest| rest.split_once(']')) {
        return address;
    }
    let name = host.split_once(':').map_or(host, |(name, _)| name);
    name.strip_suffix('.').unwrap_or(name)
}

fn is_private_name(name: &str) -> bool {
    !name.is_empty()
        && (!name.contains('.')
            || name.parse::<IpAddr>().is_ok()
            || PRIVATE_SUFFIXES.iter().any(|suffix| name.ends_with(suffix)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_and_private_names_reach_the_shared_listener() {
        for host in [
            "192.168.1.20:8420",
            "100.101.102.103:8420",
            "[fd7a:115c:a1e0::1]:8420",
            "photo-pc:8420",
            "photo-pc.tail1234.ts.net:8420",
            "photo-pc.tail1234.ts.net.",
            "photo-pc.local:8420",
        ] {
            assert!(is_private_name(name_of(host)), "{host}");
        }
        for host in [
            "",
            "evil.example:8420",
            "192.168.1.20.evil.example",
            "ts.net.evil.example",
            "evilts.net",
        ] {
            assert!(!is_private_name(name_of(host)), "{host}");
        }
    }

    const KEY: &str = "0123456789abcdef0123456789abcdef";

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for (name, value) in pairs {
            headers.append(
                HeaderName::from_bytes(name.as_bytes()).expect("header name"),
                HeaderValue::from_str(value).expect("header value"),
            );
        }
        headers
    }

    #[test]
    fn a_session_key_matches_only_when_every_byte_does() {
        assert!(same_key(KEY, KEY));
        assert!(!same_key("", KEY), "empty");
        assert!(!same_key(&KEY[..31], KEY), "too short");
        assert!(!same_key(&format!("{KEY}0"), KEY), "too long");
        let mut wrong = KEY.to_owned();
        wrong.replace_range(31..32, "0");
        assert!(!same_key(&wrong, KEY), "one byte off");
        assert!(!same_key("garbage", KEY));
    }

    #[test]
    fn a_session_key_can_come_from_the_header() {
        let source = |key| {
            let request = request_with(&[("X-Diascope-Token", key)], "/api/status");
            key_source(&request, KEY)
        };
        assert_eq!(source(KEY), Some(KeySource::Header));
        assert_eq!(source("nope"), None);
    }

    #[test]
    fn a_link_leaves_the_address_bar_also_when_the_cookie_is_there() {
        let cookie = format!("{SESSION_COOKIE}={KEY}");
        let request = request_with(&[("Cookie", &cookie)], &format!("/?token={KEY}"));
        assert_eq!(key_source(&request, KEY), Some(KeySource::Query));
        let request = request_with(&[("Cookie", &cookie)], "/?token=old");
        assert_eq!(key_source(&request, KEY), Some(KeySource::Cookie));
    }

    #[test]
    fn a_session_key_can_come_from_a_cookie_among_others() {
        assert_eq!(
            cookie_token(
                &headers(&[("Cookie", "theme=dark; diascope_share=abc; x=1")]),
                SESSION_COOKIE
            ),
            Some("abc".to_owned())
        );
        assert_eq!(
            cookie_token(&headers(&[("Cookie", "theme=dark")]), SESSION_COOKIE),
            None
        );
        assert_eq!(cookie_token(&headers(&[]), SESSION_COOKIE), None);
        assert_eq!(
            key_source(
                &request_with(
                    &[("Cookie", &format!("other=1; {SESSION_COOKIE}={KEY}"))],
                    "/"
                ),
                KEY
            ),
            Some(KeySource::Cookie)
        );
    }

    #[test]
    fn a_session_key_can_come_from_the_query_string() {
        assert_eq!(query_token(Some("token=abc")), Some("abc".to_owned()));
        assert_eq!(
            query_token(Some("a=1&token=abc&b=2")),
            Some("abc".to_owned())
        );
        assert_eq!(query_token(Some("a=1&other=abc")), None);
        assert_eq!(query_token(Some("")), None);
        assert_eq!(query_token(None), None);
        assert_eq!(
            key_source(&request_with(&[], &format!("/api/status?token={KEY}")), KEY),
            Some(KeySource::Query)
        );
    }

    const HOST: (&str, &str) = ("Host", "192.168.1.20:8420");

    #[test]
    fn the_query_key_is_swapped_for_a_cookie_on_the_home_page() {
        let page = request_with(&[HOST], &format!("/?token={KEY}"));
        assert!(matches!(admit(KEY, &page), Ok(Admit::Adopt)));
        let api = request_with(&[HOST], &format!("/api/status?token={KEY}"));
        let admitted = admit(KEY, &api);
        assert!(matches!(admitted, Ok(Admit::Run { plant_cookie: true })));
    }

    #[test]
    fn a_request_without_the_key_is_refused() {
        for path in ["/", "/api/media", "/open/x", "/openx"] {
            let refused = admit(KEY, &request_with(&[HOST], path)).err();
            let status = refused.expect(path).into_response().status();
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{path}");
        }
        let open = request_with(&[HOST], "/open");
        assert!(matches!(admit(KEY, &open), Ok(Admit::Open)));
    }

    #[test]
    fn a_cookie_counts_only_on_its_own_kind_of_connection() {
        for (name, is_encrypted) in [(SESSION_COOKIE, false), (ENCRYPTED_COOKIE, true)] {
            let mut headers = HeaderMap::new();
            plant_session_cookie(&mut headers, KEY, is_encrypted);
            let cookie = headers[header::SET_COOKIE].to_str().expect("cookie");
            assert!(cookie.starts_with(&format!("{name}={KEY};")), "{cookie}");
            assert_eq!(cookie.contains("; Secure"), is_encrypted);
            for used_on in [false, true] {
                let mut request = request_with(&[("Cookie", cookie)], "/");
                let connection = ConnectInfo(IsEncrypted(used_on));
                request.extensions_mut().insert(connection);
                let is_known = key_source(&request, KEY).is_some();
                assert_eq!(is_known, used_on == is_encrypted, "{name}");
            }
        }
    }

    fn request_with(headers: &[(&str, &str)], uri: &str) -> Request {
        let mut request = Request::builder()
            .method(Method::GET)
            .uri(uri)
            .body(axum::body::Body::empty())
            .expect("request");
        for (name, value) in headers {
            request.headers_mut().append(
                HeaderName::from_bytes(name.as_bytes()).expect("header name"),
                HeaderValue::from_str(value).expect("header value"),
            );
        }
        request
    }
}
