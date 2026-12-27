use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};

pub(super) const IMMUTABLE: &str = "private, max-age=31536000, immutable";
pub(super) const REVALIDATE: &str = "no-cache";

pub(super) fn is_current(headers: &HeaderMap, etag: &str) -> bool {
    headers
        .get(header::IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|candidates| etag_matches(candidates, etag))
}

pub(super) fn not_modified(etag: String, cache_control: &'static str) -> Response {
    (
        StatusCode::NOT_MODIFIED,
        [
            (header::ETAG, etag),
            (header::CACHE_CONTROL, cache_control.to_owned()),
        ],
    )
        .into_response()
}

/// Whether an `If-None-Match` header selects `etag` (strong or weak form).
fn etag_matches(header_value: &str, etag: &str) -> bool {
    header_value.split(',').map(str::trim).any(|candidate| {
        candidate == "*" || candidate.strip_prefix("W/").unwrap_or(candidate) == etag
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_weak_and_listed_etags() {
        assert!(etag_matches("\"abc-def-sm\"", "\"abc-def-sm\""));
        assert!(etag_matches("W/\"abc-def-sm\"", "\"abc-def-sm\""));
        assert!(etag_matches("\"x\", \"abc-def-sm\"", "\"abc-def-sm\""));
        assert!(etag_matches("*", "\"abc-def-sm\""));
        assert!(!etag_matches("\"other\"", "\"abc-def-sm\""));
    }
}
