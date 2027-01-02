import { $ } from './dom.js';
import { clearStageAnimation, prefersReducedMotion } from './flip.js';
import { clamp } from './format.js';

const MIN_ZOOM = 1;
const LEAST_LARGEST_ZOOM = 6;
const LARGEST_PIXEL = 2;
const TOGGLE_ZOOM = 2.5;
const KEY_STEP = 1.35;
const SMOOTH_MS = 220;
const VIDEO_CONTROLS_HEIGHT = 52;
const DRAG_THRESHOLD = 4;

const stage = $('lb-stage');
const image = $('lb-img');
const video = $('lb-video');
const zoomButton = $('lb-zoom');

let scale = 1;
let panX = 0;
let panY = 0;
let drag = null;
let smoothTimer = 0;
let hasJustPanned = false;
let zoomChanged = () => {};
let photoWidth = () => 0;

function activeMedia() {
  return video.hidden ? image : video;
}

export function zoomScale() {
  return scale;
}

export function isZoomed() {
  return scale > 1.01;
}

export function endedPanJustNow() {
  return hasJustPanned;
}

function clearSmooth() {
  clearTimeout(smoothTimer);
  image.classList.remove('is-zoom-smooth');
  video.classList.remove('is-zoom-smooth');
}

function clampPan(media) {
  const maxX = Math.max(0, (media.offsetWidth * scale - stage.clientWidth) / 2);
  const maxY = Math.max(0, (media.offsetHeight * scale - stage.clientHeight) / 2);
  panX = clamp(panX, -maxX, maxX);
  panY = clamp(panY, -maxY, maxY);
}

/* Photos and videos zoom the same way: a transform on the media element,
   never a layout change, with the pan clamped so that the picture cannot be
   dragged off screen. */
function applyZoom(isSmooth) {
  const media = activeMedia();
  clampPan(media);
  stage.classList.toggle('is-zoomed', isZoomed());
  zoomButton.setAttribute('aria-pressed', String(isZoomed()));
  clearSmooth();
  if (isSmooth && !prefersReducedMotion()) {
    media.classList.add('is-zoom-smooth');
    smoothTimer = setTimeout(clearSmooth, SMOOTH_MS);
  }
  media.style.transform = isZoomed()
    ? `translate3d(${panX.toFixed(1)}px, ${panY.toFixed(1)}px, 0) scale(${scale.toFixed(4)})`
    : '';
  zoomChanged();
}

function largestZoom() {
  return Math.max(LEAST_LARGEST_ZOOM, LARGEST_PIXEL * photoWidth() / Math.max(1, activeMedia().offsetWidth));
}

function setZoom(nextScale, { at = null, smooth = true } = {}) {
  clearStageAnimation();
  let target = clamp(nextScale, MIN_ZOOM, largestZoom());
  if (target < 1.03) target = 1;
  const ratio = target / scale;
  /* Keep the point under the cursor pinned while the scale changes. */
  const stageRect = stage.getBoundingClientRect();
  const x = at ? at.clientX - (stageRect.left + stageRect.width / 2) : 0;
  const y = at ? at.clientY - (stageRect.top + stageRect.height / 2) : 0;
  panX = x - (x - panX) * ratio;
  panY = y - (y - panY) * ratio;
  scale = target;
  applyZoom(smooth);
}

export function toggleZoom(at) {
  setZoom(isZoomed() ? 1 : TOGGLE_ZOOM, { at });
}

export function zoomIn() {
  setZoom(scale * KEY_STEP);
}

export function zoomOut() {
  setZoom(scale / KEY_STEP);
}

export function zoomToFit() {
  setZoom(1);
}

export function refitZoom() {
  if (isZoomed()) applyZoom(false);
}

/* Instant reset for paging and closing, where a transition would fight the
   FLIP open/close animation. */
export function resetZoom() {
  clearStageAnimation();
  clearSmooth();
  scale = 1;
  panX = 0;
  panY = 0;
  drag = null;
  stage.classList.remove('is-panning', 'is-zoomed');
  image.style.transform = '';
  video.style.transform = '';
  zoomButton.setAttribute('aria-pressed', 'false');
}

function onWheel(event) {
  const unit = event.deltaMode === 1 ? 24 : event.deltaMode === 2 ? 240 : 1;
  const delta = clamp(event.deltaY * unit, -180, 180);
  if (delta === 0) return;
  event.preventDefault();
  /* Wheel zoom is continuous, so no CSS transition may be running. */
  setZoom(scale * Math.exp(-delta * 0.0022), { at: event, smooth: false });
}

function isOnVideoControls(event) {
  return event.target === video
    && event.clientY > video.getBoundingClientRect().bottom - VIDEO_CONTROLS_HEIGHT;
}

function startDrag(event) {
  if (!isZoomed() || !event.isPrimary || isOnVideoControls(event)) return;
  if (event.pointerType !== 'touch' && event.button !== 0) return;
  drag = { id: event.pointerId, x: event.clientX, y: event.clientY, panX, panY, hasMoved: false };
}

/* A pan only starts after a few pixels of travel, so a plain click on the
   stage still closes the lightbox. */
function moveDrag(event) {
  if (event.pointerId !== drag?.id) return;
  const dx = event.clientX - drag.x;
  const dy = event.clientY - drag.y;
  if (!drag.hasMoved && Math.max(Math.abs(dx), Math.abs(dy)) > DRAG_THRESHOLD) {
    drag.hasMoved = true;
    stage.classList.add('is-panning');
    stage.setPointerCapture(event.pointerId);
  }
  if (!drag.hasMoved) return;
  event.preventDefault();
  panX = drag.panX + dx;
  panY = drag.panY + dy;
  applyZoom(false);
}

function endDrag(event) {
  if (event.pointerId !== drag?.id) return;
  if (drag.hasMoved) {
    hasJustPanned = true;
    setTimeout(() => { hasJustPanned = false; }, 0);
  }
  stage.classList.remove('is-panning');
  drag = null;
}

export function initZoom({ onChange, widthOfPhoto }) {
  zoomChanged = onChange;
  photoWidth = widthOfPhoto;
  zoomButton.addEventListener('click', () => toggleZoom());
  image.addEventListener('dblclick', (event) => {
    event.preventDefault();
    toggleZoom(event);
  });
  stage.addEventListener('wheel', onWheel, { passive: false });
  stage.addEventListener('pointerdown', startDrag);
  stage.addEventListener('pointermove', moveDrag);
  stage.addEventListener('pointerup', endDrag);
  stage.addEventListener('pointercancel', endDrag);
}
