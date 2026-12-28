use std::collections::HashMap;
use std::io::SeekFrom;
use std::path::Path;
use std::time::UNIX_EPOCH;

use axum::body::Body;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::response::Response;
use tokio::fs::File;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::io::ReaderStream;

use super::error::{ApiError, run_blocking};
use super::http_cache::{is_current, not_modified};
use super::state::AppState;
use crate::thumbs::safe_resolve_from_canonical;

/// Chunk size used when streaming original files.
const STREAM_CHUNK: usize = 256 * 1024;
const PRIVATE_CACHE: &str = "private, no-cache";

pub(super) async fn original(
    State(state): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Query(params): Query<HashMap<String, String>>,
    method: Method,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let library = state.library();
    let item = library.item(id).await?;
    let path =
        run_blocking(move || safe_resolve_from_canonical(&library.canonical_root, &item.rel_path))
            .await?;

    let mut file = File::open(&path)
        .await
        .map_err(|err| ApiError::not_found(format!("cannot open {}: {err}", path.display())))?;
    let metadata = file
        .metadata()
        .await
        .map_err(|err| ApiError::internal(format!("cannot read {}: {err}", path.display())))?;
    if !metadata.is_file() {
        return Err(ApiError::not_found("media path is not a regular file"));
    }
    let total = metadata.len();
    let etag = file_etag(&metadata);
    if is_current(&headers, &etag) {
        return Ok(not_modified(etag, PRIVATE_CACHE));
    }

    let mut response = Response::builder()
        .header(header::CONTENT_TYPE, mime_for_path(&path))
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CACHE_CONTROL, PRIVATE_CACHE)
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    if params.get("download").is_some_and(|value| is_on(value)) {
        response = response.header(
            header::CONTENT_DISPOSITION,
            attachment_header(&item.filename),
        );
    }

    let range = if method == Method::GET {
        requested_range(&headers, &etag, total)
    } else {
        RangeOutcome::Ignore
    };
    response = response.header(header::ETAG, etag);

    let (start, length) = match range {
        RangeOutcome::Satisfiable { start, end } => {
            response = response.status(StatusCode::PARTIAL_CONTENT).header(
                header::CONTENT_RANGE,
                format!("bytes {start}-{end}/{total}"),
            );
            (start, end - start + 1)
        }
        RangeOutcome::NotSatisfiable => {
            return response
                .status(StatusCode::RANGE_NOT_SATISFIABLE)
                .header(header::CONTENT_RANGE, format!("bytes */{total}"))
                .body(Body::empty())
                .map_err(response_error);
        }
        RangeOutcome::Ignore => (0, total),
    };

    if start > 0 {
        file.seek(SeekFrom::Start(start))
            .await
            .map_err(|err| ApiError::internal(format!("cannot seek {}: {err}", path.display())))?;
    }
    let stream = ReaderStream::with_capacity(file.take(length), STREAM_CHUNK);
    response
        .header(header::CONTENT_LENGTH, length)
        .body(Body::from_stream(stream))
        .map_err(response_error)
}

fn response_error(err: axum::http::Error) -> ApiError {
    ApiError::internal(format!("cannot build response: {err}"))
}

fn is_on(value: &str) -> bool {
    let value = value.trim();
    value == "1" || value.eq_ignore_ascii_case("true")
}

fn file_etag(metadata: &std::fs::Metadata) -> String {
    let modified = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |since| since.as_nanos());
    format!("\"{modified:x}-{:x}\"", metadata.len())
}

/// What a `Range` header asks for, relative to the file size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RangeOutcome {
    /// Serve exactly `start..=end` (inclusive, both in range).
    Satisfiable { start: u64, end: u64 },
    /// The header was well formed but cannot be satisfied (`416`).
    NotSatisfiable,
    /// The header must be ignored and the whole file served.
    Ignore,
}

fn requested_range(headers: &HeaderMap, etag: &str, total: u64) -> RangeOutcome {
    let Some(range) = headers.get(header::RANGE).and_then(|v| v.to_str().ok()) else {
        return RangeOutcome::Ignore;
    };
    if headers.get(header::IF_RANGE).is_some_and(|v| v != etag) {
        return RangeOutcome::Ignore;
    }
    parse_range(range, total)
}

/// Parse a single-range `Range: bytes=...` header against a file of `total` bytes.
///
/// Multi-range requests are answered with their first range, which is what
/// `<video>` scrubbing needs and keeps the implementation simple.
fn parse_range(header_value: &str, total: u64) -> RangeOutcome {
    let Some(list) = header_value.trim().strip_prefix("bytes=") else {
        return RangeOutcome::Ignore;
    };
    let first = list.split(',').next().unwrap_or("").trim();
    if first.is_empty() {
        return RangeOutcome::NotSatisfiable;
    }
    let Some((from, to)) = first.split_once('-') else {
        return RangeOutcome::Ignore;
    };
    let from = from.trim();
    let to = to.trim();

    if from.is_empty() {
        // Suffix range: the last `N` bytes.
        let Ok(suffix) = to.parse::<u64>() else {
            return RangeOutcome::Ignore;
        };
        if suffix == 0 || total == 0 {
            return RangeOutcome::NotSatisfiable;
        }
        return RangeOutcome::Satisfiable {
            start: total.saturating_sub(suffix),
            end: total - 1,
        };
    }

    let Ok(start) = from.parse::<u64>() else {
        return RangeOutcome::Ignore;
    };
    if start >= total {
        return RangeOutcome::NotSatisfiable;
    }
    let end = if to.is_empty() {
        total - 1
    } else {
        match to.parse::<u64>() {
            Ok(end) => end.min(total - 1),
            Err(_) => return RangeOutcome::Ignore,
        }
    };
    if end < start {
        return RangeOutcome::NotSatisfiable;
    }
    RangeOutcome::Satisfiable { start, end }
}

fn mime_for_path(path: &Path) -> &'static str {
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    match extension.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "tif" | "tiff" => "image/tiff",
        "avif" => "image/avif",
        "heic" => "image/heic",
        "heif" => "image/heif",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "mkv" => "video/x-matroska",
        _ => "application/octet-stream",
    }
}

fn attachment_header(filename: &str) -> String {
    let ascii: String = filename
        .chars()
        .map(|ch| match ch {
            '"' | '\\' | '/' | ';' | '%' => '_',
            ' '..='~' => ch,
            _ => '_',
        })
        .collect();

    let mut encoded = String::with_capacity(filename.len());
    for byte in filename.bytes() {
        if byte.is_ascii_alphanumeric() || b"!#$&+-.^_`|~".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    format!("attachment; filename=\"{ascii}\"; filename*=UTF-8''{encoded}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_byte_ranges() {
        assert_eq!(
            parse_range("bytes=0-99", 1000),
            RangeOutcome::Satisfiable { start: 0, end: 99 }
        );
        assert_eq!(
            parse_range("bytes=100-", 1000),
            RangeOutcome::Satisfiable {
                start: 100,
                end: 999
            }
        );
        assert_eq!(
            parse_range("bytes=-100", 1000),
            RangeOutcome::Satisfiable {
                start: 900,
                end: 999
            }
        );
        // An end past the end of the file is clamped, not rejected.
        assert_eq!(
            parse_range("bytes=0-99999", 1000),
            RangeOutcome::Satisfiable { start: 0, end: 999 }
        );
    }

    #[test]
    fn rejects_unsatisfiable_ranges() {
        assert_eq!(
            parse_range("bytes=1000-", 1000),
            RangeOutcome::NotSatisfiable
        );
        assert_eq!(parse_range("bytes=5-2", 1000), RangeOutcome::NotSatisfiable);
        assert_eq!(parse_range("bytes=-0", 1000), RangeOutcome::NotSatisfiable);
        assert_eq!(parse_range("bytes=-10", 0), RangeOutcome::NotSatisfiable);
        assert_eq!(parse_range("bytes=", 1000), RangeOutcome::NotSatisfiable);
    }

    #[test]
    fn ignores_unknown_range_units() {
        assert_eq!(parse_range("items=0-1", 1000), RangeOutcome::Ignore);
        assert_eq!(parse_range("bytes=abc", 1000), RangeOutcome::Ignore);
    }

    #[test]
    fn names_downloads_safely_and_completely() {
        assert_eq!(
            attachment_header("a\"b\\c/d;e.jpg"),
            "attachment; filename=\"a_b_c_d_e.jpg\"; filename*=UTF-8''a%22b%5Cc%2Fd%3Be.jpg"
        );
        assert_eq!(
            attachment_header("ljeto \u{17e}.jpg"),
            "attachment; filename=\"ljeto _.jpg\"; filename*=UTF-8''ljeto%20%C5%BE.jpg"
        );
        let header = attachment_header("line\r\nbreak.jpg");
        assert!(!header.contains(['\r', '\n']), "{header}");
    }

    #[test]
    fn maps_mime_types() {
        assert_eq!(mime_for_path(Path::new("a/b.JPG")), "image/jpeg");
        assert_eq!(mime_for_path(Path::new("a/b.avif")), "image/avif");
        assert_eq!(mime_for_path(Path::new("a/b.AVIF")), "image/avif");
        assert_eq!(mime_for_path(Path::new("a/b.heic")), "image/heic");
        assert_eq!(mime_for_path(Path::new("a/b.HEIC")), "image/heic");
        assert_eq!(mime_for_path(Path::new("a/b.heif")), "image/heif");
        assert_eq!(mime_for_path(Path::new("a/b.HEIF")), "image/heif");
        assert_eq!(mime_for_path(Path::new("clip.mov")), "video/quicktime");
        assert_eq!(
            mime_for_path(Path::new("notes.txt")),
            "application/octet-stream"
        );
    }
}
