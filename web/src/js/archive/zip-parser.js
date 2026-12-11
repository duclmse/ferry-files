// Pure binary parsing — no I/O, no side effects.
// All functions take Uint8Array / DataView inputs and return plain data.
//
// ZIP format overview (relevant records only):
//
//   [local file headers + compressed data]  ← one per entry
//   [central directory]                     ← one CDFH per entry, authoritative metadata
//   [EOCD record]                           ← always at the tail; locates the CD
//   [Zip64 EOCD + locator]                  ← precede the EOCD when file/sizes exceed 32-bit

const EOCD_SIG = 0x06054b50; // End of Central Directory
const EOCD64_SIG = 0x06064b50; // Zip64 End of Central Directory
const LOC64_SIG = 0x07064b50; // Zip64 EOCD Locator
const CDFH_SIG = 0x02014b50; // Central Directory File Header

const _dec = new TextDecoder("utf-8");

// ── ZIP64 extra block (tag 0x0001) ────────────────────────────────────────────
// In ZIP64 archives any of the three 32-bit fields may be set to 0xFFFFFFFF as a
// sentinel, meaning "read the real value from the Zip64 extra block".
// Fields appear in the extra block only when the corresponding 32-bit value is a sentinel;
// their order is always: uncompressedSize, compressedSize, localHeaderOffset.

function _parseZip64Extra(extra, compressedSize, uncompressedSize, localHeaderOffset) {
  let off = 0;
  while (off + 4 <= extra.length) {
    const tag = extra[off] | (extra[off + 1] << 8);
    const len = extra[off + 2] | (extra[off + 3] << 8);
    if (tag === 0x0001) {
      const dv = new DataView(extra.buffer, extra.byteOffset + off + 4);
      let p = 0;
      if (uncompressedSize === 0xffffffff) {
        uncompressedSize = Number(dv.getBigUint64(p, true));
        p += 8;
      }
      if (compressedSize === 0xffffffff) {
        compressedSize = Number(dv.getBigUint64(p, true));
        p += 8;
      }
      if (localHeaderOffset === 0xffffffff) {
        localHeaderOffset = Number(dv.getBigUint64(p, true));
      }
      break;
    }
    off += 4 + len;
  }
  return { compressedSize, uncompressedSize, localHeaderOffset };
}

// ── EOCD + ZIP64 ──────────────────────────────────────────────────────────────

// Scan backwards from the end of the buffer for the EOCD signature.
// Backwards scan is required because a ZIP comment (up to 64 KB) may follow the EOCD,
// making a forward search ambiguous.
function _findEOCD(buf) {
  for (let i = buf.length - 22; i >= 0; i--) {
    if (buf[i] === 0x50 && buf[i + 1] === 0x4b && buf[i + 2] === 0x05 && buf[i + 3] === 0x06)
      return i;
  }
  throw new Error("EOCD not found — not a valid ZIP or file is truncated");
}

// Parse the EOCD (and Zip64 EOCD if present) from a tail buffer.
// totalSize: absolute byte length of the full ZIP file, from the Content-Range response header.
// Required to translate Zip64 EOCD64's absolute offset into the tail buffer's coordinate space.
export function parseEOCD(buf, totalSize) {
  const off = _findEOCD(buf);
  const dv = new DataView(buf.buffer, buf.byteOffset + off);

  let totalEntries = dv.getUint16(10, true);
  let centralDirSize = dv.getUint32(12, true);
  let centralDirOffset = dv.getUint32(16, true);

  // Any sentinel value (0xFFFF / 0xFFFFFFFF) means this is a ZIP64 archive;
  // real values are in the EOCD64 record, located via the EOCD64 Locator.
  if (totalEntries === 0xffff || centralDirSize === 0xffffffff || centralDirOffset === 0xffffffff) {
    // The Zip64 EOCD Locator is always exactly 20 bytes before the EOCD record.
    const locOff = off - 20;
    if (locOff >= 0) {
      const lDv = new DataView(buf.buffer, buf.byteOffset + locOff);
      if (lDv.getUint32(0, true) === LOC64_SIG) {
        const eocd64Abs = Number(lDv.getBigUint64(8, true));
        // buf[0] corresponds to absolute offset (totalSize - buf.length) in the file.
        const eocd64RelOff = eocd64Abs - (totalSize - buf.length);
        if (eocd64RelOff >= 0 && eocd64RelOff + 56 <= buf.length) {
          const e64 = new DataView(buf.buffer, buf.byteOffset + eocd64RelOff);
          if (e64.getUint32(0, true) === EOCD64_SIG) {
            totalEntries = Number(e64.getBigUint64(32, true));
            centralDirSize = Number(e64.getBigUint64(40, true));
            centralDirOffset = Number(e64.getBigUint64(48, true));
          }
        }
        // If EOCD64 falls outside the tail buffer the caller must fetch it separately (rare).
      }
    }
  }

  return { totalEntries, centralDirSize, centralDirOffset };
}

// ── Central Directory ─────────────────────────────────────────────────────────
//
// Central Directory File Header fixed fields (46 bytes):
//   0  sig             4  = 0x02014b50
//   4  verMadeBy       2
//   6  verNeeded       2
//   8  flags           2
//   10 compression     2  — 0=store, 8=deflate
//   12 modTime         2  — DOS time (seconds / 2)
//   14 modDate         2  — DOS date
//   16 crc32           4
//   20 compressedSize  4  — 0xFFFFFFFF if ZIP64
//   24 uncompSize      4  — 0xFFFFFFFF if ZIP64
//   28 nameLen         2
//   30 extraLen        2
//   32 commentLen      2
//   34 diskStart       2
//   36 intAttribs      2
//   38 extAttribs      4
//   42 localHdrOffset  4  — 0xFFFFFFFF if ZIP64
//   46 filename        nameLen bytes
//   46+nameLen extra   extraLen bytes  (may contain Zip64 extra block, tag 0x0001)

export function parseCentralDirectory(buf) {
  let off = 0;
  const entries = [];

  while (off + 46 <= buf.length) {
    const dv = new DataView(buf.buffer, buf.byteOffset + off);
    if (dv.getUint32(0, true) !== CDFH_SIG) break;

    const compression = dv.getUint16(10, true);
    const modTime = dv.getUint16(12, true);
    const modDate = dv.getUint16(14, true);
    let compressedSize = dv.getUint32(20, true);
    let uncompressedSize = dv.getUint32(24, true);
    const nameLen = dv.getUint16(28, true);
    const extraLen = dv.getUint16(30, true);
    const commentLen = dv.getUint16(32, true);
    let localHeaderOffset = dv.getUint32(42, true);

    // Resolve ZIP64 sentinels from the Zip64 extra block (tag 0x0001).
    if (
      compressedSize === 0xffffffff ||
      uncompressedSize === 0xffffffff ||
      localHeaderOffset === 0xffffffff
    ) {
      const extra = buf.slice(off + 46 + nameLen, off + 46 + nameLen + extraLen);
      ({ compressedSize, uncompressedSize, localHeaderOffset } = _parseZip64Extra(
        extra,
        compressedSize,
        uncompressedSize,
        localHeaderOffset
      ));
    }

    const filename = _dec.decode(buf.slice(off + 46, off + 46 + nameLen));

    // Directory entries (trailing '/') are structural — skip them; the tree builder
    // in zip-viewer.js reconstructs the directory hierarchy from file paths.
    if (!filename.endsWith("/")) {
      entries.push({
        filename,
        compression,
        compressedSize,
        uncompressedSize,
        localHeaderOffset,
        modTime,
        modDate,
        // Raw UTF-8 byte length of the filename field from the CD header.
        // The LFH nameLen always equals this per spec (§4.4.17), so zip.js uses it
        // to size the combined LFH+data fetch without a separate round trip.
        cdNameLen: nameLen,
        // Absolute byte offset of the compressed data within the ZIP file.
        // null until first extraction; cached by _fetchWithLFH so subsequent reads
        // (_fetchDirect) skip LFH parsing entirely.
        _dataStart: null,
      });
    }

    off += 46 + nameLen + extraLen + commentLen;
  }

  return entries;
}

// ── DOS date → JS Date ────────────────────────────────────────────────────────
// DOS date: bits 15-9 = year offset from 1980, 8-5 = month (1-12), 4-0 = day.
// DOS time: bits 15-11 = hours, 10-5 = minutes, 4-0 = seconds / 2.

export function dosDate(modDate, modTime) {
  return new Date(
    ((modDate >> 9) & 0x7f) + 1980,
    ((modDate >> 5) & 0x0f) - 1,
    modDate & 0x1f,
    (modTime >> 11) & 0x1f,
    (modTime >> 5) & 0x3f,
    (modTime & 0x1f) * 2
  );
}
