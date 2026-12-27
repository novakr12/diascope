import { $ } from './dom.js';
import { state } from './state.js';

const SEARCH_DEBOUNCE_MS = 200;

const searchBox = $('search-box');
const searchInput = $('search-input');
const searchClear = $('search-clear');
const kindFilter = $('kind-filter');
const segThumb = $('seg-thumb');

let searchTimer = 0;
let filterChanged = () => {};

function syncSearchBox() {
  const hasValue = searchInput.value.length > 0;
  searchBox.classList.toggle('has-value', hasValue);
  searchClear.hidden = !hasValue;
}

function searchSoon() {
  syncSearchBox();
  clearTimeout(searchTimer);
  searchTimer = setTimeout(() => {
    const value = searchInput.value.trim();
    if (value === state.filter.q) return;
    state.filter.q = value;
    filterChanged();
  }, SEARCH_DEBOUNCE_MS);
}

export function positionSegThumb() {
  const active = kindFilter.querySelector('.is-active');
  const { offsetLeft, offsetWidth } = active;
  segThumb.style.width = `${offsetWidth}px`;
  segThumb.style.transform = `translateX(${offsetLeft}px)`;
}

function syncKindButtons() {
  for (const button of kindFilter.querySelectorAll('.seg-btn')) {
    const isActive = button.dataset.kind === state.filter.kind;
    button.classList.toggle('is-active', isActive);
    button.setAttribute('aria-pressed', String(isActive));
  }
  positionSegThumb();
}

export function clearFilters() {
  clearTimeout(searchTimer);
  Object.assign(state.filter, { q: '', kind: '', folder: null });
  searchInput.value = '';
  syncSearchBox();
  syncKindButtons();
}

export function focusSearch() {
  searchInput.focus();
  searchInput.select();
}

export function initFilters({ onChange }) {
  filterChanged = onChange;
  searchInput.addEventListener('input', searchSoon);
  searchClear.addEventListener('click', () => {
    searchInput.value = '';
    searchInput.focus();
    searchSoon();
  });
  kindFilter.addEventListener('click', (event) => {
    const button = event.target.closest('.seg-btn');
    if (!button || button.dataset.kind === state.filter.kind) return;
    state.filter.kind = button.dataset.kind;
    syncKindButtons();
    filterChanged();
  });
  new ResizeObserver(positionSegThumb).observe(kindFilter);
}
