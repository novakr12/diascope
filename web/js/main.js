import { isPanelOpen, initDetails, setPanel } from './details.js';
import { connectEvents } from './events.js';
import { clearFilters, focusSearch, initFilters } from './filters.js';
import { initFolders, loadFolders, renderFolderTree } from './folders.js';
import {
  appendToGrid, initGrid, isScrolling, lastItemInView, resetGrid, retryBrokenTiles, syncGrid
} from './grid.js';
import {
  closeLightbox, initLightbox, isLightboxOpen, openItem, openLightbox, stepLightbox, syncLightbox
} from './lightbox.js';
import { createLiveUpdates } from './live.js';
import { isLoading, loadMore, onMediaChange, refresh, reload } from './media.js';
import { closeDrawer, initSidebar, isNarrow } from './sidebar.js';
import { state } from './state.js';
import { applyScan, initStatus, loadStatus, updateStatePanel } from './status.js';
import { initTheme } from './theme.js';
import { refitZoom, toggleZoom, zoomIn, zoomOut, zoomToFit } from './zoom.js';

const GRID_UPDATES = { append: appendToGrid, merge: syncGrid, reset: resetGrid };

const LIGHTBOX_KEYS = {
  Escape: closeLightbox,
  ArrowLeft: () => stepLightbox(-1),
  ArrowRight: () => stepLightbox(1)
};
const LIGHTBOX_SHORTCUTS = {
  i: () => setPanel(!isPanelOpen()),
  z: () => toggleZoom(),
  '+': zoomIn,
  '=': zoomIn,
  '-': zoomOut,
  _: zoomOut,
  0: zoomToFit
};

const liveUpdates = createLiveUpdates({
  refresh: refreshLibrary,
  isBusy: () => isLoading() || isScrolling()
});

async function loadLibrary() {
  await Promise.all([loadStatus(), loadFolders()]);
  renderFolderTree();
}

async function refreshLibrary(expected) {
  const { root } = state;
  await loadLibrary();
  if (state.root === root) return refresh(expected, [lastItemInView(), openItem()].filter(Boolean));
  await reload();
  return state.error === null;
}

function onKeyDown(event) {
  if (event.defaultPrevented) return;
  const { key } = event;
  const isTyping = event.target.matches?.('input, textarea') ?? false;
  const hasModifier = event.metaKey || event.ctrlKey || event.altKey;
  if (isLightboxOpen()) {
    const action = LIGHTBOX_KEYS[key]
      ?? (isTyping || hasModifier ? undefined : LIGHTBOX_SHORTCUTS[key.toLowerCase()]);
    if (!action) return;
    event.preventDefault();
    action();
  } else if (key === '/' && !isTyping && !hasModifier) {
    event.preventDefault();
    focusSearch();
  } else if (key === 'Escape') {
    if (isTyping) event.target.blur();
    else closeDrawer();
  }
}

function offerPhoneApp() {
  if (!/Android/i.test(navigator.userAgent)) return;
  const link = document.getElementById('app-link');
  link.href = `diascope://open?address=${encodeURIComponent(location.origin)}`;
  link.hidden = false;
}

function init() {
  offerPhoneApp();
  initTheme();
  initSidebar();
  initDetails();
  initLightbox();
  initGrid({ onOpen: openLightbox, onNearEnd: loadMore });
  initFilters({ onChange: reload });
  initFolders({
    onSelect(path) {
      closeDrawer();
      if (state.filter.folder === path) return;
      state.filter.folder = path;
      reload();
    }
  });
  initStatus({
    onRetry: reload,
    onClearFilters() {
      clearFilters();
      renderFolderTree();
      reload();
    }
  });
  onMediaChange((change) => {
    GRID_UPDATES[change]?.();
    if (change !== 'failed') syncLightbox();
    updateStatePanel();
  });

  document.addEventListener('keydown', onKeyDown);
  window.addEventListener('resize', () => {
    refitZoom();
    if (isNarrow()) document.body.classList.remove('nav-collapsed');
    else closeDrawer();
  });

  updateStatePanel();
  connectEvents({
    onScan: applyScan,
    onUpdated: ({ added, removed }) => liveUpdates.note({ changed: added, removed }),
    onReconnect() {
      retryBrokenTiles();
      liveUpdates.note({ changed: Infinity, removed: Infinity });
    }
  });
  loadLibrary();
  reload();
}

init();
