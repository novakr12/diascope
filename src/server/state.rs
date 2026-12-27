use std::path::PathBuf;
use std::sync::{Arc, PoisonError, RwLock};

use axum::response::sse::Event;
use tokio::sync::broadcast;
use tokio::task::AbortHandle;

use super::events;
use super::library::ActiveLibrary;
use super::{build_shared_router, listener::SHARE_HOST};
use crate::config::{Config, DEFAULT_SHARE_PORT, cache_dir_for_root, update_settings};
use crate::scanner::Scanner;
use crate::share::ShareHandle;
use crate::thumbs::ThumbCache;

/// Shared application state handed to every route.
///
/// Cloning is cheap and every clone shares the same live library, so the
/// window and the pages on other devices always show the same folder, even
/// right after a hot swap.
#[derive(Clone)]
pub struct AppState {
    served: Arc<RwLock<Served>>,
    pages: broadcast::Sender<Event>,
    watch: bool,
    /// The optional LAN / Tailscale listener.
    share: ShareHandle,
    /// Preferred port for the LAN / Tailscale listener.
    share_port: u16,
}

struct Served {
    library: ActiveLibrary,
    follower: AbortHandle,
}

impl Drop for Served {
    fn drop(&mut self) {
        self.follower.abort();
    }
}

impl AppState {
    /// Build state around an explicit library root.
    ///
    /// Must be called from inside a Tokio runtime.
    pub fn new(root_dir: impl Into<PathBuf>, scanner: Scanner, thumbs: Arc<ThumbCache>) -> Self {
        Self::with_library(ActiveLibrary {
            root_dir: root_dir.into(),
            db: scanner.db().clone(),
            thumbs,
            scanner,
        })
    }

    pub fn open(config: &Config) -> Result<Self, String> {
        if config.root_dir.is_file() {
            return Err(format!("{} is not a folder", config.root_dir.display()));
        }
        let library = ActiveLibrary::open(config.root_dir.clone(), &config.cache_dir)?;
        let state = Self {
            watch: config.watch,
            share_port: config.share_port,
            ..Self::with_library(library)
        };
        state.library().start_indexing(state.watch);
        Ok(state)
    }

    fn with_library(library: ActiveLibrary) -> Self {
        let pages = events::channel();
        let follower = events::follow_scans(&library, pages.clone());
        Self {
            served: Arc::new(RwLock::new(Served { library, follower })),
            pages,
            watch: false,
            share: ShareHandle::default(),
            share_port: DEFAULT_SHARE_PORT,
        }
    }

    pub(super) fn pages(&self) -> &broadcast::Sender<Event> {
        &self.pages
    }

    /// Snapshot of the active library (cheap: only handles are cloned).
    pub fn library(&self) -> ActiveLibrary {
        self.served
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .library
            .clone()
    }

    /// Hot-swap the served library folder.
    ///
    /// The folder gets its own index and thumbnail cache, is remembered for the
    /// next start and every open page is told to reload.
    pub async fn switch_library(&self, new_root: PathBuf) -> Result<(), String> {
        let library = tokio::task::spawn_blocking(move || {
            let root = std::fs::canonicalize(&new_root).unwrap_or(new_root);
            if !root.is_dir() {
                return Err(format!("{} is not a folder", root.display()));
            }
            let cache_dir = cache_dir_for_root(&root);
            ActiveLibrary::open(root, &cache_dir)
        })
        .await
        .map_err(|err| format!("cannot open the folder: {err}"))??;

        let follower = events::follow_scans(&library, self.pages.clone());
        *self.served.write().unwrap_or_else(PoisonError::into_inner) = Served {
            library: library.clone(),
            follower,
        };
        library.start_indexing(self.watch);
        let _ = self.pages.send(events::reload_event());

        let root = library.root_dir;
        update_settings(move |settings| settings.root_dir = Some(root)).await;
        Ok(())
    }

    pub async fn enable_share(&self) -> Result<u16, String> {
        self.share
            .start(
                SHARE_HOST,
                build_shared_router(self.clone()),
                self.share_port,
            )
            .await
    }

    pub async fn disable_share(&self) {
        self.share.stop().await;
    }

    /// The port the library is shared on, if it is.
    pub async fn share_port(&self) -> Option<u16> {
        self.share.port().await
    }
}
