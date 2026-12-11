// ZIP reading. A zip on fsd (an `/fs/read?path=` URL) is read by fsd itself: `/fs/zip` lists it
// and sends an entry unpacked, so the page fetches only what it shows. Any other URL (a zip
// unpacked from another zip, as a blob) is read by ferry-logic's `zip` in WebAssembly.
//
// openZip(url)              → { url, entries[] }   entries: { index, filename, compression,
//                                                   compressedSize, uncompressedSize }
// extractEntry(url, entry)  → Uint8Array (unpacked)
//
// The last few zips' listings are kept. A zip that changed on disk is listed afresh once and
// its entry found again by name: fsd refuses an entry whose If-Match names an older listing,
// and WebAssembly's reader fails the entry's checksum.

import { debug } from "../utils/utils.js";
import { openFile, zipEntries, zipEntry } from "../wasm/logic.js";

const KEEP = 4;
const _open = new Map(); // url → Promise<{ entries, etag } | { entries, file }>, oldest first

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

class Changed extends Error {}

async function _read(url, listed, index) {
  if (listed.file) return zipEntry(listed.file, index);
  const at = fsdZipUrl(url);
  at.searchParams.set("entry", index);
  const res = await fetch(at, { headers: listed.etag ? { "If-Match": listed.etag } : {} });
  if (res.status === 412) throw new Changed("The zip changed since it was listed.");
  if (!res.ok) throw await _failure(res);
  return new Uint8Array(await res.arrayBuffer());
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
    return await _read(url, listed, entry.index);
  } catch (err) {
    // fsd says plainly why it can't unpack an entry; only a change is worth listing again for.
    if (!listed.file && !(err instanceof Changed)) throw err;
    debug("[zip] extract failed, listing afresh", { url, err: err.message });
    _forget(url);
    const fresh = await _get(url);
    const again = fresh.entries.find((e) => e.filename === entry.filename);
    if (!again) throw new Error(`${entry.filename} is no longer in the zip.`);
    return _read(url, fresh, again.index);
  }
}
