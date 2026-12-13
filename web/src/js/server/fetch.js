// What fsd finds and lists: searches, folders, files' addresses and the places offered on the
// welcome view.
import { PAGE_SIZE } from "../utils/utils.js";
import { state } from "../state.js";
import { fullPath, parentOf } from "../utils/path.js";
import { fsdQuery, narrowed, ofKind, ofSizeAndDate, sortedItems } from "./query.js";
import { base, detectServer, fsdJson } from "./server.js";

// ── Items ─────────────────────────────────────────────────────────────────────
// The views read an item as `type` "folder" or "file", `name`, `path` (the folder it's in),
// `size`, and `date_modified` in the units `fmtDate` reads (milliseconds × 100,000), the shape
// voidtools Everything gave when the page was its browser. fsd's are turned into it.

const fsdDate = (secs) => (secs ? secs * 1000 * 100000 : null);

function fsdHit(h) {
  return {
    type: h.type === "dir" ? "folder" : "file",
    name: h.name,
    path: parentOf(h.path),
    size: h.type === "dir" ? null : h.size_bytes,
    date_modified: fsdDate(h.mtime),
  };
}

function fsdEntry(e) {
  return {
    type: e.is_dir ? "folder" : "file",
    name: e.name,
    path: parentOf(e.path),
    size: e.is_dir ? null : e.size ?? null,
    date_modified: fsdDate(e.mtime_secs),
  };
}

// ── Addresses of files ────────────────────────────────────────────────────────

export function downloadUrl(item) {
  return `${base()}/fs/read?path=${encodeURIComponent(fullPath(item))}`;
}

// fetchResults(query, offset, { path })
//   path only (no query) → direct folder listing endpoint, fixed sort=name
//   query (±path)        → search endpoint; path is injected as path:"..." filter
//   Always returns { results[], totalResults, error? }
export async function fetchResults(query, offset = 0, path = null, count = PAGE_SIZE) {
  const q = query?.trim() ?? "";
  if (!q && !path && !narrowed(state.search)) return { results: [], totalResults: 0 };
  const safeOffset = Math.max(0, Number.isFinite(offset) ? Math.floor(offset) : 0);
  try {
    return await _fsdResults(q, safeOffset, path, count);
  } catch (e) {
    return { error: e.message, results: [], totalResults: 0 };
  }
}

// The folder listed last, as fsd sent it and as shown (narrowed and sorted with `key`'s choices):
// its later pages, a column's "more" and Next, are read from it rather than the folder being
// listed whole again for each. Listing it from the start (offset 0) asks fsd again, and so does a
// change made through the page (`forgetListings`).
let _listing = null;

/** Every entry of the folder at `path`, as fsd lists it: none narrowed or hidden. */
export async function listFolder(path) {
  const list = await fsdJson(`/fs/read?path=${encodeURIComponent(path)}`);
  return list.map(fsdEntry);
}

/** Drops the folder listing kept: what's in it may have changed. */
export function forgetListings() {
  _listing = null;
}

async function _fsdResults(q, offset, path, count) {
  const { filter, size, date, sort, asc, regex, caseSensitive, wholeWord } = state.search;
  if (!q && path) {
    // A folder: fsd lists it whole; it's narrowed, sorted and paged here.
    if (offset === 0 || _listing?.path !== path) {
      _listing = { path, items: await listFolder(path), key: null, shown: null };
    }
    const key = JSON.stringify([state.showHidden, filter, size, date, sort, asc]);
    if (_listing.key !== key) {
      const now = new Date();
      const shown = _listing.items.filter(
        (i) =>
          (state.showHidden || !i.name.startsWith(".")) && ofKind(i, filter) && ofSizeAndDate(i, { size, date }, now)
      );
      _listing.shown = sortedItems(shown, sort, asc);
      _listing.key = key;
    }
    const all = _listing.shown;
    return { results: all.slice(offset, offset + count), totalResults: all.length };
  }
  const query = fsdQuery(q, { path, filter, size, date, sort, asc, regex, caseSensitive, wholeWord });
  const params = new URLSearchParams({ q: query, limit: count, offset });
  const data = await fsdJson(`/search?${params}`);
  return { results: (data.result || []).map(fsdHit), totalResults: data.total ?? 0 };
}

// ── Places (the welcome view) ─────────────────────────────────────────────────
// fsd lists Windows drives itself (`/fs/drives`); elsewhere it has none, so its watch paths and
// the root are offered.

export async function probeDrives() {
  const drives = await fsdJson("/fs/drives").catch(() => []);
  if (drives.length)
    return drives.map((d) => ({ name: d.root.replace(/\\+$/, ""), path: "", type: "folder" }));
  const watched = await fsdJson("/watch_paths").catch(() => ({ watch_paths: [] }));
  const roots = [...(watched.watch_paths || []), "/"];
  return [...new Set(roots)].map((p) => ({ name: p, path: "", type: "folder" }));
}

let _drivesPromise = null;

// Probes drives at most once per session (cached on state.drives); safe to call
// repeatedly — concurrent callers share the same in-flight probe.
export function ensureDrivesProbed() {
  if (state.drives !== null) return Promise.resolve(state.drives);
  if (!_drivesPromise) {
    _drivesPromise = probeDrives().then((drives) => {
      state.drives = drives;
      return drives;
    });
  }
  return _drivesPromise;
}

/** Forgets what was found at the old address: what fsd can do and its drives. */
/** Forgets the places probed, as when they were asked before signing in. */
export function forgetPlaces() {
  state.drives = null;
  _drivesPromise = null;
}

export function serverChanged() {
  forgetPlaces();
  return detectServer(true);
}
