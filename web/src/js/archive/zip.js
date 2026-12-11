// ZIP reading. A zip on fsd (an `/fs/read?path=` URL) is listed by fsd (`/fs/zip`: its directory,
// with each entry's offset, sizes and checksum); an entry's bytes are then one range of the file
// from `/fs/read`, unpacked and checked by ferry-logic in WebAssembly. Any other URL (a zip
// unpacked from another zip, as a blob) is read whole by ferry-logic's zip reader.
//
// openZip(url)              → { url, entries[] }   entries: { index, filename, compression,
//                                                   compressedSize, uncompressedSize, … }
// extractEntry(url, entry)  → Uint8Array (unpacked)
//
// The last few zips' listings are kept. A zip that changed on disk is listed afresh once and
// its entry found again by name: fsd refuses a range whose If-Match names the listing's version,
// and WebAssembly's reader fails the entry's checksum.

import { debug } from "../utils/utils.js";
import { FileChanged, fetchRange } from "../server/range.js";
import { openFile, zipEntries, zipEntry, zipUnpack } from "../wasm/logic.js";

const KEEP = 4;
const _open = new Map(); // url → Promise<{ entries, etag } | { entries, file }>, oldest first

/** A local header's own length (30) and room for a longer extra field than is usual. */
const LOCAL_ROOM = 30 + 256;

/** fsd's `/fs/zip` URL for a zip `/fs/read` serves, or null. */
export function fsdZipUrl(url) {
  let u;
  try {
    u = new URL(url, globalThis.location?.href);
  } catch {
    return null;
  }
  if (!u.pathname.endsWith("/fs/read") || !u.searchParams.get("path")) return null;
  u.pathname = u.pathname.slice(0, -"read".length) + "zip";
  return u;
}

async function _failure(res) {
  let msg = "";
  try {
    msg = (await res.json()).error || "";
  } catch {
    // Not fsd's JSON: the status says enough.
  }
  return new Error(msg || `HTTP ${res.status}`);
}

async function _list(url) {
  const at = fsdZipUrl(url);
  if (at) {
    const res = await fetch(at);
    if (!res.ok) throw await _failure(res);
    const { entries } = await res.json();
    return { entries, etag: res.headers.get("ETag") };
  }
  const file = await openFile(url);
  try {
    return { file, entries: await zipEntries(file) };
  } catch (e) {
    file.close();
    throw e;
  }
}

function _letGo(p) {
  p.then((o) => o.file?.close(), () => {});
}

function _get(url) {
  let z = _open.get(url);
  if (z) {
    _open.delete(url);
  } else {
    z = _list(url);
    z.catch(() => _open.delete(url));
  }
  _open.set(url, z);
  while (_open.size > KEEP) {
    const [old, p] = _open.entries().next().value;
    _open.delete(old);
    _letGo(p);
  }
  return z;
}

function _forget(url) {
  const z = _open.get(url);
  _open.delete(url);
  if (z) _letGo(z);
}

const u16 = (b, i) => b[i] | (b[i + 1] << 8);

/** Entry `e` of the zip at `url` that fsd listed as version `etag`: one range, unpacked. */
async function _unpack(url, e, etag) {
  if (e.encrypted) throw new Error(`${e.filename} is locked with a password. Download the zip and unpack it with another program.`);
  if (e.method == null) throw new Error(`${e.filename} is packed in a way this page can't unpack (${e.compression}). Download the zip and unpack it with another program.`);
  const packed = e.compressedSize;
  // The local header repeats the name; its extra field may differ from the directory's.
  const guess = LOCAL_ROOM + new TextEncoder().encode(e.filename).length + packed;
  const got = await fetchRange(url, e.offset, e.offset + guess - 1, etag);
  if (got.length < 30 || u16(got, 0) !== 0x4b50 || u16(got, 2) !== 0x0403) {
    throw new Error(`${e.filename} can't be read: the zip is damaged (its local header is missing).`);
  }
  const head = 30 + u16(got, 26) + u16(got, 28);
  const data =
    head + packed <= got.length
      ? got.subarray(head, head + packed)
      : packed === 0
        ? new Uint8Array(0)
        : await fetchRange(url, e.offset + head, e.offset + head + packed - 1, etag);
  try {
    return zipUnpack(data, e.method, e.uncompressedSize, e.crc);
  } catch (err) {
    throw new Error(`${e.filename} can't be read. ${err.message}`);
  }
}

class Changed extends Error {}

async function _read(url, listed, entry) {
  if (listed.file) return zipEntry(listed.file, entry.index);
  try {
    return await _unpack(url, entry, listed.etag);
  } catch (err) {
    throw err instanceof FileChanged ? new Changed(err.message) : err;
  }
}

export async function openZip(url) {
  debug("[zip] openZip", { url });
  const { entries } = await _get(url);
  return { url, entries };
}

export async function extractEntry(url, entry) {
  debug("[zip] extractEntry", entry);
  const listed = await _get(url);
  try {
    return await _read(url, listed, entry);
  } catch (err) {
    // Only a change is worth listing again for: fsd's listing says plainly what can't be unpacked.
    if (!listed.file && !(err instanceof Changed)) throw err;
    debug("[zip] extract failed, listing afresh", { url, err: err.message });
    _forget(url);
    const fresh = await _get(url);
    const again = fresh.entries.find((e) => e.filename === entry.filename);
    if (!again) throw new Error(`${entry.filename} is no longer in the zip.`);
    return _read(url, fresh, again);
  }
}
