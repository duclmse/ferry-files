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

const DEC = new TextDecoder();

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
    release() {
      try {
        reader.cancel();
      } catch (_) {}
    },
  };
}

// ─── TAR header helpers ───────────────────────────────────────────────────────

function _octal(buf, off, len) {
  let v = DEC.decode(buf.subarray(off, off + len))
    .replace(/\0/g, "")
    .trim();
  return parseInt(v, 8) || 0;
}

function _str(buf, off, len) {
  const s = buf.subarray(off, off + len);
  const n = s.indexOf(0);
  return DEC.decode(n === -1 ? s : s.subarray(0, n));
}

function _checksum(block) {
  let sum = 0;
  for (let i = 0; i < 512; i++) sum += i >= 148 && i < 156 ? 32 : block[i]; // checksum field treated as spaces
  return sum;
}

export function isTar(block) {
  if (block.length < 512) return false;
  const magic = DEC.decode(block.subarray(257, 263));
  if (magic.startsWith("ustar")) return true;
  // old-style POSIX tar: no magic — verify stored checksum
  const stored = parseInt(DEC.decode(block.subarray(148, 156)).replace(/\0/g, "").trim(), 8);
  if (!stored) return false;
  const computed = _checksum(block);
  return computed === stored || computed === (stored | 0x8000);
}

// ─── Stream parser ────────────────────────────────────────────────────────────
// Reads TAR headers sequentially, discarding file data without buffering it.
// trackOffsets = true  → plain .tar, dataOffset = streamOffset = pos
// trackOffsets = false → .tar.gz, dataOffset = null, streamOffset = pos

export async function parseTarStream(br, firstHdr, trackOffsets) {
  const entries = [];
  let longName = null;
  let empties = 0;
  let pos = 512; // bytes consumed; firstHdr (512 B) already counted
  let hdr = firstHdr;

  while (hdr) {
    if (hdr.every((b) => b === 0)) {
      if (++empties >= 2) break;
      hdr = await br.exact(512);
      if (hdr) pos += 512;
      continue;
    }
    empties = 0;

    const type = String.fromCharCode(hdr[156] || 48);
    const size = _octal(hdr, 124, 12);
    const padded = Math.ceil(size / 512) * 512;
    const entryPos = pos; // data starts here (right after this 512-byte header)

    if (type === "L" || type === "K") {
      const data = await br.exact(padded);
      if (type === "L" && data) longName = DEC.decode(data.subarray(0, size)).replace(/\0/g, "");
      pos += padded;
      hdr = await br.exact(512);
      if (hdr) pos += 512;
      continue;
    }

    if (type === "x" || type === "g") {
      await br.discard(padded);
      pos += padded;
      longName = null;
      hdr = await br.exact(512);
      if (hdr) pos += 512;
      continue;
    }

    const rawName = _str(hdr, 0, 100);
    const prefix = _str(hdr, 345, 155);
    const name = longName ?? (prefix ? `${prefix}/${rawName}` : rawName);
    longName = null;

    const mtime = _octal(hdr, 136, 12);
    const isDir = type === "5" || name.endsWith("/");

    if (name && name !== "./" && name !== ".") {
      entries.push({
        name: name.replace(/\/$/, ""),
        size: isDir ? null : size,
        mtime: mtime ? new Date(mtime * 1000) : null,
        isDir,
        dataOffset: isDir ? null : trackOffsets ? entryPos : null,
        streamOffset: isDir ? null : entryPos,
      });
    }

    await br.discard(padded);
    pos += padded;
    hdr = await br.exact(512);
    if (hdr) pos += 512;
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
    const hdr0 = await br.exact(512);
    if (!hdr0 || !isTar(hdr0)) throw new NotTarError();

    const entries = await parseTarStream(br, hdr0, !isGz);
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
