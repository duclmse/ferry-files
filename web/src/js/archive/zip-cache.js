// IndexedDB cache for ZIP central directory entries + in-memory hot layer.
//
// Storage layout (schema v2):
//   Key:   download URL
//   Value: { v, dirs, entries, savedAt }
//     dirs    – string[] of unique directory prefixes, e.g. "src/main/java/com/example/"
//     entries – compact objects (short keys reduce structured-clone overhead):
//                 { d, n, c, cs, us, o, mt, md, nl }
//
// Why _dataStart is NOT persisted to IDB:
//   _dataStart is the absolute offset of compressed data within the ZIP file, discovered
//   by parsing the Local File Header on first extraction. Persisting it across sessions
//   would risk using a stale offset if the file is replaced on disk between visits.
//   Instead, it is only cached in the in-memory layer (via saveCachedIndex, which stores
//   the live entry array), so _dataStart mutations from extractEntry propagate to
//   subsequent openZip calls within the same browser session without any cross-session risk.

import { makeIdbCache } from "../utils/idb-cache.js";

const SCHEMA_V = 2;

// ── Schema v2 encode / decode ─────────────────────────────────────────────────
//
// Encoded entry fields (short keys reduce structured-clone overhead):
//   d  – index into dirs[]  \  dirs[d] + n = full filename
//   n  – basename            /
//   c  – compression method (0 = store, 8 = deflate)
//   cs – compressedSize
//   us – uncompressedSize
//   o  – localHeaderOffset
//   mt – modTime (DOS)
//   md – modDate (DOS)
//   nl – cdNameLen (raw UTF-8 byte length from ZIP header; needed for LFH offset calc)

// Fire-and-forget for IDB — non-fatal. Memory layer is updated synchronously so
// _dataStart mutations from extractEntry are reflected on subsequent openZip calls.
const { load, save, evict } = makeIdbCache({
  dbName: "evth-zip",
  store: "cd",
  schemaV: SCHEMA_V,
  ttl: 86_400_000,
  encode: (entries) => {
    const dirs = [];
    const dirMap = Object.create(null);
    return {
      dirs,
      entries: entries.map((e) => {
        const slash = e.filename.lastIndexOf("/");
        const dir = slash >= 0 ? e.filename.slice(0, slash + 1) : "";
        const n = slash >= 0 ? e.filename.slice(slash + 1) : e.filename;
        if (dirMap[dir] === undefined) {
          dirMap[dir] = dirs.length;
          dirs.push(dir);
        }
        return {
          d: dirMap[dir],
          n,
          c: e.compression,
          cs: e.compressedSize,
          us: e.uncompressedSize,
          o: e.localHeaderOffset,
          mt: e.modTime,
          md: e.modDate,
          nl: e.cdNameLen,
        };
      }),
    };
  },
  decode: (rec) => {
    if (!rec || rec.v !== SCHEMA_V) return null; // version mismatch → treat as miss
    const { dirs, entries } = rec;
    return entries.map(({ d, n, c, cs, us, o, mt, md, nl }) => ({
      filename: dirs[d] + n,
      compression: c,
      compressedSize: cs,
      uncompressedSize: us,
      localHeaderOffset: o,
      modTime: mt,
      modDate: md,
      cdNameLen: nl,
      _dataStart: null, // never persisted; recalculated on first extraction
    }));
  },
});

export { load, save, evict };
