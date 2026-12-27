const RECREATE_MS = 4000;

export function connectEvents(handlers) {
  let source = null;
  let timer = 0;
  let wasDropped = false;

  function connect() {
    clearTimeout(timer);
    source?.close();
    if (document.hidden) {
      wasDropped = true;
      return;
    }
    source = new EventSource('/api/events');
    source.addEventListener('open', () => {
      if (wasDropped) handlers.onReconnect();
      wasDropped = false;
    });
    source.addEventListener('scan', (event) => handlers.onScan(JSON.parse(event.data)));
    source.addEventListener('updated', (event) => handlers.onUpdated(JSON.parse(event.data)));
    source.addEventListener('error', () => {
      wasDropped = true;
      /* The browser retries on its own unless the stream was closed for good. */
      if (source.readyState === EventSource.CLOSED) timer = setTimeout(connect, RECREATE_MS);
    });
  }

  document.addEventListener('visibilitychange', connect);
  connect();
}
