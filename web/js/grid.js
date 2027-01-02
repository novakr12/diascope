import { thumbUrl } from './api.js';
import { $, el, playIcon } from './dom.js';
import { dayLabelOf, formatCount, formatDuration, hexToRgba, monthLabelOf } from './format.js';
import {
  anchorAt, buildTimeline, extendTimeline, offsetOfAnchor, placeRow, rowIndexOf, rowsBetween,
  survivingIndex
} from './layout.js';
import { state } from './state.js';

const OVERSCAN_SCREENS = 1.5;
const LOAD_AHEAD_SCREENS = 2.5;
const SETTLE_MS = 80;
const SCROLL_IDLE_MS = 150;

const root = $('grid');
const topbar = $('topbar');
const sections = new Map();
const tiles = new Map();
const unloaded = new Set();

let timeline = buildTimeline([], readMetrics());
let gridTop = 0;
let viewHeight = window.innerHeight;
let mounted = { start: 0, end: 0 };
let isStale = true;
let frame = 0;
let settleTimer = 0;
let lastFrom = 0;
let lastScrollAt = -Infinity;
let focusTarget = null;
let nearEnd = () => {};

function readMetrics() {
  const style = getComputedStyle(root);
  const px = (name) => parseFloat(style.getPropertyValue(name));
  return {
    width: Math.floor(root.clientWidth),
    gutter: px('--gutter'),
    firstMonthGap: px('--first-month-gap'),
    monthGap: px('--month-gap'),
    monthTitle: px('--month-title-h'),
    dayGap: px('--day-gap'),
    dayHead: px('--day-head-h')
  };
}

function createTile(item) {
  const isVideo = item.kind === 'video';
  const img = el('img', { class: 'tile-img', alt: '', decoding: 'async', draggable: 'false' });
  const node = el('button', {
    class: isVideo ? 'tile tile-video' : 'tile',
    type: 'button',
    'data-id': item.id,
    'aria-label': `${isVideo ? 'Video' : 'Photo'}: ${item.filename}`
  }, [img]);
  const tint = hexToRgba(item.blur_hex, 0.34);
  if (tint) node.style.setProperty('--tile-bg', tint);
  const duration = isVideo ? el('span', { class: 'tile-duration' }) : null;
  if (isVideo) node.append(el('span', { class: 'tile-play' }, [playIcon()]), duration);
  return { node, img, duration, item: null, box: '', top: 0 };
}

function updateTile(tile, item, { left, top, width, height }) {
  if (tile.item?.mtime_ns !== item.mtime_ns || tile.item.size_bytes !== item.size_bytes) {
    unloaded.add(tile);
    if (tile.duration) tile.duration.textContent = item.duration_ms > 0 ? formatDuration(item.duration_ms) : '';
  }
  tile.item = item;
  const box = `left:${left}px;top:${top}px;width:${width}px;height:${height}px`;
  if (tile.box === box) return;
  tile.box = box;
  Object.assign(tile.node.style, {
    left: `${left}px`, top: `${top}px`, width: `${width}px`, height: `${height}px`
  });
}

function dropTile(id, tile) {
  tile.img.removeAttribute('src');
  tile.node.remove();
  unloaded.delete(tile);
  tiles.delete(id);
}

function createSection(item) {
  const count = el('span', { class: 'day-count' });
  const head = el('header', { class: 'day-head' }, [
    el('span', { class: 'day-label', text: dayLabelOf(item) }),
    count
  ]);
  return { node: el('section', { class: 'day' }, [head]), head, count, title: null };
}

function updateSection(section, day, item) {
  if (day.titled && !section.title) {
    section.title = el('h2', { class: 'month-title', text: monthLabelOf(item) });
    section.node.prepend(section.title);
  } else if (!day.titled && section.title) {
    section.title.remove();
    section.title = null;
  }
  const hasMore = state.hasMore && day.end === timeline.items.length;
  section.count.textContent = `${formatCount(day.end - day.start)}${hasMore ? '+' : ''}`;
  section.node.style.top = `${day.top}px`;
  section.node.style.height = `${day.height}px`;
}

function focusedTileId() {
  return focusTarget ?? document.activeElement?.closest('.tile')?.dataset.id ?? null;
}

function indexOfItem(items, id) {
  return items.findIndex((item) => item.id === id);
}

function rowsToMount({ start, end }, focusedId) {
  const indexes = new Set();
  for (let index = start; index < end; index += 1) indexes.add(index);
  const focused = focusedId ? indexOfItem(timeline.items, focusedId) : -1;
  if (focused >= 0) {
    for (const neighbour of [focused - 1, focused, focused + 1]) {
      if (timeline.items[neighbour]) indexes.add(rowIndexOf(timeline, neighbour));
    }
  }
  return [...indexes].sort((a, b) => a - b).map((index) => timeline.rows[index]);
}

function dropUnwanted(rows) {
  const ids = new Set();
  for (const row of rows) {
    for (let index = row.start; index < row.end; index += 1) ids.add(timeline.items[index].id);
  }
  for (const [id, tile] of tiles) if (!ids.has(id)) dropTile(id, tile);

  const days = new Set(rows.map((row) => row.day.key));
  for (const [key, section] of sections) {
    if (days.has(key)) continue;
    section.node.remove();
    sections.delete(key);
  }
}

function placeBefore(parent, node, cursor) {
  if (node === cursor) return cursor.nextSibling;
  parent.insertBefore(node, cursor);
  return cursor;
}

function mountRow(row, section, cursor) {
  const top = row.top - row.day.top;
  for (const { item, left, width } of placeRow(timeline, row)) {
    let tile = tiles.get(item.id);
    if (!tile) {
      tile = createTile(item);
      tiles.set(item.id, tile);
    }
    updateTile(tile, item, { left, top, width, height: row.height });
    tile.top = row.top;
    cursor = placeBefore(section.node, tile.node, cursor);
  }
  return cursor;
}

function mount(range) {
  const focusedId = focusedTileId();
  const rows = rowsToMount(range, focusedId);
  dropUnwanted(rows);

  let sectionCursor = root.firstChild;
  let tileCursor = null;
  let section = null;
  let day = null;
  for (const row of rows) {
    if (row.day !== day) {
      day = row.day;
      const first = timeline.items[day.start];
      section = sections.get(day.key) ?? createSection(first);
      sections.set(day.key, section);
      updateSection(section, day, first);
      sectionCursor = placeBefore(root, section.node, sectionCursor);
      tileCursor = section.head.nextSibling;
    }
    tileCursor = mountRow(row, section, tileCursor);
  }

  mounted = range;
  isStale = false;
  const focused = tiles.get(focusedId)?.node;
  if (focused && focused !== document.activeElement) focused.focus({ preventScroll: true });
}

function loadImages(from) {
  const middle = from + viewHeight / 2;
  const nearestFirst = [...unloaded].sort((a, b) => Math.abs(a.top - middle) - Math.abs(b.top - middle));
  for (const tile of nearestFirst) tile.img.src = thumbUrl(tile.item, 'sm');
  unloaded.clear();
}

function render() {
  cancelAnimationFrame(frame);
  frame = 0;
  const from = window.scrollY - gridTop;
  const to = from + viewHeight;
  const margin = viewHeight * OVERSCAN_SCREENS;
  const range = rowsBetween(timeline, from - margin, to + margin);
  if (isStale || range.start !== mounted.start || range.end !== mounted.end) mount(range);

  const isFlying = Math.abs(from - lastFrom) > viewHeight / 2;
  lastFrom = from;
  clearTimeout(settleTimer);
  if (isFlying) settleTimer = setTimeout(render, SETTLE_MS);
  else loadImages(from);

  if (timeline.height - to < viewHeight * LOAD_AHEAD_SCREENS) nearEnd();
}

function requestRender() {
  if (!frame) frame = requestAnimationFrame(render);
}

function applyTimeline(next, scrollTop) {
  timeline = next;
  isStale = true;
  root.style.height = `${timeline.height}px`;
  if (Math.abs(scrollTop - window.scrollY) >= 0.5) window.scrollTo(0, scrollTop);
  lastFrom = window.scrollY - gridTop;
  render();
}

function coveredHeight() {
  return topbar.offsetHeight + timeline.metrics.dayHead - gridTop;
}

function topRow() {
  return anchorAt(timeline, window.scrollY + coveredHeight());
}

function rebuild(metrics) {
  const previous = timeline;
  const { items } = state;
  const anchor = topRow();
  const index = anchor ? survivingIndex(previous.items, anchor.itemIndex, items) : -1;
  const next = buildTimeline(items, metrics, metrics === previous.metrics ? items[index]?.id : null);
  const scrollTop = index < 0 ? window.scrollY : offsetOfAnchor(next, anchor, index) - coveredHeight();

  const focusedId = focusedTileId();
  if (focusedId && indexOfItem(items, focusedId) < 0) {
    const lost = indexOfItem(previous.items, focusedId);
    focusTarget = items[survivingIndex(previous.items, lost, items)]?.id ?? null;
  }
  applyTimeline(next, scrollTop);
  focusTarget = null;
}

export function syncGrid() {
  rebuild(timeline.metrics);
}

export function resetGrid() {
  applyTimeline(buildTimeline(state.items, timeline.metrics), 0);
}

export function appendToGrid() {
  extendTimeline(timeline);
  root.style.height = `${timeline.height}px`;
  isStale = true;
  requestRender();
}

export function fitGrid() {
  const width = Math.floor(root.clientWidth);
  const isCovered = document.body.classList.contains('is-locked');
  if (width && width !== timeline.metrics.width && !isCovered) rebuild(readMetrics());
}

export function retryBrokenTiles() {
  for (const tile of tiles.values()) {
    if (tile.node.classList.contains('is-broken')) unloaded.add(tile);
  }
  requestRender();
}

export function lastItemInView() {
  const row = topRow() && timeline.rows[mounted.end - 1];
  return row ? timeline.items[row.end - 1] : null;
}

export function tileNode(id) {
  return tiles.get(id)?.node ?? null;
}

export function focusItem(id) {
  if (indexOfItem(timeline.items, id) < 0) return false;
  focusTarget = id;
  mount(mounted);
  focusTarget = null;
  requestRender();
  return true;
}

export function isScrolling() {
  return performance.now() - lastScrollAt < SCROLL_IDLE_MS;
}

function observeSizes() {
  new ResizeObserver(() => {
    document.documentElement.style.setProperty('--topbar-h', `${topbar.offsetHeight}px`);
    gridTop = root.offsetTop;
    requestRender();
  }).observe(topbar);

  let fitFrame = 0;
  new ResizeObserver(() => {
    if (fitFrame) return;
    fitFrame = requestAnimationFrame(() => {
      fitFrame = 0;
      fitGrid();
    });
  }).observe(root);

  window.addEventListener('resize', () => {
    viewHeight = window.innerHeight;
    requestRender();
  });
}

export function initGrid({ onOpen, onNearEnd }) {
  nearEnd = onNearEnd;
  gridTop = root.offsetTop;
  root.addEventListener('click', (event) => {
    const tile = event.target.closest('.tile');
    if (tile) onOpen(tile.dataset.id);
  });
  root.addEventListener('load', ({ target }) => {
    target.classList.add('is-loaded');
    target.closest('.tile').classList.remove('is-broken');
  }, true);
  root.addEventListener('error', ({ target }) => {
    target.closest('.tile').classList.add('is-broken');
  }, true);
  window.addEventListener('scroll', () => {
    lastScrollAt = performance.now();
    requestRender();
  }, { passive: true });
  observeSizes();
}
