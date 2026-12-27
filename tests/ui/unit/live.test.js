import test from 'node:test';
import assert from 'node:assert/strict';
import { createLiveUpdates } from '../../../web/js/live.js';

function setup(t) {
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'] });
  const flags = { busy: false };
  const calls = [];
  const refresh = (batch) => new Promise((resolve) => {
    calls.push({ batch, finish: resolve });
  });
  const live = createLiveUpdates({
    refresh,
    isBusy: () => flags.busy
  });
  return { flags, calls, live };
}

async function flush() {
  for (let index = 0; index < 10; index += 1) await Promise.resolve();
}

test('a burst of notes becomes one refresh', async (t) => {
  const { calls, live } = setup(t);
  live.note({ changed: 1, removed: 0 });
  live.note({ changed: 2, removed: 1 });
  live.note({ changed: 0, removed: 3 });
  t.mock.timers.tick(99);
  await flush();
  assert.equal(calls.length, 0);
  t.mock.timers.tick(1);
  await flush();
  assert.equal(calls.length, 1);
  assert.deepEqual(calls[0].batch, { changed: 3, removed: 4 });
});

test('a running refresh queues one follow up', async (t) => {
  const { calls, live } = setup(t);
  live.note({ changed: 1, removed: 0 });
  t.mock.timers.tick(100);
  await flush();
  assert.equal(calls.length, 1);
  live.note({ changed: 5, removed: 2 });
  live.note({ changed: 1, removed: 1 });
  t.mock.timers.tick(50);
  await flush();
  assert.equal(calls.length, 1);
  calls[0].finish(true);
  await flush();
  t.mock.timers.tick(1949);
  await flush();
  assert.equal(calls.length, 1);
  t.mock.timers.tick(1);
  await flush();
  assert.equal(calls.length, 2);
  assert.deepEqual(calls[1].batch, { changed: 6, removed: 3 });
});

test('a slow refresh pushes the next start back', async (t) => {
  const { calls, live } = setup(t);
  live.note({ changed: 2, removed: 0 });
  t.mock.timers.tick(100);
  await flush();
  assert.equal(calls.length, 1);
  live.note({ changed: 1, removed: 0 });
  t.mock.timers.tick(1000);
  calls[0].finish(true);
  await flush();
  t.mock.timers.tick(3999);
  await flush();
  assert.equal(calls.length, 1);
  t.mock.timers.tick(1);
  await flush();
  assert.equal(calls.length, 2);
});

test('it waits while the library is busy', async (t) => {
  const { flags, calls, live } = setup(t);
  flags.busy = true;
  live.note({ changed: 4, removed: 1 });
  t.mock.timers.tick(100);
  await flush();
  assert.equal(calls.length, 0);
  t.mock.timers.tick(150);
  await flush();
  assert.equal(calls.length, 0);
  flags.busy = false;
  t.mock.timers.tick(150);
  await flush();
  assert.equal(calls.length, 1);
  assert.deepEqual(calls[0].batch, { changed: 4, removed: 1 });
});

test('a failed refresh keeps its counts for the next note', async (t) => {
  const { calls, live } = setup(t);
  live.note({ changed: 2, removed: 1 });
  t.mock.timers.tick(100);
  await flush();
  assert.equal(calls.length, 1);
  calls[0].finish(false);
  await flush();
  t.mock.timers.tick(20000);
  await flush();
  assert.equal(calls.length, 1);
  live.note({ changed: 1, removed: 0 });
  t.mock.timers.tick(100);
  await flush();
  assert.equal(calls.length, 2);
  assert.deepEqual(calls[1].batch, { changed: 3, removed: 1 });
});
