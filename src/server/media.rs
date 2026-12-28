use std::collections::HashMap;

use axum::Json;
use axum::extract::{Path, Query, State};
use serde_json::{Value, json};

use super::error::{ApiError, run_blocking};
use super::state::AppState;
use crate::db::{FolderEntry, MediaItem, MediaKind, MediaPage, MediaQuery};

/// Page size used when the client does not ask for an explicit `limit`.
const DEFAULT_LIMIT: usize = 120;
/// Upper bound accepted for `limit`.
const MAX_LIMIT: usize = 500;

pub(super) async fn status(
    State(state): State<AppState>,
    shared: Option<axum::Extension<super::guard::Shared>>,
) -> Result<Json<Value>, ApiError> {
    let library = state.library();
    let stats = library.stats().await?;

    Ok(Json(json!({
        "version": crate::config::VERSION,
        "root": if shared.is_some() {
            library.root_name()
        } else {
            library.root_display()
        },
        "scanning": library.scanner.is_scanning(),
        "total_photos": stats.total_photos,
        "total_videos": stats.total_videos,
        "total_bytes": stats.total_bytes,
        "shared": shared.is_some(),
    })))
}

pub(super) async fn folders(
    State(state): State<AppState>,
) -> Result<Json<Vec<FolderEntry>>, ApiError> {
    let db = state.library().db;
    run_blocking(move || db.list_folders()).await.map(Json)
}

pub(super) async fn list(
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Json<MediaPage>, ApiError> {
    let query = media_query(&params);
    let db = state.library().db;
    run_blocking(move || db.query_media(&query)).await.map(Json)
}

pub(super) fn media_query(params: &HashMap<String, String>) -> MediaQuery {
    let number = |name: &str| params.get(name).map(|value| value.trim());
    MediaQuery {
        folder: params.get("folder").cloned(),
        q: params.get("q").cloned(),
        kind: params
            .get("kind")
            .and_then(|kind| MediaKind::from_label(kind)),
        starred_only: false,
        before_taken: number("before_taken").and_then(|value| value.parse().ok()),
        before_id: params.get("before_id").cloned(),
        limit: number("limit")
            .and_then(|value| value.parse().ok())
            .unwrap_or(DEFAULT_LIMIT)
            .clamp(1, MAX_LIMIT),
    }
}

pub(super) async fn item(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<MediaItem>, ApiError> {
    state.library().item(id).await.map(Json)
}

pub(super) async fn rescan(State(state): State<AppState>) -> Json<Value> {
    Json(json!({ "started": state.library().rescan() }))
}
