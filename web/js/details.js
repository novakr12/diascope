import { $, el, copyIcon } from './dom.js';
import { fetchJSON } from './api.js';
import { showToast } from './toast.js';
import { copyText } from './clipboard.js';
import { describeFullDate, formatBytes, formatDuration } from './format.js';

const lightbox = $('lightbox');
const panel = $('lb-panel');
const panelBody = $('lb-panel-body');
const infoBtn = $('lb-info');
const panelClose = $('lb-panel-close');

let current = null;
let panelOpen = false;

export function isPanelOpen() {
  return panelOpen;
}

export function setPanel(open) {
  panelOpen = !!open;
  lightbox.classList.toggle('show-panel', panelOpen);
  panel.setAttribute('aria-hidden', panelOpen ? 'false' : 'true');
  infoBtn.setAttribute('aria-pressed', panelOpen ? 'true' : 'false');
  if (panelOpen) loadItemDetail(current);
}

export function showDetails(item) {
  current = item;
  renderExif(item);
  if (panelOpen) loadItemDetail(item);
}

export function initDetails() {
  infoBtn.addEventListener('click', () => setPanel(!panelOpen));
  panelClose.addEventListener('click', () => setPanel(false));
}

function dtRow(label, value) {
  return el('div', { class: 'exif-row' }, [
    el('dt', { text: label }),
    el('dd', { text: value })
  ]);
}

function exifGroup(title, rows) {
  if (!rows.length) return null;
  return el('section', { class: 'exif-group' }, [
    el('h3', { text: title }),
    rows
  ]);
}

function mediaRows(item) {
  const rows = [dtRow('Captured', describeFullDate(item))];

  const width = Number(item.width) || 0;
  const height = Number(item.height) || 0;
  if (width > 0 && height > 0) {
    const megapixels = (width * height) / 1000000;
    let resolution = `${width.toLocaleString()} × ${height.toLocaleString()}`;
    if (megapixels >= 0.1) resolution += ` · ${megapixels.toFixed(megapixels < 10 ? 1 : 0)} MP`;
    rows.push(dtRow('Resolution', resolution));
  }
  if (item.kind === 'video' && Number(item.duration_ms) > 0) {
    rows.push(dtRow('Duration', formatDuration(item.duration_ms)));
  }
  if (Number(item.size_bytes) > 0) {
    rows.push(dtRow('Size', formatBytes(item.size_bytes)));
  }
  return rows;
}

function cameraName(item) {
  const make = typeof item.camera_make === 'string' ? item.camera_make.trim() : '';
  const model = typeof item.camera_model === 'string' ? item.camera_model.trim() : '';
  if (make && model) {
    return model.toLowerCase().startsWith(make.toLowerCase()) ? model : `${make} ${model}`;
  }
  return model || make;
}

function cameraRows(item) {
  const rows = [];
  const name = cameraName(item);
  if (name) rows.push(dtRow('Camera', name));
  if (item.lens_model) rows.push(dtRow('Lens', String(item.lens_model)));
  if (item.focal_length) rows.push(dtRow('Focal length', String(item.focal_length)));
  if (item.aperture) rows.push(dtRow('Aperture', String(item.aperture)));
  if (item.exposure) rows.push(dtRow('Shutter', String(item.exposure)));
  if (Number(item.iso) > 0) rows.push(dtRow('ISO', `ISO ${Number(item.iso)}`));
  return rows;
}

function pathRow(path) {
  const copy = () => copyPath(path);
  return el('div', { class: 'exif-row' }, [
    el('dt', { text: 'Path' }),
    el('dd', {}, [
      el('div', { class: 'exif-path' }, [
        el('code', {
          text: path,
          title: 'Click to copy',
          on: { click: copy }
        }),
        el('button', {
          class: 'exif-copy',
          type: 'button',
          'aria-label': 'Copy path',
          title: 'Copy path',
          on: { click: copy }
        }, [copyIcon()])
      ])
    ])
  ]);
}

function renderExif(item) {
  const path = String(item.rel_path || item.filename || '');
  const frag = document.createDocumentFragment();
  const groups = [
    exifGroup('Media', mediaRows(item)),
    exifGroup('Camera', cameraRows(item)),
    exifGroup('File', [pathRow(path), dtRow('Filename', item.filename || '—')])
  ];
  for (const group of groups) {
    if (group) frag.append(group);
  }
  panelBody.replaceChildren(frag);
}

/* The list payload already carries the metadata; re-reading /api/media/{id} keeps the panel honest. */
async function loadItemDetail(item) {
  try {
    const detail = await fetchJSON(`/api/media/${encodeURIComponent(item.id)}`);
    if (panelOpen && item === current) renderExif(detail);
  } catch { /* keep the list payload on failure */ }
}

async function copyPath(text) {
  const ok = await copyText(text);
  showToast(ok ? 'Path copied' : 'Could not copy path');
}
