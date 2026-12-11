// Factory for the IDB + in-memory cache pattern shared by zip-cache and tar-cache.
//
// encode(entries) → object     — shaped data to merge into the IDB record alongside { v, savedAt }
// decode(rec)     → T[] | null — reconstructs entries from the full IDB record; null = version miss
//
// Cache keys are the URL pathname (e.g. "/C:/path/to/file.zip"), not the full URL.
// This makes the cache portable across server host/port changes in settings.

// Strip scheme+host so keys survive Everything server URL changes (host, port, etc.).
function _toKey(url) {
  try { return new URL(url).pathname; } catch { return url; }
}

export function makeIdbCache({
  dbName,
  store,
  schemaV,
  ttl,
  encode,
  decode,
  memMax = 5,
  memTtl = 300_000,
}) {
  const _mem = new Map(); // pathname key → { entries, ts }
  let _db = null;

  function _memGet(url) {
    const rec = _mem.get(url);
    if (!rec || Date.now() - rec.ts > memTtl) {
      _mem.delete(url);
      return null;
    }
    return rec.entries;
  }

  function _memSet(url, entries) {
    if (_mem.size >= memMax) _mem.delete(_mem.keys().next().value);
    _mem.set(url, { entries, ts: Date.now() });
  }

  async function _open() {
    if (_db) return _db;
    return new Promise((resolve, reject) => {
      const req = indexedDB.open(dbName, 1);
      req.onupgradeneeded = () => req.result.createObjectStore(store);
      req.onsuccess = () => {
        _db = req.result;
        resolve(_db);
      };
      req.onerror = () => reject(req.error);
    });
  }

  async function _tx(mode, fn) {
    const db = await _open();
    return new Promise((resolve, reject) => {
      const req = fn(db.transaction(store, mode).objectStore(store));
      req.onsuccess = () => resolve(req.result);
      req.onerror = () => reject(req.error);
    });
  }

  return {
    async load(url) {
      const key = _toKey(url);
      const mem = _memGet(key);
      if (mem) return mem;
      try {
        const rec = await _tx("readonly", (s) => s.get(key));
        if (!rec || Date.now() - rec.savedAt > ttl) return null;
        const entries = decode(rec);
        if (!entries) return null;
        _memSet(key, entries);
        return entries;
      } catch {
        return null;
      }
    },

    save(url, entries) {
      const key = _toKey(url);
      _memSet(key, entries);
      _tx("readwrite", (s) =>
        s.put({ v: schemaV, ...encode(entries), savedAt: Date.now() }, key)
      ).catch(() => {});
    },

    async evict(url) {
      const key = _toKey(url);
      _mem.delete(key);
      await _tx("readwrite", (s) => s.delete(key)).catch(() => {});
    },
  };
}
