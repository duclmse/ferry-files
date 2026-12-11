// IndexedDB cache for TAR entry lists + in-memory hot layer.
//
// Storage layout (schema v2):
//   Key:   download URL
//   Value: { v, entries, savedAt }
//     entries – compact objects (short keys reduce structured-clone overhead):
//                 { n, s, t, d, o, so }
//
// dataOffset (field o) is the absolute byte offset of an entry's data within a plain
// .tar file.  It is null for .tar.gz / .tgz (gzip is not seekable — offsets in the
// decompressed stream cannot be used as HTTP Range positions in the compressed file).
// Persisting it is safe: unlike zip's _dataStart it is computed from headers, not from
// the Local File Header at extraction time, so it cannot go stale across sessions
// unless the file is replaced on disk (in which case the cache TTL provides protection).

import { makeIdbCache } from "../utils/idb-cache.js";

const SCHEMA_V = 2;

// Encoded entry fields (short keys reduce structured-clone overhead):
//   n  – name (full archive path)
//   s  – uncompressed size in bytes (null for directories)
//   t  – mtime as Unix ms timestamp (null if absent)
//   d  – isDir boolean
//   o  – dataOffset: absolute byte offset of entry data in the .tar file (null for gzip archives)
//   so – streamOffset: byte offset of entry data in the decompressed stream (null for dirs)

const { load, save, evict } = makeIdbCache({
  dbName: "evth-tar",
  store: "idx",
  schemaV: SCHEMA_V,
  ttl: 86_400_000,
  encode: (entries) => ({
    entries: entries.map((e) => ({
      n: e.name,
      s: e.size,
      t: e.mtime ? e.mtime.getTime() : null,
      d: e.isDir,
      o: e.dataOffset,
      so: e.streamOffset,
    })),
  }),
  decode: (rec) =>
    !rec || rec.v !== SCHEMA_V
      ? null
      : rec.entries.map(({ n, s, t, d, o, so }) => ({
          name: n,
          size: s,
          mtime: t != null ? new Date(t) : null,
          isDir: d,
          dataOffset: o,
          streamOffset: so ?? null,
        })),
});

export { load, save, evict };
