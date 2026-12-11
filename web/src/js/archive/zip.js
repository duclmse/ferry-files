// ZIP reader — orchestrates fetching, parsing, caching, and decompression.
// Parser:       zip-parser.js  (pure binary, no I/O)
// Index cache:  zip-cache.js   (IndexedDB + in-memory, 24-hour TTL)
//
// openZip(url)  → { url, entries[] }
//   1. Check in-memory cache, then IndexedDB. On hit, return immediately.
//   2. Fetch the last 64 KB of the file (tail); parse EOCD / EOCD64.
//   3. Fetch the central directory range; parse all file entries.
//   4. Save to cache (fire-and-forget).
//
// extractEntry(url, entry)  → Uint8Array (decompressed)
//   Fast path  (_fetchDirect):   entry._dataStart is already cached → one range request.
//   Slow path  (_fetchWithLFH):  entry._dataStart unknown → fetch LFH+data together,
//                                parse LFH to find data start, cache _dataStart for future calls.
//   Stale-offset retry: a bad LFH signature or decompression failure evicts the
//   cached index and retries from scratch via _evictAndRetry.

import { debug } from "../utils/utils.js";
import { parseEOCD, parseCentralDirectory, dosDate } from "./zip-parser.js";
import { load, save, evict } from "./zip-cache.js";
import { fetchTail, fetchRange } from "../server/range.js";
import { makeInlineWorker } from "../utils/worker.js";

// Marks the start of a Local File Header record.
const LFH_SIG = 0x04034b50;

// ── Decompression worker ──────────────────────────────────────────────────────
// Runs DecompressionStream off the main thread so decompression never blocks UI.
// The compressed Uint8Array is transferred (zero-copy) to the worker via Transferable;
// the decompressed result is transferred back the same way.

// Maps ZIP compression method IDs to Web Streams DecompressionStream format strings.
// Methods not listed here are unsupported and will throw at runtime.
const ZIP_METHOD_FORMAT = {
  0: null,          // method 0 = store — passthrough, no decompression needed
  8: "deflate-raw", // method 8 = Deflate (raw, no zlib/gzip wrapper)
};

const _WORKER_SRC = `
self.onmessage = async function({ data: { id, compressed, format } }) {
  try {
    if (!format) {
      self.postMessage({ id, result: compressed }, [compressed.buffer]);
      return;
    }
    const ds = new DecompressionStream(format);
    const w  = ds.writable.getWriter();
    const r  = ds.readable.getReader();
    w.write(compressed);
    w.close();
    const chunks = [];
    for (;;) {
      const { done, value } = await r.read();
      if (done) break;
      chunks.push(value);
    }
    const len = chunks.reduce((n, c) => n + c.length, 0);
    const out = new Uint8Array(len);
    let p = 0;
    for (const c of chunks) { out.set(c, p); p += c.length; }
    self.postMessage({ id, result: out }, [out.buffer]);
  } catch (e) {
    self.postMessage({ id, error: e.message });
  }
};
`;

let _worker = null;
let _nextId = 0;
const _pending = new Map(); // id → { resolve, reject }

function _getDecompWorker() {
  if (!_worker) {
    _worker = makeInlineWorker(_WORKER_SRC);
    _worker.onmessage = ({ data: { id, result, error } }) => {
      const cb = _pending.get(id);
      _pending.delete(id);
      if (cb) error ? cb.reject(new Error(error)) : cb.resolve(result);
    };
  }
  return _worker;
}

// Decompress a Uint8Array using the given DecompressionStream format string,
// or return it unchanged when format is null/undefined (store method).
// The buffer is transferred to the worker — do not read compressed after calling this.
function _decompress(compressed, format) {
  if (!format) return Promise.resolve(compressed);
  return new Promise((resolve, reject) => {
    const id = _nextId++;
    _pending.set(id, { resolve, reject });
    _getDecompWorker().postMessage({ id, compressed, format }, [compressed.buffer]);
  });
}

/** Fetch a URL in full and decompress the result (e.g. standalone .gz files). */
export async function fetchAndDecompress(url, format) {
  const res = await fetch(url);
  if (!res.ok) throw new Error(`HTTP ${res.status} fetching ${url}`);
  const buf = new Uint8Array(await res.arrayBuffer());
  return _decompress(buf, format);
}

// ── Public: open ZIP → entry list ────────────────────────────────────────────

export async function openZip(url) {
  debug("[zip] openZip", { url });

  const cached = await load(url);
  if (cached) {
    debug("[zip] cache hit", { entries: cached.length });
    return { url, entries: cached };
  }

  // Fetch the tail (last ~64 KB) which always contains the EOCD record.
  const { buf: tail, totalSize } = await fetchTail(url);
  const eocd = parseEOCD(tail, totalSize);
  debug("[zip] EOCD", eocd);

  // Fetch and parse the central directory — the authoritative file entry list.
  const cdBuf = await fetchRange(
    url,
    eocd.centralDirOffset,
    eocd.centralDirOffset + eocd.centralDirSize - 1
  );
  const entries = parseCentralDirectory(cdBuf);
  debug("[zip] parsed entries", entries.length);

  save(url, entries); // fire-and-forget; in-memory layer is synchronous
  return { url, entries };
}

// ── Public: extract one entry → Uint8Array ───────────────────────────────────
//
// Byte range layout for a given entry:
//
//   localHeaderOffset + 0                  Local File Header fixed record (30 bytes)
//   localHeaderOffset + 30                 LFH filename  (cdNameLen bytes)
//   localHeaderOffset + 30 + cdNameLen     LFH extra field  (variable; read from LFH[28:29])
//   entry._dataStart                       Compressed data  (compressedSize bytes)
//
// Slow path (_fetchWithLFH): _dataStart unknown.
//   One range request covers the entire LFH + 512 bytes of headroom + compressed data.
//   512 bytes covers all known LFH extra implementations (Zip64 extra = 28 bytes max).
//   The actual data offset is read from the LFH extra length field and cached in entry._dataStart.
//
// Fast path (_fetchDirect): _dataStart already cached from a prior extraction.
//   One range request fetches only the compressed data — no LFH parsing.
//
// Stale-offset handling:
//   If the LFH signature is wrong (stale CD index) or decompression fails (stale _dataStart),
//   the cache is evicted and the full open→extract cycle is retried once via _evictAndRetry.

export async function extractEntry(url, entry) {
  debug("[zip] extractEntry", entry);

  if (entry.compressedSize === 0) return new Uint8Array(0);

  // hadCachedStart distinguishes between the two extraction paths and determines
  // which retry strategy to use if decompression fails later.
  const hadCachedStart = !!entry._dataStart;
  let compressed;

  try {
    compressed = hadCachedStart
      ? await _fetchDirect(url, entry)    // fast path: data only, offset known
      : await _fetchWithLFH(url, entry);  // slow path: LFH + data, discover offset
  } catch (err) {
    if (err.message !== "Bad local file header signature") throw err;
    // Bad LFH signature means the cached central directory is stale (file changed on disk).
    debug("[zip] stale index (bad LFH sig), evicting and retrying", { url, file: entry.filename });
    ({ compressed, entry } = await _evictAndRetry(url, entry));
  }

  const fmt = ZIP_METHOD_FORMAT[entry.compression];
  if (fmt === undefined) {
    throw new Error(`Unsupported compression method ${entry.compression} in "${entry.filename}"`);
  }
  if (!fmt) return compressed; // method 0: store, no decompression
  try {
    return await _decompress(compressed, fmt);
  } catch (err) {
    // Decompression failure after using a cached _dataStart indicates the offset is
    // stale (e.g. the ZIP was replaced on disk between sessions). Evict and retry.
    if (!hadCachedStart) throw err;
    debug("[zip] stale _dataStart (decompression failed), evicting and retrying", { url, file: entry.filename });
    ({ compressed, entry } = await _evictAndRetry(url, entry));
    return await _decompress(compressed, fmt);
  }
}

// Evict the cached index, re-open the ZIP to get fresh entry offsets, then extract.
async function _evictAndRetry(url, entry) {
  await evict(url);
  const { entries: fresh } = await openZip(url);
  const freshEntry = fresh.find(e => e.filename === entry.filename);
  if (!freshEntry) throw new Error(`Entry "${entry.filename}" not found after cache eviction`);
  const compressed = await _fetchWithLFH(url, freshEntry);
  return { compressed, entry: freshEntry };
}

// Fast path: entry._dataStart is already known — fetch compressed data directly.
async function _fetchDirect(url, entry) {
  return await fetchRange(
    url,
    entry._dataStart,
    entry._dataStart + entry.compressedSize - 1
  );
}

// Slow path: entry._dataStart is unknown — fetch LFH + data together, parse the
// LFH extra length to locate the data start, then cache _dataStart for future calls.
async function _fetchWithLFH(url, entry) {
  // 512 bytes of headroom covers all known LFH extra field implementations.
  const overhead = 30 + entry.cdNameLen + 512;
  const buf = await fetchRange(
    url,
    entry.localHeaderOffset,
    entry.localHeaderOffset + overhead + entry.compressedSize - 1
  );

  const lhDv = new DataView(buf.buffer, buf.byteOffset);
  if (lhDv.getUint32(0, true) !== LFH_SIG) {
    throw new Error("Bad local file header signature");
  }

  // LFH extra length is at offset 28; cdNameLen always matches the LFH name length per spec.
  const lfhExtraLen = lhDv.getUint16(28, true);
  const dataOff = 30 + entry.cdNameLen + lfhExtraLen;
  entry._dataStart = entry.localHeaderOffset + dataOff; // cache for subsequent calls

  if (dataOff + entry.compressedSize > buf.length) {
    // Extremely rare: LFH extra exceeded the 512-byte headroom. Re-fetch data separately.
    debug("[zip] LFH extra overflow, re-fetching data", { lfhExtraLen });
    return await fetchRange(url, entry._dataStart, entry._dataStart + entry.compressedSize - 1);
  }
  return buf.slice(dataOff, dataOff + entry.compressedSize);
}

export { dosDate } from "./zip-parser.js";
