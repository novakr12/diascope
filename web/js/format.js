const dateFormat = (options) => new Intl.DateTimeFormat(undefined, { ...options, timeZone: 'UTC' });
const MONTH_FMT = dateFormat({ month: 'long', year: 'numeric' });
const DAY_FMT = dateFormat({ weekday: 'short', month: 'short', day: 'numeric' });
const TIME_FMT = dateFormat({ hour: 'numeric', minute: '2-digit' });
const FULL_FMT = dateFormat({
  weekday: 'long', year: 'numeric', month: 'long', day: 'numeric',
  hour: 'numeric', minute: '2-digit', second: '2-digit'
});

export function clamp(value, min, max) {
  return value < min ? min : value > max ? max : value;
}

function pad2(value) {
  return value < 10 ? `0${value}` : String(value);
}

export function formatCount(value) {
  const n = Number(value);
  if (!Number.isFinite(n)) return '0';
  return n.toLocaleString();
}

export function formatBytes(bytes) {
  const n = Number(bytes) || 0;
  if (n < 1024) return `${n} B`;
  const units = ['KB', 'MB', 'GB', 'TB'];
  let value = n / 1024;
  let index = 0;
  while (value >= 1024 && index < units.length - 1) {
    value /= 1024;
    index += 1;
  }
  const rounded = value < 10 ? value.toFixed(1) : String(Math.round(value));
  return `${rounded} ${units[index]}`;
}

export function formatDuration(ms) {
  const total = Math.max(0, Math.round((Number(ms) || 0) / 1000));
  const hours = Math.floor(total / 3600);
  const minutes = Math.floor((total % 3600) / 60);
  const seconds = total % 60;
  if (hours > 0) return `${hours}:${pad2(minutes)}:${pad2(seconds)}`;
  return `${minutes}:${pad2(seconds)}`;
}

export function hexToRgba(hex, alpha) {
  if (typeof hex !== 'string') return null;
  let value = hex.trim();
  if (value.charAt(0) === '#') value = value.slice(1);
  if (value.length === 3) {
    value = `${value[0]}${value[0]}${value[1]}${value[1]}${value[2]}${value[2]}`;
  }
  if (value.length === 8) value = value.slice(0, 6);
  if (value.length !== 6 || /[^0-9a-fA-F]/.test(value)) return null;
  const r = parseInt(value.slice(0, 2), 16);
  const g = parseInt(value.slice(2, 4), 16);
  const b = parseInt(value.slice(4, 6), 16);
  return `rgba(${r}, ${g}, ${b}, ${alpha})`;
}

export function dateOf(item) {
  const seconds = Number(item?.taken_at);
  if (!Number.isFinite(seconds) || seconds <= 0) return null;
  const date = new Date(seconds * 1000);
  return Number.isNaN(date.getTime()) ? null : date;
}

export function monthLabelOf(item) {
  const date = dateOf(item);
  return date ? MONTH_FMT.format(date) : 'Undated';
}

export function dayLabelOf(item) {
  const date = dateOf(item);
  return date ? DAY_FMT.format(date) : 'Undated';
}

export function describeItemDate(item) {
  const date = dateOf(item);
  if (!date) return 'Unknown date';
  return `${DAY_FMT.format(date)} · ${TIME_FMT.format(date)}`;
}

export function describeFullDate(item) {
  const date = dateOf(item);
  return date ? FULL_FMT.format(date) : 'Unknown';
}
