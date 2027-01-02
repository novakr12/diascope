import test from 'node:test';
import assert from 'node:assert/strict';
import {
  anchorAt, buildTimeline, extendTimeline, offsetOfAnchor, placeRow,
  rowsBetween, survivingIndex
} from '../../../web/js/layout.js';

process.env.TZ = 'Asia/Tokyo';

const NOON = Date.UTC(2026, 2, 20, 12) / 1000;
const METRICS = {
  width: 1000,
  gutter: 4,
  firstMonthGap: 12,
  monthGap: 26,
  monthTitle: 32,
  dayGap: 16,
  dayHead: 34
};
const SHAPES = [[4, 3], [3, 4], [16, 9], [1, 1], [4, 3]];

function photo(id, { width = 4000, height = 3000, taken_at = NOON } = {}) {
  return { id, width, height, taken_at };
}

function library(count, spacingSeconds) {
  const items = [];
  for (let index = 0; index < count; index += 1) {
    const [width, height] = SHAPES[index % SHAPES.length];
    items.push(photo(`p${index}`, { width, height, taken_at: NOON - index * spacingSeconds }));
  }
  return items;
}

function noonOf(year, month, day) {
  return Date.UTC(year, month, day, 12) / 1000;
}

function idsOf(items, row) {
  return items.slice(row.start, row.end).map((item) => item.id);
}

function shapeOf({ rows }) {
  return rows.map((row) => ({
    start: row.start,
    end: row.end,
    top: row.top,
    height: row.height,
    day: row.day.key
  }));
}

test('rows of a day are flush to the edge', () => {
  const timeline = buildTimeline(library(60, 60), METRICS);
  const lastOfDay = new Map();
  for (const row of timeline.rows) lastOfDay.set(row.day, row);
  for (const row of timeline.rows) {
    const cells = placeRow(timeline, row);
    const last = cells[cells.length - 1];
    assert.ok(last.left + last.width <= 1000.1);
    if (lastOfDay.get(row.day) === row) continue;
    assert.ok(Math.abs(last.left + last.width - 1000) <= 0.1);
  }
});

test('cells of a row do not overlap', () => {
  const timeline = buildTimeline(library(60, 60), METRICS);
  let pairs = 0;
  for (const row of timeline.rows) {
    const cells = placeRow(timeline, row);
    for (let index = 1; index < cells.length; index += 1) {
      assert.ok(cells[index].left >= cells[index - 1].left + cells[index - 1].width);
      pairs += 1;
    }
  }
  assert.ok(pairs > 0);
});

test('extreme shapes stay finite and positive', () => {
  const items = [
    photo('tall', { width: 1, height: 10000 }),
    photo('wide', { width: 10000, height: 1 }),
    photo('zero', { width: 0, height: 0 })
  ];
  const timeline = buildTimeline(items, METRICS);
  assert.ok(timeline.rows.length > 0);
  for (const row of timeline.rows) {
    assert.ok(Number.isFinite(row.height) && row.height > 0);
    for (const cell of placeRow(timeline, row)) {
      assert.ok(Number.isFinite(cell.width) && cell.width > 0);
    }
  }
});

test('a lone photo is capped', () => {
  const timeline = buildTimeline([photo('solo')], METRICS);
  assert.equal(timeline.rows.length, 1);
  assert.ok(timeline.rows[0].height <= (1000 / 5.6) * 1.55 + 0.01);
});

test('an empty library has no rows', () => {
  const timeline = buildTimeline([], METRICS);
  assert.deepEqual(timeline.rows, []);
  assert.deepEqual(timeline.days, []);
  assert.equal(timeline.height, 0);
});

test('days and months stack without overlap', () => {
  const items = [
    photo('p0', { taken_at: noonOf(2026, 1, 3) + 60 }),
    photo('p1', { taken_at: noonOf(2026, 1, 3) }),
    photo('p2', { taken_at: noonOf(2026, 1, 1) + 30 }),
    photo('p3', { taken_at: noonOf(2026, 1, 1) }),
    photo('p4', { taken_at: noonOf(2026, 0, 20) }),
    photo('p5', { taken_at: noonOf(2026, 0, 11) }),
    photo('p6', { taken_at: noonOf(2026, 0, 2) })
  ];
  const timeline = buildTimeline(items, METRICS);
  for (let index = 1; index < timeline.rows.length; index += 1) {
    const previous = timeline.rows[index - 1];
    assert.ok(timeline.rows[index].top >= previous.top + previous.height);
  }
  const seen = new Array(items.length).fill(0);
  for (const row of timeline.rows) {
    for (let index = row.start; index < row.end; index += 1) seen[index] += 1;
  }
  assert.deepEqual(seen, new Array(items.length).fill(1));
  assert.equal(timeline.days.length, 5);
  const months = new Set();
  for (const day of timeline.days) {
    const month = day.key.slice(0, 7);
    assert.equal(day.titled, !months.has(month));
    months.add(month);
  }
  assert.equal(months.size, 2);
});

test('paged extension matches a single build', () => {
  const items = library(500, 7200);
  const full = buildTimeline(items, METRICS);
  const growing = items.slice(0, 37);
  const timeline = buildTimeline(growing, METRICS);
  while (growing.length < items.length) {
    const earlier = timeline.rows.slice(0, -1);
    for (const item of items.slice(growing.length, growing.length + 37)) growing.push(item);
    extendTimeline(timeline);
    assert.ok(timeline.rows.length >= earlier.length);
    for (let index = 0; index < earlier.length; index += 1) {
      assert.equal(timeline.rows[index], earlier[index]);
    }
  }
  assert.deepEqual(shapeOf(timeline), shapeOf(full));
  assert.equal(timeline.height, full.height);
});

test('rowsBetween matches a brute force filter', () => {
  const timeline = buildTimeline(library(120, 900), METRICS);
  for (let from = -500; from <= timeline.height; from += 137) {
    const to = from + 800;
    const expected = timeline.rows.filter((row) => row.top + row.height > from && row.top < to);
    const window = rowsBetween(timeline, from, to);
    assert.deepEqual(timeline.rows.slice(window.start, window.end), expected);
  }
});

test('anchorAt is null at the very top', () => {
  const timeline = buildTimeline(library(60, 60), METRICS);
  assert.equal(anchorAt(timeline, 0), null);
});

test('prepended photos keep anchored rows intact', () => {
  const items = library(200, 60);
  const old = buildTimeline(items, METRICS);
  const target = old.rows[10];
  const offset = target.top + target.height / 2;
  const anchor = anchorAt(old, offset);
  assert.equal(anchor.rowIndex, 10);
  for (const count of [1, 2, 3, 7]) {
    const fresh = [];
    for (let index = 0; index < count; index += 1) {
      fresh.push(photo(`new${count}-${index}`, { taken_at: NOON + (count - index) * 60 }));
    }
    const nextItems = fresh.concat(items);
    const next = buildTimeline(nextItems, METRICS, items[anchor.itemIndex].id);
    const index = survivingIndex(items, anchor.itemIndex, nextItems);
    const byFirstItem = new Map();
    for (const row of next.rows) byFirstItem.set(nextItems[row.start].id, row);
    let shift = null;
    for (let position = anchor.rowIndex; position < old.rows.length; position += 1) {
      const oldRow = old.rows[position];
      const match = byFirstItem.get(items[oldRow.start].id);
      assert.ok(match);
      assert.deepEqual(idsOf(nextItems, match), idsOf(items, oldRow));
      assert.equal(match.height, oldRow.height);
      const delta = match.top - oldRow.top;
      if (shift === null) shift = delta;
      else assert.ok(Math.abs(delta - shift) < 0.001);
    }
    assert.ok(shift !== null);
    assert.ok(Math.abs(offsetOfAnchor(next, anchor, index) - offset - shift) < 0.001);
  }
});

test('survivingIndex skips deleted and retimed items', () => {
  const oldItems = [
    { id: 'a', taken_at: 1 },
    { id: 'b', taken_at: 2 },
    { id: 'c', taken_at: 3 }
  ];
  assert.equal(survivingIndex(oldItems, 0, [
    { id: 'x', taken_at: 9 }, { id: 'a', taken_at: 1 }, { id: 'c', taken_at: 3 }
  ]), 1);
  assert.equal(survivingIndex(oldItems, 1, [
    { id: 'x', taken_at: 9 }, { id: 'a', taken_at: 1 }
  ]), 1);
  assert.equal(survivingIndex(oldItems, 0, [
    { id: 'b', taken_at: 9 }, { id: 'c', taken_at: 3 }
  ]), 1);
});

test('items without a date share an undated day', () => {
  const timeline = buildTimeline([photo('a', { taken_at: 0 }), photo('b', { taken_at: 0 })], METRICS);
  assert.equal(timeline.days.length, 1);
  assert.equal(timeline.days[0].key, 'undated');
});

test('photos from before 1970 keep their days', () => {
  const items = [1, 0, -1, -86400, -86401].map((taken_at, index) => photo(`p${index}`, { taken_at }));
  const { days } = buildTimeline(items, METRICS);
  assert.deepEqual(days.map(({ key, start, end }) => [key, start, end]), [
    ['1970-01-01', 0, 1], ['undated', 1, 2], ['1969-12-31', 2, 4], ['1969-12-30', 4, 5]
  ]);
});

test('days end at midnight of the stored date in every time zone', () => {
  const midnight = Date.UTC(2026, 2, 20) / 1000;
  const items = [photo('late', { taken_at: midnight + 86399 }), photo('early', { taken_at: midnight }),
    photo('eve', { taken_at: midnight - 1 })];
  const { days } = buildTimeline(items, METRICS);
  assert.deepEqual(days.map(({ key, start, end }) => [key, start, end]), [
    ['2026-03-20', 0, 2], ['2026-03-19', 2, 3]
  ]);
});
