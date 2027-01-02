use std::convert::Infallible;
use std::sync::Arc;

use axum::extract::State;
use axum::response::sse::{Event, KeepAlive, Sse};
use serde_json::json;
use tokio::sync::broadcast;
use tokio::sync::broadcast::error::RecvError;
use tokio_stream::wrappers::BroadcastStream;
use tokio_stream::{Stream, StreamExt};

use super::error::ApiError;
use super::library::{ActiveLibrary, prune_thumbs};
use super::state::AppState;
use crate::db::{Db, LibraryStats};
use crate::scanner::ScanEvent;
use crate::thumbs::ThumbCache;

const EVENT_BUFFER: usize = 64;

pub(super) fn channel() -> broadcast::Sender<Event> {
    broadcast::channel(EVENT_BUFFER).0
}

pub(super) fn follow_scans(
    library: &ActiveLibrary,
    pages: broadcast::Sender<Event>,
) -> tokio::task::AbortHandle {
    let scans = library.scanner.subscribe();
    let db = library.db.clone();
    let thumbs = Arc::clone(&library.thumbs);
    tokio::spawn(forward_scans(scans, db, thumbs, pages)).abort_handle()
}

async fn forward_scans(
    mut scans: broadcast::Receiver<ScanEvent>,
    db: Db,
    thumbs: Arc<ThumbCache>,
    pages: broadcast::Sender<Event>,
) {
    let mut pruned_startup = false;
    loop {
        match scans.recv().await {
            Ok(ScanEvent::Started) => {
                let db = db.clone();
                let stats = tokio::task::spawn_blocking(move || db.stats()).await;
                if let Ok(Ok(stats)) = stats {
                    let _ = pages.send(scan_event(true, &stats));
                }
            }
            Ok(ScanEvent::Stored { added }) => {
                let _ = pages.send(updated_event(added, 0));
            }
            Ok(ScanEvent::Finished {
                added,
                removed,
                stats,
            }) => {
                let _ = pages.send(scan_event(false, &stats));
                if added > 0 || removed > 0 {
                    let _ = pages.send(updated_event(added, removed));
                }
                if added > 0 || removed > 0 || !pruned_startup {
                    pruned_startup = true;
                    let (db, thumbs) = (db.clone(), Arc::clone(&thumbs));
                    let _ = tokio::task::spawn_blocking(move || prune_thumbs(&db, &thumbs)).await;
                }
            }
            Err(RecvError::Lagged(_)) => {
                let _ = pages.send(reload_event());
            }
            Err(RecvError::Closed) => return,
        }
    }
}

pub(super) async fn stream(
    State(state): State<AppState>,
) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, ApiError> {
    // Subscribe before reading initial stats so scan events during the query aren't missed.
    let live = BroadcastStream::new(state.pages().subscribe());
    let library = state.library();
    let stats = library.stats().await?;
    let now = scan_event(library.scanner.is_scanning(), &stats);

    let live = live.map(|event| event.unwrap_or_else(|_lagged| reload_event()));
    let events = tokio_stream::once(now).chain(live).map(Ok);
    Ok(Sse::new(events).keep_alive(KeepAlive::default()))
}

fn scan_event(scanning: bool, stats: &LibraryStats) -> Event {
    Event::default().event("scan").data(
        json!({
            "scanning": scanning,
            "total_photos": stats.total_photos,
            "total_videos": stats.total_videos,
            "total_bytes": stats.total_bytes,
        })
        .to_string(),
    )
}

// Sent when a slow client lags past the broadcast buffer so the UI knows to reload fully.
pub(super) fn reload_event() -> Event {
    updated_event(usize::MAX, usize::MAX)
}

fn updated_event(added: usize, removed: usize) -> Event {
    Event::default()
        .event("updated")
        .data(json!({ "added": added, "removed": removed }).to_string())
}

#[cfg(test)]
mod tests {
    use axum::response::IntoResponse;

    use super::*;
    use crate::scanner::Scanner;

    #[tokio::test]
    async fn a_page_that_fell_behind_is_told_to_reload() {
        let dir = std::env::temp_dir().join("diascope-events-test-unused");
        let scanner = Scanner::new(Db::open_in_memory().expect("open index"), &dir);
        let state = AppState::new(&dir, scanner, Arc::new(ThumbCache::new(&dir)));
        let Ok(answer) = stream(State(state.clone())).await else {
            panic!("no event stream");
        };
        for _ in 0..EVENT_BUFFER + 10 {
            let _ = state
                .pages()
                .send(scan_event(true, &LibraryStats::default()));
        }

        let mut messages = answer.into_response().into_body().into_data_stream();
        for expected in ["event: scan", "event: updated", "event: scan"] {
            let message = messages
                .next()
                .await
                .expect("open stream")
                .expect("message");
            let message = String::from_utf8_lossy(&message);
            assert!(message.starts_with(expected), "{message}");
            assert!(!message.contains("\"added\":1,"), "{message}");
        }
    }
}
