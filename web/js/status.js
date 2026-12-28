import { fetchJSON } from './api.js';
import { $, el } from './dom.js';
import { formatBytes, formatCount } from './format.js';
import { isFiltered, state } from './state.js';
import { showToast } from './toast.js';

const versionPill = $('version-pill');
const stats = $('library-stats');
const rescanButton = $('rescan-btn');
const rescanLabel = $('rescan-label');
const scanProgress = $('scan-progress');
const panel = $('state-panel');
const panelTitle = $('state-title');
const panelText = $('state-text');
const panelAction = $('state-action');
const gridFoot = $('grid-foot');

export async function loadStatus() {
  let data;
  try {
    data = await fetchJSON('/api/status');
  } catch {
    return;
  }
  state.version = data.version;
  state.root = data.root;
  state.shared = Boolean(data.shared);
  if (!data.shared) offerPhoneApp();
  applyScan(data);
}

function offerPhoneApp() {
  if (!/Android/i.test(navigator.userAgent)) return;
  const link = $('app-link');
  link.href = `diascope://open?${new URLSearchParams({ address: window.location.origin })}`;
  link.hidden = false;
}

export function applyScan(data) {
  state.scanning = data.scanning;
  state.totalPhotos = data.total_photos;
  state.totalVideos = data.total_videos;
  state.totalBytes = data.total_bytes;
  renderStatus();
}

function renderStatus() {
  versionPill.textContent = `v${state.version}`;
  versionPill.hidden = !state.version;
  rescanButton.dataset.busy = String(state.scanning);
  rescanButton.disabled = state.scanning;
  rescanButton.hidden = Boolean(state.shared);
  rescanButton.setAttribute('aria-busy', String(state.scanning));
  rescanLabel.textContent = state.scanning ? 'Scanning…' : 'Rescan';
  scanProgress.hidden = !state.scanning;
  renderStats();
  updateStatePanel();
}

function renderStats() {
  const parts = [`${formatCount(state.totalPhotos)} photos`, `${formatCount(state.totalVideos)} videos`];
  if (state.totalBytes > 0) parts.push(formatBytes(state.totalBytes));
  const root = el('div', { text: state.root, title: state.root, style: { overflowWrap: 'anywhere' } });
  stats.replaceChildren(el('div', { text: parts.join(' · ') }), root);
}

function describeEmptyGrid() {
  if (!state.loadedOnce) return { title: 'Loading library…' };
  if (state.error) {
    return { title: 'Could not load the library', text: state.error, action: 'Try again' };
  }
  if (isFiltered()) {
    return {
      title: 'No matches',
      text: 'Nothing in this view matches the current search or filter.',
      action: 'Clear filters'
    };
  }
  if (state.scanning) {
    const indexed = state.totalPhotos + state.totalVideos;
    return {
      title: 'Indexing your library…',
      text: indexed > 0
        ? `${formatCount(indexed)} items found so far. New photos appear here as they are indexed.`
        : 'Reading metadata and building thumbnails.'
    };
  }
  return {
    title: 'No media yet',
    text: 'Point Diascope at a folder of photos and videos, then rescan.',
    action: state.shared ? '' : 'Rescan library'
  };
}

export function updateStatePanel() {
  gridFoot.hidden = !state.loadingMore;
  panel.hidden = state.items.length > 0;
  if (panel.hidden) return;
  const { title, text = '', action = '' } = describeEmptyGrid();
  panel.classList.toggle('is-busy', (!state.loadedOnce || state.scanning) && !state.error);
  panelTitle.textContent = title;
  panelText.textContent = text;
  panelAction.textContent = action;
  panelAction.hidden = !action;
}

async function rescan() {
  if (state.scanning) return;
  try {
    await fetchJSON('/api/rescan', { method: 'POST' });
    state.scanning = true;
    renderStatus();
    showToast('Scanning library…');
    loadStatus();
  } catch {
    showToast('Rescan failed');
  }
}

export function initStatus({ onRetry, onClearFilters }) {
  rescanButton.addEventListener('click', rescan);
  panelAction.addEventListener('click', () => {
    if (state.error) onRetry();
    else if (isFiltered()) onClearFilters();
    else rescan();
  });
}
