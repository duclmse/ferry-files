// TAR reader — stream-parse headers, cache index, range-extract entries.
//
// openTar(url)            → { url, entries[], isGz }
// extractTarEntry(url, e) → Uint8Array (decompressed entry data)
//
// Entry shape: { name, size, mtime, isDir, dataOffset, streamOffset }
//   dataOffset:   absolute byte offset of entry data in a plain .tar file.
//                 null for .tar.gz — gzip is not seekable, range requests won't work.
//   streamOffset: absolute byte offset of entry data in the decompressed stream.
//                 Set for both plain .tar and .tar.gz.
//                 For plain .tar, streamOffset === dataOffset.
//                 Used by extractTarEntry to skip cheaply via discard() when re-streaming.

import { load, save } from "./tar-cache.js";
import { fetchRange } from "../server/range.js";
import { debug } from "../utils/utils.js";
import { tarScan } from "../wasm/logic.js";

// ─── Buffered stream reader ───────────────────────────────────────────────────
// exact(n)   — reads exactly n bytes; returns Uint8Array or null on early EOF.
// discard(n) — skips n bytes without accumulating them in the buffer.

export function makeReader(reader) {
  let buf = new Uint8Array(0);
  let eof = false;

  async function _pull() {
    const { value, done } = await reader.read();
    if (done) {
      eof = true;
      return;
    }
    const next = new Uint8Array(buf.length + value.length);
    next.set(buf);
    next.set(value, buf.length);
    buf = next;
  }

  return {
    async exact(n) {
      while (!eof && buf.length < n) await _pull();
      if (buf.length < n) return null;
      const slice = buf.slice(0, n);
      buf = buf.subarray(n);
      return slice;
    },
    async discard(n) {
      while (n > 0) {
        if (buf.length > 0) {
          const take = Math.min(n, buf.length);
          buf = buf.subarray(take);
          n -= take;
        } else if (!eof) {
          const { value, done } = await reader.read();
          if (done) {
            eof = true;
            break;
          }
          if (value.length <= n) {
            n -= value.length; // drop entire chunk without buffering
          } else {
            buf = value.subarray(n);
            n = 0;
          }
        } else {
          break;
        }
      }
    },
    /** What's left before the end (fewer than asked of `exact`). */
    async rest() {
      while (!eof) await _pull();
      const out = buf;
      buf = new Uint8Array(0);
      return out;
    },
    release() {
      try {
        reader.cancel();
      } catch (_) {}
    },
  };
}

// ─── Entries, read by ferry-logic as the stream comes (`tar`, in WebAssembly) ────
// It says how many bytes to skip (an entry's data) and how many to hand over (a header, a long
// name, pax records), so only headers go into WebAssembly.
// trackOffsets = true  → plain .tar, dataOffset = streamOffset
// trackOffsets = false → .tar.gz, dataOffset = null

export async function scanTar(br, trackOffsets) {
  const scan = tarScan();
  const entries = [];
  try {
    let next = { skip: 0, want: 512 };
    while (next) {
      if (next.skip) await br.discard(next.skip);
      const bytes = (await br.exact(next.want)) ?? (await br.rest());
      let r;
      try {
        r = scan.step(bytes);
      } catch (e) {
        if (!entries.length && /not a valid tar/i.test(e.message)) throw new NotTarError();
        throw e;
      }
      if (r.entry) {
        const e = r.entry;
        entries.push({
          name: e.name,
          size: e.isDir ? null : e.size,
          mtime: e.mtime ? new Date(e.mtime * 1000) : null,
          isDir: e.isDir,
          dataOffset: e.isDir || !trackOffsets ? null : e.offset,
          streamOffset: e.isDir ? null : e.offset,
        });
      }
      next = r.next;
    }
  } finally {
    scan.close();
  }
  return entries;
}

// ─── NotTarError ──────────────────────────────────────────────────────────────

export class NotTarError extends Error {
  constructor() {
    super("Not a valid TAR archive");
    this.name = "NotTarError";
  }
}

// ─── Public: open TAR → entry list ───────────────────────────────────────────

export async function openTar(url) {
  debug("[tar] openTar", { url });

  const cached = await load(url);
  if (cached) {
    debug("[tar] cache hit", { entries: cached.length });
    const isGz = /\.(gz|tgz)$/i.test(url);
    return { url, entries: cached, isGz };
  }

  const isGz = /\.(gz|tgz)$/i.test(url);
  const res = await fetch(url);
  if (!res.ok) throw new Error(`HTTP ${res.status}`);

  let stream = res.body;
  if (isGz) stream = stream.pipeThrough(new DecompressionStream("gzip"));

  const br = makeReader(stream.getReader());
  try {
    const entries = await scanTar(br, !isGz);
    debug("[tar] parsed", { count: entries.length, url });

    save(url, entries); // fire-and-forget; memory layer is synchronous
    return { url, entries, isGz };
  } finally {
    br.release();
  }
}

// ─── Public: extract one entry → Uint8Array ──────────────────────────────────

export async function extractTarEntry(url, entry) {
  if (!entry.size) return new Uint8Array(0);

  // Plain .tar: dataOffset known → one range request, no decompression
  if (entry.dataOffset !== null) {
    debug("[tar] extractTarEntry range", { offset: entry.dataOffset, size: entry.size });
    return fetchRange(url, entry.dataOffset, entry.dataOffset + entry.size - 1);
  }

  // .tar.gz: re-stream from start, skip streamOffset bytes, read size bytes
  debug("[tar] extractTarEntry gz seek", { streamOffset: entry.streamOffset, size: entry.size });
  const res = await fetch(url);
  if (!res.ok) throw new Error(`HTTP ${res.status}`);

  const br = makeReader(res.body.pipeThrough(new DecompressionStream("gzip")).getReader());
  try {
    if (entry.streamOffset) await br.discard(entry.streamOffset);
    const data = await br.exact(entry.size);
    return data ?? new Uint8Array(0);
  } finally {
    br.release();
  }
}
