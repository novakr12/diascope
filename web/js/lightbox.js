import { downloadUrl, originalUrl, thumbUrl } from './api.js';
import { setPanel, showDetails } from './details.js';
import { $ } from './dom.js';
import { animateClose, animateOpen, clearStageAnimation, prefersReducedMotion } from './flip.js';
import { describeItemDate, formatCount } from './format.js';
import { fitGrid, focusItem, tileNode } from './grid.js';
import { loadMore } from './media.js';
import { state } from './state.js';
import { showToast } from './toast.js';
import { endedPanJustNow, initZoom, isZoomed, resetZoom, zoomScale } from './zoom.js';

const CLOSE_MS = 230;
const SPINNER_DELAY_MS = 180;
const LOAD_AHEAD_ITEMS = 4;

const lightbox = $('lightbox');
const stage = $('lb-stage');
const image = $('lb-img');
const video = $('lb-video');
const spinner = $('lb-loading');
const nameLabel = $('lb-name');
const dateLabel = $('lb-date');
const downloadLink = $('lb-download');
const closeButton = $('lb-close');
const previousButton = $('lb-prev');
const nextButton = $('lb-next');
const counter = $('lb-counter');

let index = -1;
let current = null;
let openerId = null;
let isOpen = false;
let imageUrl = '';
let closeTimer = 0;
let spinnerTimer = 0;
let preloads = new Map();
const withoutOriginal = new Set();
let touch = null;

export function isLightboxOpen() {
  return isOpen;
}

export function openItem() {
  return isOpen ? current : null;
}

export function openLightbox(id) {
  index = state.items.findIndex((item) => item.id === id);
  if (index < 0) return;
  isOpen = true;
  openerId = id;
  clearTimeout(closeTimer);
  clearStageAnimation();
  lightbox.hidden = false;
  lightbox.setAttribute('aria-hidden', 'false');
  document.body.classList.add('is-locked');
  showCurrent();
  if (prefersReducedMotion()) {
    lightbox.classList.add('is-visible');
  } else {
    animateOpen(tileNode(id), current, () => {
      if (isOpen) lightbox.classList.add('is-visible');
      return isOpen;
    });
  }
  lightbox.focus({ preventScroll: true });
  setPageInert(true);
}

function setPageInert(isInert) {
  for (const node of document.querySelectorAll('.skip-link, #topbar, #sidebar, #content')) node.inert = isInert;
}

export function closeLightbox() {
  if (!isOpen) return;
  isOpen = false;
  setPageInert(false);
  clearTimeout(closeTimer);
  clearStageAnimation();
  /* Pause rather than tear the video down: the current frame has to stay
     on screen so it can zoom back into its grid tile. */
  video.pause();
  hideSpinner();
  resetZoom();
  setPanel(false);
  preload([]);
  document.body.classList.remove('is-locked');
  fitGrid();
  const isAnimated = !prefersReducedMotion();
  if (isAnimated) animateClose(tileNode(current.id), current);
  lightbox.classList.remove('is-visible');
  closeTimer = setTimeout(tearDown, isAnimated ? CLOSE_MS : 0);
  if (!focusItem(openerId)) focusItem(state.items[Math.min(index, state.items.length - 1)]?.id);
}

function tearDown() {
  lightbox.hidden = true;
  lightbox.setAttribute('aria-hidden', 'true');
  clearImage();
  stopVideo();
  clearStageAnimation();
  current = null;
}

function showSpinnerSoon() {
  hideSpinner();
  spinnerTimer = setTimeout(() => {
    if (isOpen && !isZoomed()) spinner.hidden = false;
  }, SPINNER_DELAY_MS);
}

function hideSpinner() {
  clearTimeout(spinnerTimer);
  spinner.hidden = true;
}

/* Assigning `src` twice to the same URL restarts the request and would
   flash the loading spinner, so only touch the attribute on a real change. */
function setImage(url) {
  if (imageUrl === url) return;
  showSpinnerSoon();
  imageUrl = url;
  image.src = url;
}

function clearImage() {
  imageUrl = '';
  image.removeAttribute('src');
}

function stopVideo() {
  video.pause();
  if (video.hasAttribute('src')) {
    video.removeAttribute('src');
    video.load();
  }
  video.removeAttribute('poster');
}

function showVideo(item) {
  hideSpinner();
  image.hidden = true;
  clearImage();
  stopVideo();
  video.hidden = false;
  /* The cached thumbnail stands in while the video loads, so the FLIP zoom
     has a picture to scale instead of a black flash. */
  video.poster = thumbUrl(item, 'sm');
  video.src = originalUrl(item);
  video.play().catch(() => {});
}

export function toggleVideo() {
  if (current?.kind !== 'video') return;
  if (video.paused) video.play().catch(() => {});
  else video.pause();
}

export function toggleMute() {
  if (current?.kind === 'video') video.muted = !video.muted;
}

function showPhoto(item) {
  stopVideo();
  video.hidden = true;
  image.hidden = false;
  image.alt = item.filename;
  const isMeasured = item.width > 0 && item.height > 0;
  image.classList.toggle('is-measured', isMeasured);
  image.style.setProperty('--width', isMeasured ? item.width : null);
  image.style.setProperty('--height', isMeasured ? item.height : null);
  setImage(thumbUrl(item, 'lg'));
}

function showCurrent() {
  current = state.items[index];
  resetZoom();
  nameLabel.textContent = current.filename;
  dateLabel.textContent = describeItemDate(current);
  downloadLink.href = downloadUrl(current);
  downloadLink.download = current.filename;
  if (current.kind === 'video') showVideo(current);
  else showPhoto(current);
  showDetails(current);
  updatePosition();
}

function updatePosition() {
  previousButton.disabled = index <= 0;
  nextButton.disabled = index >= state.items.length - 1 && !state.hasMore;
  updateCounter();
  preload([state.items[index - 1], state.items[index + 1]]);
  if (index >= state.items.length - LOAD_AHEAD_ITEMS) loadMore();
}

function updateCounter() {
  const more = state.hasMore ? '+' : '';
  const zoom = isZoomed() ? ` · ${Math.round(zoomScale() * 100)}%` : '';
  counter.textContent = `${formatCount(index + 1)} / ${formatCount(state.items.length)}${more}${zoom}`;
}

function preload(neighbours) {
  const wanted = new Map();
  for (const item of neighbours) {
    if (item?.kind !== 'photo') continue;
    const url = thumbUrl(item, 'lg');
    const picture = preloads.get(url) ?? new Image();
    if (!picture.src) picture.src = url;
    wanted.set(url, picture);
  }
  for (const [url, picture] of preloads) {
    if (!wanted.has(url)) picture.removeAttribute('src');
  }
  preloads = wanted;
}

export async function stepLightbox(delta) {
  if (!isOpen) return;
  if (index + delta >= state.items.length) await loadMore();
  if (!isOpen || !state.items[index + delta]) return;
  index += delta;
  showCurrent();
}

export function syncLightbox() {
  if (!isOpen) return;
  const position = state.items.findIndex((item) => item.id === current.id);
  if (position < 0) {
    closeLightbox();
    return;
  }
  index = position;
  const latest = state.items[index];
  if (latest.mtime_ns === current.mtime_ns && latest.size_bytes === current.size_bytes) {
    updatePosition();
  } else {
    showCurrent();
  }
}

function onZoomChange() {
  updateCounter();
  /* Zooming in on a photo is a request for detail: swap the cached 1600px
     preview for the original file. */
  if (!isZoomed() || current.kind !== 'photo') return;
  const url = originalUrl(current);
  if (!withoutOriginal.has(url)) setImage(url);
}

function onTouchEnd(event) {
  const start = touch;
  touch = null;
  if (!start) return;
  const { clientX, clientY } = event.changedTouches[0];
  const dx = clientX - start.x;
  const dy = clientY - start.y;
  const isSwipe = Date.now() - start.time <= 800 && Math.abs(dx) >= 48 && Math.abs(dx) >= Math.abs(dy) * 1.35;
  if (isSwipe) stepLightbox(dx < 0 ? 1 : -1);
}

function bindSwipe() {
  stage.addEventListener('touchstart', ({ touches }) => {
    const viewportZoomed = (window.visualViewport?.scale ?? 1) > 1.01;
    touch = touches.length === 1 && !isZoomed() && !viewportZoomed
      ? { x: touches[0].clientX, y: touches[0].clientY, time: Date.now() }
      : null;
  }, { passive: true });
  stage.addEventListener('touchend', onTouchEnd, { passive: true });
  stage.addEventListener('touchcancel', () => { touch = null; }, { passive: true });
}

export function initLightbox() {
  closeButton.addEventListener('click', closeLightbox);
  previousButton.addEventListener('click', () => stepLightbox(-1));
  nextButton.addEventListener('click', () => stepLightbox(1));
  stage.addEventListener('click', (event) => {
    if (event.target === stage && !endedPanJustNow()) closeLightbox();
  });
  image.addEventListener('load', hideSpinner);
  image.addEventListener('error', () => {
    hideSpinner();
    if (!isOpen) return;
    if (imageUrl === originalUrl(current)) {
      withoutOriginal.add(imageUrl);
      setImage(thumbUrl(current, 'lg'));
    } else {
      showToast('Could not load photo');
    }
  });
  video.addEventListener('error', () => {
    if (isOpen && video.hasAttribute('src')) {
      showToast('This video cannot be played here. Download it to open it in your video player.');
    }
  });
  initZoom({ onChange: onZoomChange, widthOfPhoto: () => Number(current?.width) || 0 });
  bindSwipe();
}
