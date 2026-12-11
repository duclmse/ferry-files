// Reading part of a file from fsd, which answers a Range with 206 and the file's size in
// Content-Range: the end of a file (a zip's directory) with its size, or ranges of it, several
// in one multipart/byteranges answer. A server that sends something else is an error: falling
// back to the whole file could pull gigabytes into the tab.

/** The most ranges fsd takes in one Range header (`MOST_RANGES` in its api/fs/common.rs). */
const MOST_RANGES = 64;

/** The file's size from a 206's or 416's Content-Range ("bytes 0-9/100", "bytes *\/0"). */
function sizeOf(res) {
  const m = /\/(\d+)\s*$/.exec(res.headers.get("Content-Range") ?? "");
  return m ? Number(m[1]) : NaN;
}

/** A file that changed since the version its parts are asked for (fsd's 412 to If-Match). */
export class FileChanged extends Error {}

/**
 * The answer to `range` ("0-99", "-100") of the file at `url`: a 206, or for an empty file
 * (which has no bytes to give) the 416 that says its size is 0; else an error. With `etag`
 * (from the file's first answer), fsd refuses if the file has changed since.
 */
async function ranged(url, range, etag) {
  const headers = { Range: `bytes=${range}` };
  if (etag) headers["If-Match"] = etag;
  const res = await fetch(url, { headers });
  if (res.status === 206 || (res.status === 416 && sizeOf(res) === 0)) return res;
  res.body?.cancel();
  if (res.status === 412) throw new FileChanged("The file changed while it was being read. Open it again.");
  throw new Error(res.ok ? "The server sent the whole file, not the part asked for." : `HTTP ${res.status}`);
}

/**
 * The last `size` bytes of the file at `url` (all of a smaller one): `{ buf, totalSize, etag }`,
 * where `etag` is the version of the file they're from, for reading its other parts.
 */
export async function fetchTail(url, size) {
  const res = await ranged(url, `-${size}`);
  const totalSize = sizeOf(res);
  if (!(totalSize >= 0)) throw new Error("The server didn't say how big the file is.");
  return { buf: new Uint8Array(await res.arrayBuffer()), totalSize, etag: res.headers.get("ETag") };
}

/** Bytes `start` to `end` (both included) of the file at `url` (of version `etag`, if given). */
export async function fetchRange(url, start, end, etag) {
  return new Uint8Array(await (await ranged(url, `${start}-${end}`, etag)).arrayBuffer());
}

/**
 * The bytes of each `[start, end]` (both included) of the file at `url` (of version `etag`, if
 * given), in the order given: one request for up to MOST_RANGES of them. The ranges mustn't
 * overlap (fsd refuses that).
 */
export async function fetchRanges(url, ranges, etag) {
  const batches = [];
  for (let i = 0; i < ranges.length; i += MOST_RANGES) batches.push(ranges.slice(i, i + MOST_RANGES));
  return (await Promise.all(batches.map((b) => _fetchBatch(url, b, etag)))).flat();
}

async function _fetchBatch(url, ranges, etag) {
  if (ranges.length === 1) return [await fetchRange(url, ...ranges[0], etag)];
  const res = await ranged(url, ranges.map(([s, e]) => `${s}-${e}`).join(","), etag);
  const kind = res.headers.get("Content-Type") ?? "";
  const buf = new Uint8Array(await res.arrayBuffer());
  const boundary = /^multipart\/byteranges;.*boundary="?([^";]+)"?/i.exec(kind)?.[1];
  // A server may send ranges that touch as one part: then the answer is that part alone.
  const start = Number(/bytes (\d+)-/.exec(res.headers.get("Content-Range") ?? "")?.[1]);
  const parts = boundary ? byteranges(buf, boundary) : [{ start, bytes: buf }];
  return ranges.map(([s, e]) => {
    const p = parts.find((p) => p.start <= s && e < p.start + p.bytes.length);
    if (!p) throw new Error("The server's answer left out a part asked for.");
    return p.bytes.subarray(s - p.start, e - p.start + 1);
  });
}

/**
 * The parts of a multipart/byteranges body: `[{ start, bytes }]`. Each part's length comes from
 * its Content-Range, so a file's bytes that look like the boundary aren't taken for one.
 */
export function byteranges(buf, boundary) {
  const mark = new TextEncoder().encode(`--${boundary}`);
  const blank = new TextEncoder().encode("\r\n\r\n");
  const parts = [];
  for (let at = find(buf, mark, 0); at >= 0; ) {
    at += mark.length;
    if (buf[at] === 45 && buf[at + 1] === 45) break; // "--": the last boundary
    const headEnd = find(buf, blank, at);
    if (headEnd < 0) break;
    const head = new TextDecoder().decode(buf.subarray(at, headEnd));
    const m = /content-range:\s*bytes (\d+)-(\d+)\//i.exec(head);
    if (!m) throw new Error("A part of the server's answer doesn't say which bytes it holds.");
    const start = Number(m[1]);
    const from = headEnd + blank.length;
    const to = from + Number(m[2]) - start + 1;
    if (to > buf.length) throw new Error("The server's answer ended early.");
    parts.push({ start, bytes: buf.subarray(from, to) });
    at = find(buf, mark, to);
  }
  return parts;
}

function find(buf, what, from) {
  for (let i = buf.indexOf(what[0], from); i >= 0 && i + what.length <= buf.length; i = buf.indexOf(what[0], i + 1)) {
    let k = 1;
    while (k < what.length && buf[i + k] === what[k]) k++;
    if (k === what.length) return i;
  }
  return -1;
}
