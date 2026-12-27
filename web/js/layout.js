import { clamp, dateOf } from './format.js';

export const FALLBACK_ASPECT = 4 / 3;
const MIN_ASPECT = 0.28;
const MAX_ASPECT = 5.5;

const round = (value) => Math.round(value * 100) / 100;

export function aspectOf(item) {
  const aspect = item.width / item.height;
  return Number.isFinite(aspect) && aspect > 0 ? clamp(aspect, MIN_ASPECT, MAX_ASPECT) : FALLBACK_ASPECT;
}

function targetHeightFor(width) {
  return clamp(width / 5.6, 118, 232);
}

/* Greedy justified rows: a row is filled until its projected height drops
   below the target, then every tile is sized from its own aspect ratio so
   the row is flush edge to edge. */
function justify(items, start, end, { width, gutter }, rowStartId) {
  const target = targetHeightFor(width);
  const maxHeight = Math.max(96, target * 1.55);
  const heightOf = (count, aspects) => Math.max(1, width - gutter * (count - 1)) / aspects;
  const rows = [];
  let rowStart = start;
  let aspects = 0;

  const closeRow = (rowEnd) => {
    const height = Math.min(maxHeight, heightOf(rowEnd - rowStart, aspects));
    rows.push({ start: rowStart, end: rowEnd, height: round(height) });
  };

  for (let index = start; index < end; index += 1) {
    const aspect = aspectOf(items[index]);
    const isFull = heightOf(index - rowStart + 1, aspects + aspect) < target;
    if (index > rowStart && (isFull || items[index].id === rowStartId)) {
      closeRow(index);
      rowStart = index;
      aspects = aspect;
    } else {
      aspects += aspect;
    }
  }
  closeRow(end);
  return rows;
}

function dayKeyOf(date) {
  return date?.toISOString().slice(0, 10) ?? 'undated';
}

function monthOf(day) {
  return day.key.slice(0, 7);
}

function openDay({ days, items, height, metrics }, start) {
  const date = dateOf(items[start]);
  const midnight = date && Date.UTC(date.getUTCFullYear(), date.getUTCMonth(), date.getUTCDate()) / 1000;
  const previous = days.at(-1);
  const day = {
    key: dayKeyOf(date),
    since: date ? Math.max(1, midnight) : -Infinity,
    start,
    end: start,
    titled: false,
    top: height,
    height: 0
  };
  day.titled = !previous || monthOf(previous) !== monthOf(day);
  if (!previous) day.top += metrics.firstMonthGap;
  else day.top += day.titled ? metrics.monthGap : metrics.dayGap;
  days.push(day);
  return day;
}

function fillDay({ rows, items, metrics }, day, end, rowStartId) {
  const reflowed = rows.at(-1)?.day === day ? rows.pop() : null;
  const headHeight = metrics.dayHead + (day.titled ? metrics.monthTitle : 0);
  let top = reflowed ? reflowed.top : day.top + headHeight;
  for (const row of justify(items, reflowed ? reflowed.start : day.start, end, metrics, rowStartId)) {
    rows.push({ ...row, day, top });
    day.height = top + row.height - day.top;
    top += row.height + metrics.gutter;
  }
  day.end = end;
}

export function extendTimeline(timeline, rowStartId) {
  const { items, days } = timeline;
  let index = days.at(-1)?.end ?? 0;
  while (index < items.length) {
    const last = days.at(-1);
    const day = last && items[index].taken_at >= last.since ? last : openDay(timeline, index);
    let end = index + 1;
    while (end < items.length && items[end].taken_at >= day.since) end += 1;
    fillDay(timeline, day, end, rowStartId);
    timeline.height = day.top + day.height;
    index = end;
  }
}

export function buildTimeline(items, metrics, rowStartId) {
  const timeline = { items, metrics, days: [], rows: [], height: 0 };
  extendTimeline(timeline, rowStartId);
  return timeline;
}

export function placeRow({ items, metrics }, row) {
  const cells = [];
  let left = 0;
  for (let index = row.start; index < row.end; index += 1) {
    const width = Math.max(1, round(row.height * aspectOf(items[index])));
    cells.push({ item: items[index], left: round(left), width });
    left += width + metrics.gutter;
  }
  return cells;
}

function firstWhere(list, matches) {
  let low = 0;
  let high = list.length;
  while (low < high) {
    const middle = (low + high) >> 1;
    if (matches(list[middle])) high = middle;
    else low = middle + 1;
  }
  return low;
}

export function rowsBetween({ rows }, from, to) {
  return {
    start: firstWhere(rows, (row) => row.top + row.height > from),
    end: firstWhere(rows, (row) => row.top >= to)
  };
}

export function rowIndexOf({ rows }, itemIndex) {
  return firstWhere(rows, (row) => row.end > itemIndex);
}

export function anchorAt(timeline, offset) {
  const rowIndex = firstWhere(timeline.rows, (row) => row.top + row.height > offset);
  const row = timeline.rows[rowIndex];
  if (!row || (rowIndex === 0 && row.top >= offset)) return null;
  return { rowIndex, itemIndex: row.start, hidden: offset - row.top, height: row.height };
}

export function offsetOfAnchor(timeline, anchor, itemIndex) {
  const row = timeline.rows[rowIndexOf(timeline, itemIndex)];
  const scale = anchor.hidden > 0 ? row.height / anchor.height : 1;
  return row.top + anchor.hidden * scale;
}

export function survivingIndex(oldItems, oldIndex, newItems) {
  const positions = new Map(newItems.map((item, index) => [item.id, index]));
  for (let index = oldIndex; index < oldItems.length; index += 1) {
    const found = positions.get(oldItems[index].id);
    if (newItems[found]?.taken_at === oldItems[index].taken_at) return found;
  }
  return newItems.length - 1;
}
