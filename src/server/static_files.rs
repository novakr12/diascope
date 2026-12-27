use axum::Router;
use axum::http::{HeaderMap, HeaderValue, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;

use super::assets::{ASSETS, Asset};
use super::http_cache::{REVALIDATE, is_current, not_modified};
use super::state::AppState;
use crate::config::short_hash;

pub(super) fn add_routes(router: Router<AppState>) -> Router<AppState> {
    ASSETS.iter().fold(router, |router, asset| {
        let etag = format!("\"{}\"", short_hash(asset.body.as_bytes()));
        router.route(
            asset.path,
            get(move |headers: HeaderMap| async move { serve(asset, etag, &headers) }),
        )
    })
}

fn serve(asset: &Asset, etag: String, headers: &HeaderMap) -> Response {
    if is_current(headers, &etag) {
        return not_modified(etag, REVALIDATE);
    }
    (
        [
            (header::CONTENT_TYPE, HeaderValue::from_static(asset.mime)),
            (header::CACHE_CONTROL, HeaderValue::from_static(REVALIDATE)),
            (
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            ),
        ],
        [(header::ETAG, etag)],
        asset.body,
    )
        .into_response()
}
