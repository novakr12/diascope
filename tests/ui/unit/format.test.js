import test from 'node:test';
import assert from 'node:assert/strict';
import {
  dateOf, dayLabelOf, formatBytes, formatDuration, hexToRgba, monthLabelOf
} from '../../../web/js/format.js';

const MB = 1024 * 1024;
const TB = 1024 * MB * 1024;

test('formatBytes scales units', () => {
  assert.equal(formatBytes(0), '0 B');
  assert.equal(formatBytes(1023), '1023 B');
  assert.equal(formatBytes(1024), '1.0 KB');
  assert.equal(formatBytes(10 * MB), '10 MB');
  assert.equal(formatBytes(5000 * TB), '5000 TB');
});

test('formatDuration keeps hours optional', () => {
  assert.equal(formatDuration(0), '0:00');
  assert.equal(formatDuration(59600), '1:00');
  assert.equal(formatDuration(3661000), '1:01:01');
});

test('formatDuration rejects negative and NaN', () => {
  assert.equal(formatDuration(-4000), '0:00');
  assert.equal(formatDuration(NaN), '0:00');
});

test('hexToRgba expands short hex', () => {
  assert.equal(hexToRgba('#abc', 1), 'rgba(170, 187, 204, 1)');
});

test('hexToRgba reads six digit hex', () => {
  assert.equal(hexToRgba('#102030', 0.5), 'rgba(16, 32, 48, 0.5)');
});

test('hexToRgba drops the alpha pair', () => {
  assert.equal(hexToRgba('#102030ff', 1), 'rgba(16, 32, 48, 1)');
});

test('hexToRgba rejects bad input', () => {
  assert.equal(hexToRgba('nope', 1), null);
  assert.equal(hexToRgba(null, 1), null);
});

test('dateOf needs a timestamp', () => {
  assert.equal(dateOf({ taken_at: 0 }), null);
  assert.equal(dateOf({ taken_at: NaN }), null);
});

test('dates before 1970 are real dates', () => {
  assert.equal(monthLabelOf({ taken_at: -152668800 }), 'March 1965');
  assert.equal(dayLabelOf({ taken_at: -1 }), 'Wed, Dec 31');
});

test('undated items get Undated labels', () => {
  assert.equal(monthLabelOf({ taken_at: 0 }), 'Undated');
  assert.equal(dayLabelOf({ taken_at: 0 }), 'Undated');
});
