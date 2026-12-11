// Reading part of a file: the end of a zip (its directory), a range of it, or the start of any
// file for the hex view. Everything's server may not honour Range; these cope.
import { debug } from "../utils/utils.js";

// ── Range fetch helpers ───────────────────────────────────────────────────────
// Everything's HTTP server echoes the requested range end as Content-Length
// even when the file is smaller, causing ERR_CONTENT_LENGTH_MISMATCH. All
// Range callers retry with a plain fetch on network failure.

export async function fetchRangeFallback(url, rangeHeader) {
  try {
    debug("[fetch] fetchRangeFallback", { url, rangeHeader });
    return await fetch(url, { headers: { Range: rangeHeader } });
  } catch {
    debug("[fetch] fetchRangeFallback plain fallback", { url });
    return fetch(url);
  }
}

// ── ZIP-specific fetch helpers ────────────────────────────────────────────────
// Everything's HTTP server sometimes base64-encodes response bodies for ZIP files.

function _isBase64(buf) {
  const n = Math.min(buf.length, 512);
  for (let i = 0; i < n; i++) {
    const b = buf[i];
    if (
      !(
        (b >= 65 && b <= 90) ||
        (b >= 97 && b <= 122) ||
        (b >= 48 && b <= 57) ||
        b === 43 ||
        b === 47 ||
        b === 61 ||
        b === 10 ||
        b === 13
      )
    ) {
      return false;
    }
  }
  return true;
}

async function _decodeBase64(res) {
  const raw = new Uint8Array(await res.arrayBuffer());
  if (!_isBase64(raw)) return raw;
  try {
    const b64 = new TextDecoder("ascii").decode(raw).replace(/\s/g, "");
    const bin = atob(b64);
    const out = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
    return out;
  } catch {
    return raw;
  }
}

// Returns { buf, totalSize } where totalSize is the file's absolute byte length.
// Strategy: probe with bytes=0-0 first to read the correct total from Content-Range,
// then fetch the exact absolute tail range. This avoids Everything's suffix-range
// bug where bytes=-N causes ERR_CONTENT_LENGTH_MISMATCH on the first request.
export async function fetchTail(url, size = 65536) {
  const probe = await fetch(url, { headers: { Range: "bytes=0-0" } });
  if (!probe.ok && probe.status !== 206) {
    throw new Error(`HTTP ${probe.status} fetching ZIP tail`);
  }
  // Drain the single probe byte so the connection can be reused.
  await probe.arrayBuffer();

  const cr = probe.headers.get("Content-Range"); // "bytes 0-0/TOTAL"
  const m = cr?.match(/bytes \d+-\d+\/(\d+)/);

  if (m) {
    const totalSize = Number(m[1]);
    const start = Math.max(0, totalSize - size);
    const res = await fetch(url, { headers: { Range: `bytes=${start}-${totalSize - 1}` } });
    if (!res.ok && res.status !== 206) throw new Error(`HTTP ${res.status} (tail fetch)`);
    return { buf: await _decodeBase64(res), totalSize };
  }

  // Server returned no Content-Range — ranges not supported, fall back to full fetch.
  const res = await fetch(url);
  if (!res.ok) throw new Error(`HTTP ${res.status} fetching ZIP tail`);
  const buf = await _decodeBase64(res);
  return { buf, totalSize: buf.byteLength };
}

/**
 * Bytes `start` to `end` of the file, or more: `{ start, buf }`, where a server that ignores
 * ranges gives the whole file (start 0) rather than each range fetching all of it again.
 */
export async function fetchPiece(url, start, end) {
  const res = await fetchRangeFallback(url, `bytes=${start}-${end}`);
  if (!res.ok && res.status !== 206) throw new Error(`HTTP ${res.status} (range ${start}-${end})`);
  const buf = await _decodeBase64(res);
  return res.headers.get("Content-Range") ? { start, buf } : { start: 0, buf };
}

export async function fetchRange(url, start, end) {
  const res = await fetchRangeFallback(url, `bytes=${start}-${end}`);
  if (!res.ok && res.status !== 206) throw new Error(`HTTP ${res.status} (range ${start}-${end})`);
  const buf = await _decodeBase64(res);
  // Plain-fetch fallback returns 200 with no Content-Range — slice the needed window
  return res.headers.get("Content-Range") ? buf : buf.slice(start, end + 1);
}
