// Reading part of a file from fsd, which answers a Range with 206 and the file's size in
// Content-Range: the end of a file (a zip's directory) with its size, or a range of it. A
// server that sends something else is an error: falling back to the whole file could pull
// gigabytes into the tab.

/** The file's size from a 206's or 416's Content-Range ("bytes 0-9/100", "bytes *\/0"). */
function sizeOf(res) {
  const m = /\/(\d+)\s*$/.exec(res.headers.get("Content-Range") ?? "");
  return m ? Number(m[1]) : NaN;
}

/** The answer to `range` ("0-99", "-100") of the file at `url`: a 206, or for an empty file
 * (which has no bytes to give) the 416 that says its size is 0; else an error. */
async function ranged(url, range) {
  const res = await fetch(url, { headers: { Range: `bytes=${range}` } });
  if (res.status === 206 || (res.status === 416 && sizeOf(res) === 0)) return res;
  res.body?.cancel();
  throw new Error(res.ok ? "The server sent the whole file, not the part asked for." : `HTTP ${res.status}`);
}

/** The last `size` bytes of the file at `url` (all of a smaller one): `{ buf, totalSize }`. */
export async function fetchTail(url, size) {
  const res = await ranged(url, `-${size}`);
  const totalSize = sizeOf(res);
  if (!(totalSize >= 0)) throw new Error("The server didn't say how big the file is.");
  return { buf: new Uint8Array(await res.arrayBuffer()), totalSize };
}

/** Bytes `start` to `end` (both included) of the file at `url`. */
export async function fetchRange(url, start, end) {
  return new Uint8Array(await (await ranged(url, `${start}-${end}`)).arrayBuffer());
}
