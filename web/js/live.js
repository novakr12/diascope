const FIRST_DELAY_MS = 100;
const MIN_INTERVAL_MS = 2000;
const RETRY_MS = 150;

export function createLiveUpdates({ refresh, isBusy }) {
  let pending = null;
  let timer = 0;
  let running = false;
  let nextStart = 0;

  function add({ changed, removed }) {
    pending = {
      changed: (pending?.changed ?? 0) + changed,
      removed: (pending?.removed ?? 0) + removed
    };
  }

  function schedule(delay) {
    if (timer || running || !pending) return;
    timer = setTimeout(run, Math.max(delay, nextStart - Date.now()));
  }

  async function run() {
    timer = 0;
    if (isBusy()) {
      schedule(RETRY_MS);
      return;
    }
    const batch = pending;
    const started = Date.now();
    pending = null;
    running = true;
    const succeeded = await refresh(batch);
    running = false;
    nextStart = started + Math.max(MIN_INTERVAL_MS, (Date.now() - started) * 5);
    const hasNews = pending !== null;
    if (!succeeded) add(batch);
    if (hasNews) schedule(0);
  }

  return {
    note(changes) {
      add(changes);
      schedule(FIRST_DELAY_MS);
    }
  };
}
