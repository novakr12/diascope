use std::collections::HashMap;
use std::fmt::Write as _;
use std::hash::{DefaultHasher, Hash, Hasher};

use axum::extract::{Query, State};
use axum::http::{HeaderMap, header};
use axum::response::{IntoResponse, Response};

use super::error::{ApiError, run_blocking};
use super::http_cache::{REVALIDATE, is_current, not_modified};
use super::media::media_query;
use super::state::AppState;
use crate::db::TimelineItem;

pub(super) async fn timeline(
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let query = media_query(&params);
    let db = state.library().db;
    let body = run_blocking(move || Ok(to_json(&db.timeline(&query)?))).await?;

    let mut hasher = DefaultHasher::new();
    body.hash(&mut hasher);
    let etag = format!("\"{:016x}\"", hasher.finish());
    if is_current(&headers, &etag) {
        return Ok(not_modified(etag, REVALIDATE));
    }
    let headers = [
        (header::CONTENT_TYPE, "application/json".to_owned()),
        (header::CACHE_CONTROL, REVALIDATE.to_owned()),
        (header::ETAG, etag),
    ];
    Ok((headers, body).into_response())
}

fn to_json(items: &[TimelineItem]) -> String {
    let mut json = String::with_capacity(items.len() * 72 + 16);
    json.push_str("{\"items\":[");
    for (index, item) in items.iter().enumerate() {
        let duration = match item.duration_ms {
            _ if !item.is_video => -1,
            Some(ms) => i64::from(ms),
            None => 0,
        };
        let _ = write!(
            json,
            "{}[\"{}\",{},{},{},{},{duration}]",
            if index == 0 { "" } else { "," },
            item.media_id(),
            item.taken_at,
            // An opaque version for the apps: an edit can keep the time and change only the size.
            item.mtime_ns.wrapping_add_unsigned(item.size_bytes),
            item.width,
            item.height,
        );
    }
    json.push_str("]}");
    json
}
