import test from 'node:test';
import assert from 'node:assert/strict';
import { buildFolderTree } from '../../../web/js/folders.js';

test('children nest under their parent', () => {
  const tree = buildFolderTree([
    { path: 'a', name: 'A', count: 2 },
    { path: 'a/b', name: 'B', count: 1 },
    { path: 'a/b/c', name: 'C', count: 0 }
  ], 5);
  assert.equal(tree.children.length, 1);
  const a = tree.children[0];
  assert.equal(a.path, 'a');
  assert.equal(a.parent, tree);
  assert.equal(a.children.length, 1);
  const b = a.children[0];
  assert.equal(b.path, 'a/b');
  assert.equal(b.parent, a);
  assert.equal(b.children[0].path, 'a/b/c');
  assert.equal(tree.count, 5);
});

test('orphans fall back to the root', () => {
  const tree = buildFolderTree([
    { path: 'x/y/z', name: 'Z', count: 4 },
    { path: 'plain', name: 'Plain', count: 1 }
  ], 9);
  assert.deepEqual(tree.children.map((node) => node.path), ['x/y/z', 'plain']);
  for (const node of tree.children) assert.equal(node.parent, tree);
});

test('the empty path entry is skipped', () => {
  const tree = buildFolderTree([
    { path: '', name: 'Empty', count: 8 },
    { path: 'a', name: 'A', count: 2 }
  ], 10);
  assert.equal(tree.children.length, 1);
  assert.equal(tree.children[0].path, 'a');
  assert.equal(tree.count, 10);
});

test('the root is named All Media', () => {
  const tree = buildFolderTree([{ path: 'a', name: 'A', count: 2 }], 0);
  assert.equal(tree.name, 'All Media');
  assert.equal(tree.path, null);
  assert.equal(tree.parent, null);
});

test('a zero total sums the direct children', () => {
  const tree = buildFolderTree([
    { path: 'a', name: 'A', count: 2 },
    { path: 'a/b', name: 'B', count: 10 },
    { path: 'c', name: 'C', count: 3 }
  ], 0);
  assert.equal(tree.count, 5);
  assert.equal(tree.children.length, 2);
});

test('no folders leaves the root empty', () => {
  const tree = buildFolderTree([], 0);
  assert.deepEqual(tree.children, []);
  assert.equal(tree.count, 0);
});
