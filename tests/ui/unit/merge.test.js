import test from 'node:test';
import assert from 'node:assert/strict';
import { mergeFresh } from '../../../web/js/merge.js';

function item(id, taken_at, mtime_ns = 1) {
  return { id, taken_at, mtime_ns };
}

function sortItems(list) {
  return list.slice().sort((left, right) => {
    if (left.taken_at !== right.taken_at) return right.taken_at - left.taken_at;
    return left.id < right.id ? 1 : left.id > right.id ? -1 : 0;
  });
}

function pairs(list) {
  return list.map((entry) => [entry.id, entry.mtime_ns]);
}

test('a new photo at the top keeps the old tail', () => {
  const old = [item('b', 100), item('a', 50)];
  const result = mergeFresh(old, [item('c', 200)], true);
  assert.deepEqual(result.items.map((entry) => entry.id), ['c', 'b', 'a']);
  assert.equal(result.changed, 1);
  assert.equal(result.removed, 0);
  assert.equal(result.isComplete, false);
});

test('a deletion inside the covered range is counted', () => {
  const old = [item('a', 300), item('b', 200), item('c', 100), item('d', 50)];
  const result = mergeFresh(old, [item('a', 300), item('c', 100)], true);
  assert.deepEqual(result.items.map((entry) => entry.id), ['a', 'c', 'd']);
  assert.equal(result.removed, 1);
  assert.equal(result.changed, 0);
  assert.equal(result.isComplete, false);
});

test('an edited photo replaces the old copy', () => {
  const old = [item('a', 300), item('b', 200)];
  const result = mergeFresh(old, [item('a', 300, 2), item('b', 200)], false);
  assert.equal(result.changed, 1);
  assert.equal(result.removed, 0);
  assert.equal(result.isComplete, true);
  assert.equal(result.items[0].mtime_ns, 2);
});

test('a photo moved into the fresh range appears once', () => {
  const old = [item('b', 200), item('c', 100), item('d', 50)];
  const result = mergeFresh(old, [item('d', 400), item('b', 200)], true);
  assert.deepEqual(result.items.map((entry) => entry.id), ['d', 'b', 'c']);
  assert.equal(result.items.filter((entry) => entry.id === 'd').length, 1);
  assert.equal(result.removed, 0);
  assert.equal(result.isComplete, false);
});

test('equal timestamps are cut by id', () => {
  const old = [item('c', 100), item('b', 100), item('a', 100)];
  const result = mergeFresh(old, [item('c', 100), item('b', 100)], true);
  assert.deepEqual(result.items.map((entry) => entry.id), ['c', 'b', 'a']);
  assert.equal(result.isComplete, false);
  const newer = mergeFresh([item('c', 100), item('b', 100)], [item('d', 100)], true);
  assert.deepEqual(newer.items.map((entry) => entry.id), ['d', 'c', 'b']);
});

test('hasMore false drops the uncovered tail', () => {
  const old = [item('a', 300), item('b', 200), item('c', 100)];
  const result = mergeFresh(old, [item('b', 200), item('c', 100)], false);
  assert.deepEqual(result.items.map((entry) => entry.id), ['b', 'c']);
  assert.equal(result.removed, 1);
  assert.equal(result.changed, 0);
  assert.equal(result.isComplete, true);
});

test('an empty old list is filled by fresh', () => {
  const result = mergeFresh([], [item('a', 100)], true);
  assert.deepEqual(result.items.map((entry) => entry.id), ['a']);
  assert.equal(result.changed, 1);
  assert.equal(result.removed, 0);
  assert.equal(result.isComplete, true);
});

test('random edits merge page by page', () => {
  let seed = 7;
  const rand = () => {
    seed = (seed * 48271) % 2147483647;
    return seed / 2147483647;
  };
  const pick = (limit) => Math.floor(rand() * limit);
  let counter = 0;
  let list = sortItems([item('base1', 500), item('base2', 400), item('base3', 300)]);
  for (let round = 0; round < 200; round += 1) {
    let fresh = list.filter(() => rand() > 0.15);
    fresh = fresh.map((entry) => (rand() < 0.2 ? { ...entry, mtime_ns: entry.mtime_ns + 1 } : entry));
    const adds = pick(4);
    for (let index = 0; index < adds; index += 1) {
      fresh.push(item(`g${counter}`, 100 + pick(500)));
      counter += 1;
    }
    fresh = sortItems(fresh);
    let merged;
    let size = 0;
    do {
      size += 7;
      const prefix = fresh.slice(0, size);
      merged = mergeFresh(list, prefix, prefix.length < fresh.length);
      assert.equal(new Set(merged.items.map((entry) => entry.id)).size, merged.items.length);
    } while (!merged.isComplete);
    const tail = list.at(-1);
    const isLoaded = (entry) => entry.taken_at > tail.taken_at
      || (entry.taken_at === tail.taken_at && entry.id >= tail.id);
    assert.ok(merged.items.length >= fresh.filter(isLoaded).length);
    assert.deepEqual(pairs(merged.items), pairs(fresh.slice(0, merged.items.length)));
    if (merged.items.length) list = merged.items;
  }
});
