import { $ } from './dom.js';

const sidebarToggle = $('sidebar-toggle');
const sidebarClose = $('sidebar-close');
const scrim = $('scrim');

export function isNarrow() {
  return window.matchMedia('(max-width: 960px)').matches;
}

function openDrawer() {
  scrim.hidden = false;
  requestAnimationFrame(() => {
    document.body.classList.add('nav-open');
  });
  sidebarToggle.setAttribute('aria-expanded', 'true');
}

export function closeDrawer() {
  if (!document.body.classList.contains('nav-open')) {
    scrim.hidden = true;
    return;
  }
  document.body.classList.remove('nav-open');
  syncSidebarAria();
  window.setTimeout(() => {
    if (!document.body.classList.contains('nav-open')) scrim.hidden = true;
  }, 240);
}

function syncSidebarAria() {
  const open = isNarrow()
    ? document.body.classList.contains('nav-open')
    : !document.body.classList.contains('nav-collapsed');
  sidebarToggle.setAttribute('aria-expanded', open ? 'true' : 'false');
}

function toggleSidebar() {
  if (isNarrow()) {
    if (document.body.classList.contains('nav-open')) closeDrawer();
    else openDrawer();
    return;
  }
  const collapsed = document.body.classList.toggle('nav-collapsed');
  sidebarToggle.setAttribute('aria-expanded', collapsed ? 'false' : 'true');
}

export function initSidebar() {
  sidebarToggle.addEventListener('click', toggleSidebar);
  sidebarClose.addEventListener('click', closeDrawer);
  scrim.addEventListener('click', closeDrawer);
}
