// A file's bytes for a preview read here in full (a Word document, an EPUB book), up to the
// size ferry-logic reads (`office::MAX_FILE`).
const MAX = 100 * 1024 * 1024;

/** The bytes at `url`, or an error saying the `what` (document, book) is too big to preview. */
export async function fetchBytes(url, what) {
  const res = await fetch(url);
  if (!res.ok) throw new Error(`HTTP ${res.status}`);
  const told = Number(res.headers.get("content-length"));
  const tooBig = (n) => new Error(`This ${what} is too big to preview (${Math.ceil(n / 1048576)} MB).`);
  if (told > MAX) throw tooBig(told);
  const bytes = new Uint8Array(await res.arrayBuffer());
  if (bytes.length > MAX) throw tooBig(bytes.length);
  return bytes;
}
