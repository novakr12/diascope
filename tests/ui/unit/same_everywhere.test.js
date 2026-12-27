import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import {
  cameraName, dayLabelOf, describeFullDate, describeItemDate, formatBytes, formatCount,
  formatDuration, formatResolution, monthLabelOf
} from '../../../web/js/format.js';
import { buildFolderTree } from '../../../web/js/folders.js';
import { buildTimeline } from '../../../web/js/layout.js';

const CASES = JSON.parse(readFileSync(new URL('../../same_everywhere.json', import.meta.url)));
const NOON = Date.UTC(2026, 2, 20, 12) / 1000;
const METRICS = {
  gutter: 4,
  firstMonthGap: 12,
  monthGap: 26,
  monthTitle: 32,
  dayGap: 16,
  dayHead: 34
};

function rowShapeOf(tree) {
  const rows = [];
  const walk = (node, depth) => {
    rows.push([depth, node.path ?? '', node.count]);
    if (depth < 2) for (const child of node.children) walk(child, depth + 1);
  };
  walk(tree, 0);
  return rows;
}

function photosOf({ photos, size }) {
  const items = [];
  for (let index = 0; index < photos; index += 1) {
    items.push({ id: `p${index}`, width: size[0], height: size[1], taken_at: NOON });
  }
  return items;
}

test('dates are the same in every app', () => {
  for (const [taken_at, month, day, title, full] of CASES.dates) {
    const item = { taken_at };
    assert.equal(monthLabelOf(item), month);
    assert.equal(dayLabelOf(item), day);
    assert.equal(describeItemDate(item), title);
    assert.equal(describeFullDate(item), full);
  }
});

test('sizes are the same in every app', () => {
  for (const [bytes, text] of CASES.sizes) assert.equal(formatBytes(bytes), text);
});

test('durations are the same in every app', () => {
  for (const [ms, text] of CASES.durations) assert.equal(formatDuration(ms), text);
});

test('counts are the same in every app', () => {
  for (const [number, text] of CASES.counts) assert.equal(formatCount(number), text);
});

test('resolutions are the same in every app', () => {
  for (const [width, height, text] of CASES.resolutions) {
    assert.equal(formatResolution(width, height), text);
  }
});

test('cameras are the same in every app', () => {
  for (const [make, model, text] of CASES.cameras) {
    assert.equal(cameraName({ camera_make: make, camera_model: model }), text);
  }
});

test('folders are the same in every app', () => {
  for (const { in: entries, rows } of CASES.folders) {
    const folders = entries.map(([path, count]) => ({ path, name: path, count }));
    const total = entries.find(([path]) => path === '')?.[1] ?? 0;
    assert.deepEqual(rowShapeOf(buildFolderTree(folders, total)), rows);
  }
});

test('rows are the same in every app', () => {
  for (const shape of CASES.rows) {
    const timeline = buildTimeline(photosOf(shape), { ...METRICS, width: shape.width });
    assert.equal(timeline.rows.length, shape.rows.length);
    for (let index = 0; index < shape.rows.length; index += 1) {
      const row = timeline.rows[index];
      const [photos, height] = shape.rows[index];
      assert.equal(row.end - row.start, photos);
      assert.ok(Math.abs(row.height - height) <= 0.02);
    }
  }
});
