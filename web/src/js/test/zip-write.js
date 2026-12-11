// Zips for the tests, written with Node's zlib: the page reads zips but never writes one.
import { crc32, deflateRawSync } from "node:zlib";

/** A zip of `files` (`[{ name, data: Uint8Array, deflate = true }]`), in that order. */
export function zipWrite(files) {
  const parts = [];
  const central = [];
  let at = 0;
  for (const { name, data, deflate = true } of files) {
    const n = new TextEncoder().encode(name);
    const packed = deflate ? deflateRawSync(data) : data;
    const head = (sig, size) => {
      const b = new DataView(new ArrayBuffer(size));
      b.setUint32(0, sig, true);
      return b;
    };
    // The fields a local header and a directory entry share, from `o` on.
    const common = (b, o) => {
      b.setUint16(o, 20, true);
      b.setUint16(o + 2, 0x0800, true); // UTF-8 names
      b.setUint16(o + 4, deflate ? 8 : 0, true);
      b.setUint16(o + 8, 0x21, true); // 1980-01-01
      b.setUint32(o + 10, crc32(data), true);
      b.setUint32(o + 14, packed.length, true);
      b.setUint32(o + 18, data.length, true);
      b.setUint16(o + 22, n.length, true);
    };
    const local = head(0x04034b50, 30);
    common(local, 4);
    const entry = head(0x02014b50, 46);
    entry.setUint16(4, 20, true);
    common(entry, 6);
    entry.setUint32(42, at, true);
    parts.push(new Uint8Array(local.buffer), n, packed);
    central.push(new Uint8Array(entry.buffer), n);
    at += 30 + n.length + packed.length;
  }
  const size = central.reduce((s, p) => s + p.length, 0);
  const end = new DataView(new ArrayBuffer(22));
  end.setUint32(0, 0x06054b50, true);
  end.setUint16(8, files.length, true);
  end.setUint16(10, files.length, true);
  end.setUint32(12, size, true);
  end.setUint32(16, at, true);
  const all = [...parts, ...central, new Uint8Array(end.buffer)];
  const out = new Uint8Array(all.reduce((s, p) => s + p.length, 0));
  all.reduce((o, p) => (out.set(p, o), o + p.length), 0);
  return out;
}
