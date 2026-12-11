export function persist(key, val) {
  try {
    localStorage.setItem("evth_" + key, JSON.stringify(val));
  } catch {}
}

export function load(key, fallback) {
  try {
    const v = localStorage.getItem("evth_" + key);
    return v ? JSON.parse(v) : fallback;
  } catch {
    return fallback;
  }
}

// ── Visited archives ─────────────────────────────────────────────────────────
// Keyed by URL path and query (not the host) so entries survive server host/port changes; the
// query names the file on fsd (`/fs/read?path=…`).

const MAX_VISITED = 5000;
const _visitedZips = new Set(load("archiveVisited", []));

function _pathKey(url) {
  try {
    const u = new URL(url);
    return u.pathname + u.search;
  } catch {
    return url;
  }
}

export function markArchiveVisited(url) {
  const key = _pathKey(url);
  if (_visitedZips.has(key)) return;
  // Evict oldest entry when cap is reached (Set iterates in insertion order)
  if (_visitedZips.size >= MAX_VISITED) _visitedZips.delete(_visitedZips.values().next().value);
  _visitedZips.add(key);
  persist("archiveVisited", [..._visitedZips]);
}

export function isArchiveVisited(url) {
  return _visitedZips.has(_pathKey(url));
}
