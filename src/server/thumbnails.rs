use std::collections::HashMap;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, header};
use axum::response::{IntoResponse, Response};

use super::error::ApiError;
use super::http_cache::{IMMUTABLE, REVALIDATE, is_current, not_modified};
use super::state::AppState;
use crate::thumbs::{JPEG_MIME, ThumbSize};

pub(super) async fn thumbnail(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(params): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let size = match params.get("size").map(|value| value.trim()) {
        Some("lg") | Some("large") => ThumbSize::Lg,
        _ => ThumbSize::Sm,
    };
    let cache_control = if params.contains_key("v") {
        IMMUTABLE
    } else {
        REVALIDATE
    };

    let library = state.library();
    let item = library.item(id).await?;
    let etag = format!(
        "\"{}-{}-{}-{}\"",
        item.id,
        item.mtime_ns,
        item.size_bytes,
        size.suffix()
    );
    if is_current(&headers, &etag) {
        return Ok(not_modified(etag, cache_control));
    }

    let (bytes, mime) = library
        .thumbs
        .get_or_generate(&library.root_dir, &item, size)
        .await
        .map_err(ApiError::internal)?;

    let nosniff = (header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    if mime != JPEG_MIME {
        let headers = [
            (header::CONTENT_TYPE, mime),
            (header::CACHE_CONTROL, REVALIDATE),
            nosniff,
        ];
        return Ok((headers, bytes).into_response());
    }
    let headers = [
        (header::CONTENT_TYPE, mime),
        (header::CACHE_CONTROL, cache_control),
        nosniff,
    ];
    Ok((headers, [(header::ETAG, etag)], bytes).into_response())
}
