export function isOlder(item, than) {
  if (item.taken_at !== than.taken_at) return item.taken_at < than.taken_at;
  return item.id < than.id;
}

export function mergeFresh(old, fresh, hasMore) {
  const last = fresh.at(-1);
  const cut = hasMore ? old.findIndex((item) => isOlder(item, last)) : -1;
  const covered = cut < 0 ? old : old.slice(0, cut);
  const known = new Map(old.map((item) => [item.id, item.mtime_ns]));
  const freshIds = new Set(fresh.map((item) => item.id));
  const rest = cut < 0 ? [] : old.slice(cut).filter((item) => !freshIds.has(item.id));
  return {
    items: fresh.concat(rest),
    changed: fresh.filter((item) => known.get(item.id) !== item.mtime_ns).length,
    removed: covered.filter((item) => !freshIds.has(item.id)).length,
    isComplete: cut < 0
  };
}
