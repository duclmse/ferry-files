// ZIP reader: ferry-logic's (`zip`, in WebAssembly), reading the file in ranges as it needs
// them: the end and directory to list it, then each entry asked for with its local header.
//
// openZip(url)              → { url, entries[] }   entries: { index, filename, compression,
//                                                   compressedSize, uncompressedSize }
// extractEntry(url, entry)  → Uint8Array (unpacked)
//
// The last few zips stay open with the ranges fetched so far, so the viewer's next entry often
// needs no fetch. A zip that changed on disk fails its checksum; it's opened afresh once.

import { debug } from "../utils/utils.js";
import { openFile, zipEntries, zipEntry } from "../wasm/logic.js";

const KEEP = 4;
const _open = new Map(); // url → Promise<{ file, entries }>, oldest first

function _get(url) {
  let z = _open.get(url);
  if (z) {
    _open.delete(url);
  } else {
    z = (async () => {
      const file = await openFile(url);
      try {
        return { file, entries: await zipEntries(file) };
      } catch (e) {
        file.close();
        throw e;
      }
    })();
    z.catch(() => _open.delete(url));
  }
  _open.set(url, z);
  while (_open.size > KEEP) {
    const [old, p] = _open.entries().next().value;
    _open.delete(old);
    p.then((o) => o.file.close(), () => {});
  }
  return z;
}

function _forget(url) {
  const z = _open.get(url);
  _open.delete(url);
  z?.then((o) => o.file.close(), () => {});
}

export async function openZip(url) {
  debug("[zip] openZip", { url });
  const { entries } = await _get(url);
  return { url, entries };
}

export async function extractEntry(url, entry) {
  debug("[zip] extractEntry", entry);
  try {
    return await zipEntry((await _get(url)).file, entry.index);
  } catch (err) {
    // The file may have changed since it was listed: list it again and find the entry by name.
    debug("[zip] extract failed, opening afresh", { url, err: err.message });
    _forget(url);
    const { file, entries } = await _get(url);
    const fresh = entries.find((e) => e.filename === entry.filename);
    if (!fresh) throw err;
    return zipEntry(file, fresh.index);
  }
}
