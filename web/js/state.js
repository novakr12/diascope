export const state = {
  version: '',
  root: '',
  scanning: false,
  totalPhotos: 0,
  totalVideos: 0,
  totalBytes: 0,
  folders: [],
  items: [],
  hasMore: false,
  loadingMore: false,
  loadedOnce: false,
  error: null,
  filter: { folder: null, q: '', kind: '' }
};

export function isFiltered() {
  return !!(state.filter.q || state.filter.kind || state.filter.folder);
}
