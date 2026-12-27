use std::net::IpAddr;

use axum::extract::Request;
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use super::error::ApiError;

const PRIVATE_SUFFIXES: &[&str] = &[
    ".ts.net",
    ".local",
    ".lan",
    ".home",
    ".internal",
    ".localdomain",
    ".home.arpa",
];

pub(super) async fn shared_requests(request: Request, next: Next) -> Response {
    let mut answer = match check(request.method(), request.headers()) {
        Ok(()) => next.run(request).await,
        Err(refused) => refused.into_response(),
    };
    let headers = answer.headers_mut();
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers.insert(
        HeaderName::from_static("cross-origin-resource-policy"),
        HeaderValue::from_static("same-origin"),
    );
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
}
