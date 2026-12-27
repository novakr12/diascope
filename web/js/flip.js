import { $ } from './dom.js';
import { clamp } from './format.js';
import { FALLBACK_ASPECT } from './layout.js';

const FALLBACK = 'translate3d(0, 0, 0) scale(0.92)';
const VIDEO_MAX_WIDTH = 1400;
const OPEN_MS = 320;

const stage = $('lb-stage');
let openTimer = 0;

export function prefersReducedMotion() {
  return window.matchMedia('(prefers-reduced-motion: reduce)').matches;
}

/* Drop every trace of the FLIP animation: an inline transform or a
   lingering `will-change` on the stage would fight the media zoom
   transform and keep the stage on its own layer. */
export function clearStageAnimation() {
  clearTimeout(openTimer);
  stage.classList.remove('is-animating', 'is-closing');
  stage.style.transform = '';
}

function isOnScreen(rect) {
  return rect.width > 4 && rect.height > 4 && rect.bottom > 0 && rect.right > 0
    && rect.top < window.innerHeight && rect.left < window.innerWidth;
}

function containedSize(item, tileRect, stageRect) {
  /* Mirrors the CSS fit: `.lb-media` is contained, and video is capped. */
  const maxWidth = item.kind === 'video' ? Math.min(stageRect.width, VIDEO_MAX_WIDTH) : stageRect.width;
  const aspect = item.width / item.height || tileRect.width / tileRect.height || FALLBACK_ASPECT;
  const width = Math.min(maxWidth, stageRect.height * aspect);
  return { width, height: width / aspect };
}

function transformOnto(tile, item) {
  const rect = tile?.getBoundingClientRect();
  if (!rect || !isOnScreen(rect)) return FALLBACK;
  const stageRect = stage.getBoundingClientRect();
  const media = containedSize(item, rect, stageRect);
  const dx = (rect.left + rect.width / 2) - (stageRect.left + stageRect.width / 2);
  const dy = (rect.top + rect.height / 2) - (stageRect.top + stageRect.height / 2);
  const scale = clamp(Math.min(rect.width / media.width, rect.height / media.height), 0.1, 1);
  return `translate3d(${dx.toFixed(1)}px, ${dy.toFixed(1)}px, 0) scale(${scale.toFixed(4)})`;
}

/* Reading a layout property makes the browser commit the current transform,
   so the next change transitions away from it. */
function commitTransform() {
  void stage.offsetWidth;
}

export function animateOpen(tile, item, onStart) {
  stage.style.transform = transformOnto(tile, item);
  commitTransform();
  requestAnimationFrame(() => {
    if (!onStart()) return;
    stage.classList.add('is-animating');
    stage.style.transform = 'none';
  });
  openTimer = setTimeout(clearStageAnimation, OPEN_MS);
}

export function animateClose(tile, item) {
  commitTransform();
  stage.classList.add('is-closing');
  stage.style.transform = transformOnto(tile, item);
}
