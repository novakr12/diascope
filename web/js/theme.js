import { $ } from './dom.js';

const THEME_KEY = 'diascope.theme';
const themeBtn = $('theme-btn');
const themeMeta = document.querySelector('meta[name="theme-color"]');
let current = 'dark';

function applyTheme(theme) {
  current = theme === 'light' ? 'light' : 'dark';
  document.documentElement.dataset.theme = current;
  themeMeta.setAttribute('content', current === 'light' ? '#fbfbfa' : '#0e0e10');
  themeBtn.setAttribute('aria-label',
    current === 'light' ? 'Switch to dark theme' : 'Switch to light theme');
}

function toggleTheme() {
  const next = current === 'dark' ? 'light' : 'dark';
  applyTheme(next);
  try {
    window.localStorage.setItem(THEME_KEY, next);
  } catch { /* storage unavailable */ }
}

export function initTheme() {
  applyTheme(document.documentElement.dataset.theme || 'dark');
  themeBtn.addEventListener('click', toggleTheme);
}
