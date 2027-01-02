const dateFormat = (options) => new Intl.DateTimeFormat('en-US', { ...options, timeZone: 'UTC' });
const MONTH_FMT = dateFormat({ month: 'long', year: 'numeric' });
const DAY_FMT = dateFormat({ weekday: 'short', month: 'short', day: 'numeric' });
const FULL_FMT = dateFormat({ weekday: 'long', year: 'numeric', month: 'long', day: 'numeric' });

export function clamp(value, min, max) {
  return value < min ? min : value > max ? max : value;
}

function pad2(value) {
  return value < 10 ? `0${value}` : String(value);
}

export function formatCount(value) {
  const n = Number(value);
  if (!Number.isFinite(n)) return '0';
  return n.toLocaleString('en-US');
}

function rounded(value) {
  return value < 10 ? (Math.round(value * 10) / 10).toFixed(1) : String(Math.round(value));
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
  return `${rounded(value)} ${units[index]}`;
}

export function formatDuration(ms) {
  const total = Math.max(0, Math.round((Number(ms) || 0) / 1000));
  const hours = Math.floor(total / 3600);
  const minutes = Math.floor((total % 3600) / 60);
  const seconds = total % 60;
  if (hours > 0) return `${hours}:${pad2(minutes)}:${pad2(seconds)}`;
  return `${minutes}:${pad2(seconds)}`;
}

export function formatResolution(width, height) {
  if (!(width > 0 && height > 0)) return '';
  const megapixels = (width * height) / 1000000;
  const size = `${formatCount(width)} × ${formatCount(height)}`;
  if (megapixels < 0.1) return size;
  return `${size} · ${rounded(megapixels)} MP`;
}

export function cameraName({ camera_make: maker, camera_model: name }) {
  const make = typeof maker === 'string' ? maker.trim() : '';
  const model = typeof name === 'string' ? name.trim() : '';
  if (make && model) {
    return model.toLowerCase().startsWith(make.toLowerCase()) ? model : `${make} ${model}`;
  }
  return model || make;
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
  if (!Number.isFinite(seconds) || seconds === 0) return null;
  const date = new Date(seconds * 1000);
  return Number.isNaN(date.getTime()) ? null : date;
}

function timeOf(date) {
  return `${date.getUTCHours()}:${pad2(date.getUTCMinutes())}`;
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
  return `${DAY_FMT.format(date)}, ${date.getUTCFullYear()} · ${timeOf(date)}`;
}

export function describeFullDate(item) {
  const date = dateOf(item);
  return date ? `${FULL_FMT.format(date)} at ${timeOf(date)}:${pad2(date.getUTCSeconds())}` : 'Unknown';
}
