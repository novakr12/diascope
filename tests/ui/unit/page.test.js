import test from 'node:test';
import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';

test('the page lists every script, so that they load at once', () => {
  const web = new URL('../../../web/', import.meta.url);
  const page = readFileSync(new URL('index.html', web), 'utf8');
  const listed = [...page.matchAll(/(?:rel="modulepreload" href|type="module" src)="js\/([^"]+)"/g)];
  assert.deepEqual(listed.map(([, file]) => file).sort(), readdirSync(new URL('js/', web)).sort());
});
