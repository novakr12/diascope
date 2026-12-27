mod assets;
mod error;
mod events;
mod guard;
mod http_cache;
mod library;
mod listener;
mod media;
mod originals;
mod run;
mod state;
mod static_files;
mod thumbnails;
mod timeline;

use axum::Router;
use axum::middleware::from_fn_with_state;
use axum::routing::{get, post};

pub use library::ActiveLibrary;
pub use listener::bind_with_fallback;
pub(crate) use listener::serve_until;
pub use run::serve;
pub use state::AppState;

pub fn build_router(state: AppState) -> Router {
    static_files::add_routes(Router::new())
        .route("/api/status", get(media::status))
        .route("/api/folders", get(media::folders))
        .route("/api/media", get(media::list))
        .route("/api/timeline", get(timeline::timeline))
        .route("/api/media/{id}", get(media::item))
        .route("/api/thumb/{id}", get(thumbnails::thumbnail))
        .route("/api/original/{id}", get(originals::original))
        .route("/api/rescan", post(media::rescan))
        .route("/api/events", get(events::stream))
        .fallback(async || error::ApiError::not_found("no such endpoint"))
        .with_state(state)
}

/// The read-only gallery served to other devices, gated by the Share session
/// key so only someone who scanned the QR code gets in.
pub fn build_shared_router(state: AppState, token: String) -> Router {
    build_router(state)
        .layer(axum::Extension(guard::Shared))
        .layer(from_fn_with_state(
            std::sync::Arc::new(token),
            guard::shared_requests,
        ))
}
