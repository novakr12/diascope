import { fetchMediaPage } from './api.js';
import { clamp } from './format.js';
import { isOlder, mergeFresh } from './merge.js';
import { state } from './state.js';
import { showToast } from './toast.js';

const PAGE_LIMIT = 120;
const MAX_LIMIT = 500;

let inFlight = null;
let publish = () => {};

export function onMediaChange(listener) {
  publish = listener;
}

export function isLoading() {
  return inFlight !== null;
}

function begin({ isReload = false } = {}) {
  inFlight?.controller.abort();
  const controller = new AbortController();
  inFlight = { controller, signal: controller.signal, isReload };
  return inFlight;
}

function finish(request, change) {
  if (inFlight !== request) return;
  inFlight = null;
  state.loadingMore = false;
  publish(change);
}

export async function reload() {
  const request = begin({ isReload: true });
  const { signal } = request;
  state.loadingMore = false;
  try {
    const page = await fetchMediaPage({ filter: state.filter, limit: PAGE_LIMIT, signal });
    state.items = page.items;
    state.hasMore = page.hasMore;
    state.error = null;
    state.loadedOnce = true;
    finish(request, 'reset');
  } catch {
    if (signal.aborted) return;
    state.error = 'The server did not answer. Check that Diascope is running, then try again.';
    state.loadedOnce = true;
    showToast('Could not load media');
    finish(request, 'failed');
  }
}

export async function loadMore() {
  if (inFlight || !state.hasMore) return;
  const request = begin();
  const { signal } = request;
  state.loadingMore = true;
  publish('loading');
  try {
    const page = await fetchMediaPage({
      filter: state.filter, after: state.items.at(-1), limit: PAGE_LIMIT, signal
    });
    for (const item of page.items) state.items.push(item);
    state.hasMore = page.hasMore;
    finish(request, 'append');
  } catch {
    if (signal.aborted) return;
    showToast('Could not load more');
    finish(request, 'failed');
  }
}

export async function refresh(expected, inView) {
  if (inFlight?.isReload) return true;
  const request = begin();
  const { signal } = request;
  const old = state.items;
  const limit = clamp(old.length, PAGE_LIMIT, MAX_LIMIT);
  const fresh = [];
  let page;
  let merged;
  const hasFoundAll = () => merged.changed >= expected.changed && merged.removed >= expected.removed;
  const isDeepEnough = () => fresh.length >= old.length
    && inView.every((item) => !isOlder(item, fresh.at(-1)));
  try {
    do {
      page = await fetchMediaPage({ filter: state.filter, after: fresh.at(-1), limit, signal });
      fresh.push(...page.items);
      merged = mergeFresh(old, fresh, page.hasMore);
    } while (!merged.isComplete && !hasFoundAll() && !isDeepEnough());
  } catch {
    if (signal.aborted) return true;
    finish(request, 'failed');
    return false;
  }
  if (merged.isComplete || !hasFoundAll()) {
    state.items = fresh;
    state.hasMore = page.hasMore;
  } else {
    state.items = merged.items;
  }
  state.error = null;
  state.loadedOnce = true;
  finish(request, 'merge');
  return true;
}
