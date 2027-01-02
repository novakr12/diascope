use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock};

use axum::response::sse::Event;
use tokio::sync::broadcast;
use tokio::task::AbortHandle;

use super::events;
use super::library::ActiveLibrary;
use super::{build_shared_router, listener::SHARE_HOST};
use crate::config::{Config, DEFAULT_SHARE_PORT, cache_dir_for_root_in, update_settings};
use crate::scanner::Scanner;
use crate::share::{ShareHandle, ShareKey, ShareSession};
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
    watch: Arc<AtomicBool>,
    /// Optional explicit cache base (`--cache-dir` / `DIASCOPE_CACHE_DIR`).
    cache_base: Option<PathBuf>,
    /// The optional LAN / Tailscale listener.
    share: ShareHandle,
    /// Preferred port for the LAN / Tailscale listener.
    share_port: Arc<AtomicU16>,
    share_key: Arc<Mutex<Option<ShareKey>>>,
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
        Self::with_library(ActiveLibrary::from_parts(root_dir.into(), scanner, thumbs))
    }

    pub fn open(config: &Config) -> Result<Self, String> {
        if config.root_dir.is_file() {
            return Err(format!("{} is not a folder", config.root_dir.display()));
        }
        let library = ActiveLibrary::open(
            config.root_dir.clone(),
            &config.cache_dir,
            config.cache_base.as_deref(),
        )?;
        let state = Self {
            watch: Arc::new(AtomicBool::new(config.watch)),
            cache_base: config.cache_base.clone(),
            share_port: Arc::new(AtomicU16::new(config.share_port)),
            share_key: Arc::new(Mutex::new(config.share_key.clone())),
            ..Self::with_library(library)
        };
        state
            .library()
            .start_indexing(state.watch.load(Ordering::Relaxed));
        Ok(state)
    }

    fn with_library(library: ActiveLibrary) -> Self {
        let pages = events::channel();
        let follower = events::follow_scans(&library, pages.clone());
        Self {
            served: Arc::new(RwLock::new(Served { library, follower })),
            pages,
            watch: Arc::new(AtomicBool::new(false)),
            cache_base: None,
            share: ShareHandle::default(),
            share_port: Arc::new(AtomicU16::new(DEFAULT_SHARE_PORT)),
            share_key: Arc::default(),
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
        let cache_base = self.cache_base.clone();
        let library = tokio::task::spawn_blocking(move || {
            let root = std::fs::canonicalize(&new_root).unwrap_or(new_root);
            if !root.is_dir() {
                return Err(format!("{} is not a folder", root.display()));
            }
            let cache_dir = cache_dir_for_root_in(cache_base.as_deref(), &root, false);
            ActiveLibrary::open(root, &cache_dir, cache_base.as_deref())
        })
        .await
        .map_err(|err| format!("cannot open the folder: {err}"))??;

        let follower = events::follow_scans(&library, self.pages.clone());
        *self.served.write().unwrap_or_else(PoisonError::into_inner) = Served {
            library: library.clone(),
            follower,
        };
        library.start_indexing(self.watch.load(Ordering::Relaxed));
        let _ = self.pages.send(events::reload_event());

        let root = library.root_dir;
        update_settings(move |settings| settings.root_dir = Some(root)).await;
        Ok(())
    }

    /// Start (or keep) the LAN / Tailscale listener behind its session key.
    ///
    /// The key stays the same until sharing is switched off, so phones that
    /// scanned the code keep working after a restart.
    pub async fn enable_share(&self) -> Result<ShareSession, String> {
        let identity = {
            let mut saved = self.saved_key();
            match saved.as_ref().and_then(|key| key.open().ok()) {
                Some(identity) => identity,
                None => saved.insert(ShareKey::new()?).open()?,
            }
        };
        self.share
            .start(
                SHARE_HOST,
                build_shared_router(self.clone(), identity.token.clone()),
                self.share_port.load(Ordering::Relaxed),
                identity,
            )
            .await
    }

    pub async fn disable_share(&self) {
        self.share.stop().await;
        *self.saved_key() = None;
    }

    /// The secrets to remember for the next start.
    pub fn share_key(&self) -> Option<ShareKey> {
        self.saved_key().clone()
    }

    fn saved_key(&self) -> MutexGuard<'_, Option<ShareKey>> {
        self.share_key
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The port the library is shared on, if it is.
    pub async fn share_port(&self) -> Option<u16> {
        self.share.port().await
    }

    /// Prefer `port` for the LAN / Tailscale listener from now on.
    pub fn set_share_port(&self, port: u16) {
        self.share_port.store(port, Ordering::Relaxed);
    }

    /// Whether the library folder is watched for changes.
    pub fn set_watch(&self, watch: bool) {
        self.watch.store(watch, Ordering::Relaxed);
    }
}
