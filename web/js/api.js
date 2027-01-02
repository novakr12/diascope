export async function fetchJSON(path, { params = {}, method, signal } = {}) {
  const url = new URL(path, window.location.origin);
  for (const [key, value] of Object.entries(params)) {
    if (value !== '' && value != null) url.searchParams.set(key, String(value));
  }
  const response = await fetch(url, {
    method,
    headers: { Accept: 'application/json' },
    signal,
    cache: 'no-store'
  });
  if (response.status === 401) window.location.reload();
  if (!response.ok) throw new Error(`HTTP ${response.status}`);
  const data = await response.json();
  signal?.throwIfAborted();
  return data;
}

export async function fetchMediaPage({ filter, after, limit, signal }) {
  const page = await fetchJSON('/api/media', {
    signal,
    params: {
      limit,
      folder: filter.folder,
      q: filter.q,
      kind: filter.kind,
      before_taken: after?.taken_at,
      before_id: after?.id
    }
  });
  return { items: page.items, hasMore: page.has_more && page.items.length > 0 };
}

export function thumbUrl(item, size) {
  return `/api/thumb/${encodeURIComponent(item.id)}?size=${size}&v=${item.mtime_ns}-${item.size_bytes}`;
}

export function originalUrl(item) {
  return `/api/original/${encodeURIComponent(item.id)}?v=${item.mtime_ns}-${item.size_bytes}`;
}

export function downloadUrl(item) {
  return `/api/original/${encodeURIComponent(item.id)}?download=1`;
}
