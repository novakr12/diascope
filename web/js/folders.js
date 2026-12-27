import { $, el, chevronIcon } from './dom.js';
import { fetchJSON } from './api.js';
import { formatCount } from './format.js';
import { state } from './state.js';

const folderOverrides = new Map();
const renderedNodes = new Map();
let selectHandler = () => {};

export function buildFolderTree(folders, total) {
  const byPath = new Map();
  const roots = [];
  const all = {
    key: '\u0000all', path: null, name: 'All Media', count: total, children: [], parent: null
  };
  for (const entry of folders) {
    if (!entry || typeof entry.path !== 'string' || entry.path === '') continue;
    byPath.set(entry.path, {
      key: entry.path,
      path: entry.path,
      name: entry.name || entry.path,
      count: Number(entry.count) || 0,
      children: [],
      parent: null
    });
  }
  for (const [path, node] of byPath) {
    const cut = path.lastIndexOf('/');
    const parentPath = cut > 0 ? path.slice(0, cut) : '';
    const parent = parentPath ? byPath.get(parentPath) : null;
    if (parent) {
      node.parent = parent;
      parent.children.push(node);
    } else {
      node.parent = all;
      roots.push(node);
    }
  }
  all.children = roots;
  if (all.count === 0) {
    for (const root of roots) all.count += root.count;
  }
  return all;
}

function isFolderExpanded(node, depth) {
  const override = folderOverrides.get(node.key);
  if (override !== undefined) return override;
  return depth < 2;
}

function isActiveFolder(node) {
  if (node.path === null) return state.filter.folder === null;
  return state.filter.folder === node.path;
}

function folderItem(node, depth) {
  const hasChildren = node.children.length > 0;
  const expanded = hasChildren && isFolderExpanded(node, depth);
  const active = isActiveFolder(node);
  const li = el('li', { class: 'folder-item' });
  if (hasChildren && !expanded) li.classList.add('is-collapsed');

  const toggle = el('span', { class: `folder-toggle${hasChildren ? '' : ' is-leaf'}` });
  if (hasChildren) toggle.append(chevronIcon(12));

  const row = el('button', {
    class: `folder-row${active ? ' is-active' : ''}`,
    type: 'button',
    'data-key': node.key,
    title: node.path === null ? 'Everything in the library' : node.path
  }, [
    toggle,
    el('span', { class: 'folder-name', text: node.name }),
    el('span', { class: 'folder-count', text: formatCount(node.count) })
  ]);
  if (active) row.setAttribute('aria-current', 'true');
  renderedNodes.set(node.key, { node, depth });

  li.append(row);
  if (expanded) {
    const childList = el('ul', { class: 'folder-children' });
    for (const child of node.children) childList.append(folderItem(child, depth + 1));
    li.append(childList);
  }
  return li;
}

function focusedRowKey(container) {
  const active = document.activeElement;
  if (!active || !active.classList.contains('folder-row')) return null;
  if (!container.contains(active)) return null;
  return active.dataset.key ?? null;
}

function focusRow(container, key) {
  for (const row of container.querySelectorAll('.folder-row')) {
    if (row.dataset.key === key) {
      row.focus({ preventScroll: true });
      return;
    }
  }
}

export function renderFolderTree() {
  const container = $('folder-tree');
  const focusedKey = focusedRowKey(container);
  renderedNodes.clear();
  const total = Math.max(state.totalPhotos + state.totalVideos, 0);
  const tree = buildFolderTree(state.folders, total);
  const list = el('ul', { class: 'folder-list' }, [folderItem(tree, 0)]);
  const counts = list.querySelectorAll('.folder-count');
  container.querySelectorAll('.folder-count').forEach((count, index) => {
    count.textContent = counts[index]?.textContent;
  });
  if (container.firstChild?.isEqualNode(list)) return;
  const frag = document.createDocumentFragment();
  frag.append(list);
  if (!tree.children.length) {
    frag.append(el('p', { class: 'folder-empty', text: 'No folders indexed yet.' }));
  }
  container.replaceChildren(frag);
  if (focusedKey !== null) focusRow(container, focusedKey);
}

function expandAncestors(node) {
  let parent = node.parent;
  while (parent && parent.path !== null) {
    folderOverrides.set(parent.key, true);
    parent = parent.parent;
  }
}

function selectFolder(node) {
  if (node.children.length) folderOverrides.set(node.key, true);
  expandAncestors(node);
  selectHandler(node.path);
  renderFolderTree();
}

function onTreeClick(ev) {
  const row = ev.target.closest('.folder-row');
  if (!row) return;
  const entry = renderedNodes.get(row.dataset.key);
  if (!entry) return;
  const { node, depth } = entry;
  if (node.children.length && ev.target.closest('.folder-toggle')) {
    folderOverrides.set(node.key, !isFolderExpanded(node, depth));
    renderFolderTree();
    return;
  }
  selectFolder(node);
}

export async function loadFolders() {
  try {
    const data = await fetchJSON('/api/folders');
    state.folders = Array.isArray(data) ? data : [];
  } catch { /* keep the previous tree */ }
}

export function initFolders({ onSelect }) {
  selectHandler = onSelect;
  $('folder-tree').addEventListener('click', onTreeClick);
}
