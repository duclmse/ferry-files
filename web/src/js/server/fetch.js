// What's found and listed, from whichever server it is: searches, folders, files' addresses and
// the places offered on the welcome view.
import { PAGE_SIZE } from "../utils/utils.js";
import { state } from "../state.js";
import { fullPath, parentOf } from "../utils/path.js";
import { fsdQuery, narrowed, narrowSuffix, ofKind, ofSizeAndDate, sortedItems } from "./query.js";
import { base, detectServer, fsdJson, isFsd } from "./server.js";

// ── Items ─────────────────────────────────────────────────────────────────────
// The views read an item as Everything gives it: `type` "folder" or "file", `name`, `path` (the
// folder it's in), `size`, and `date_modified` in the units `fmtDate` reads (milliseconds ×
// 100,000). fsd's are turned into the same.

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
  const full = fullPath(item);
  if (isFsd()) return `${base()}/fs/read?path=${encodeURIComponent(full)}`;
  return base() + "/" + encodeURIComponent(full).replaceAll("%5C", "/").replaceAll("%3A", ":");
}

// fetchResults(query, offset, { path })
//   path only (no query) → direct folder listing endpoint, fixed sort=name
//   query (±path)        → search endpoint; path is injected as path:"..." filter
//   Always returns { results[], totalResults, error? }
export async function fetchResults(query, offset = 0, path = null, count = PAGE_SIZE) {
  const q = query?.trim() ?? "";
  if (!q && !path && !narrowed(state.search)) return { results: [], totalResults: 0 };
  const safeOffset = Math.max(0, Number.isFinite(offset) ? Math.floor(offset) : 0);
  await detectServer();
  try {
    return isFsd()
      ? await _fsdResults(q, safeOffset, path, count)
      : await _everythingResults(q, safeOffset, path, count);
  } catch (e) {
    return { error: e.message, results: [], totalResults: 0 };
  }
}

async function _fsdResults(q, offset, path, count) {
  const { filter, size, date, sort, asc, regex, caseSensitive, wholeWord } = state.search;
  if (!q && path) {
    // A folder: fsd lists it whole; it's narrowed, sorted and paged here.
    const list = await fsdJson(`/fs/read?path=${encodeURIComponent(path)}`);
    const now = new Date();
    const shown = list
      .map(fsdEntry)
      .filter(
        (i) =>
          (state.showHidden || !i.name.startsWith(".")) && ofKind(i, filter) && ofSizeAndDate(i, { size, date }, now)
      );
    const all = sortedItems(shown, sort, asc);
    return { results: all.slice(offset, offset + count), totalResults: all.length };
  }
  const query = fsdQuery(q, { path, filter, size, date, sort, asc, regex, caseSensitive, wholeWord });
  const params = new URLSearchParams({ q: query, limit: count, offset });
  const data = await fsdJson(`/search?${params}`);
  return { results: (data.result || []).map(fsdHit), totalResults: data.total ?? 0 };
}

async function _everythingResults(q, offset, path, count) {
  const { sort, asc, regex, caseSensitive, wholeWord } = state.search;
  const sortField = typeof sort === "string" && sort ? sort : "name";
  const params = new URLSearchParams({
    json: 1,
    offset,
    count,
    path_column: 1,
    size_column: 1,
    date_modified_column: 1,
    date_created_column: 1,
    attributes_column: 1,
    sort: sortField,
    ascending: asc ? 1 : 0,
  });
  if (regex) params.set("regex", "1");
  if (caseSensitive) params.set("case", "1");
  if (wholeWord) params.set("whole_word", "1");

  let address = base();
  if (q) {
    const fullQuery = path ? `${q} path:"${path}"` : q;
    params.set("search", fullQuery + narrowSuffix(state.search));
  } else if (narrowed(state.search)) {
    // A folder narrowed by kind, size or date: its own items found by search (parent: is one level).
    params.set("search", ((path ? `parent:"${path}"` : "") + narrowSuffix(state.search)).trim());
  } else if (path) {
    const cleanPath = path.replace(/\\+$/, "");
    address = `${base()}/${encodeURIComponent(cleanPath).replaceAll("%5C", "/").replaceAll("%3A", ":")}`;
  }
  const res = await fetch(`${address}/?${params}`);
  if (!res.ok) throw new Error(`HTTP ${res.status}`);
  const data = await res.json();
  const raw = data.results || [];
  return {
    results: raw.map((item) => {
      item.path ??= path;
      return item;
    }),
    totalResults: data.totalResults ?? data.total_results ?? raw.length,
  };
}

// ── Drives (the welcome view) ───────────────────────────────────────────────
// fsd lists Windows drives itself (`/fs/drives`); elsewhere it has none, so its watch paths and
// the root are offered. Everything's HTTP API has no "list drives" endpoint, so each letter's
// root is probed, keeping those that don't error (a server answering 200 for a letter that
// doesn't exist would show it too).
const DRIVE_LETTERS = "ABCDEFGHIJKLMNOPQRSTUVWXYZ".split("");

export async function probeDrives() {
  await detectServer();
  if (isFsd()) return _fsdPlaces();
  const probes = await Promise.all(
    DRIVE_LETTERS.map(async (letter) => {
      const path = `${letter}:`;
      // count=1 — this only needs to know the drive exists, not list its contents.
      const { error } = await fetchResults("", 0, path, 1);
      return error ? null : { name: path, path: "", type: "folder" };
    })
  );
  return probes.filter(Boolean);
}

async function _fsdPlaces() {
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

/** Forgets what was found at the old address: the server's kind and its drives. */
export function serverChanged() {
  state.detectedType = null;
  state.drives = null;
  _drivesPromise = null;
  return detectServer(true);
}
