// ferry-logic, Ferry's Rust, in the page (ferry-logic's `web` feature, crates/ferry-logic/src/web.rs; `npm run wasm` builds it, module.js
// fetches it). Started on first use; it imports nothing. Text or bytes go in through memory the
// module gives (`alloc`); the answer comes back as a byte saying what it is (J: JSON, B: bytes) and then it,
// its place and length packed in one number, and is handed back (`dealloc`). A failure is
// `{error}`, thrown here.
//
// A file on the server (a zip, a Word document, an EPUB book) is read in pieces: the module
// says which ranges it needs (`{need: [{start, len}]}`), the page fetches them in one request
// and asks again.
import { wasmModule } from "./module.js";
import { fetchRanges, fetchTail } from "../server/range.js";

let rust = null;

function exports() {
  if (!wasmModule) throw new Error("Ferry's logic didn't load: reload the page.");
  rust ??= new WebAssembly.Instance(wasmModule, {}).exports;
  return rust;
}

/** `bytes` copied into memory the module gave, which it frees: `[place, length]`. */
function give(x, bytes) {
  const at = x.alloc(bytes.length);
  new Uint8Array(x.memory.buffer, at, bytes.length).set(bytes);
  return [at, bytes.length];
}

/**
 * Calls `fn` of the module with the numbers in `nums`, then `input` if any (text, or bytes as a
 * Uint8Array), and gives its answer: what the JSON says, or the bytes.
 */
function call(fn, input, ...nums) {
  const x = exports();
  const args = input == null ? nums : [...nums, ...give(x, typeof input === "string" ? new TextEncoder().encode(input) : input)];
  const packed = BigInt.asUintN(64, x[fn](...args));
  const place = Number(packed >> 32n);
  const len = Number(packed & 0xffffffffn);
  const raw = new Uint8Array(x.memory.buffer, place, len);
  const kind = raw[0];
  const out = kind === 66 /* B */ ? raw.slice(1) : new TextDecoder().decode(raw.subarray(1));
  x.dealloc(place, len);
  if (kind === 66) return out;
  const v = JSON.parse(out);
  if (v && typeof v === "object" && !Array.isArray(v) && "error" in v) throw new Error(v.error);
  return v;
}

/**
 * What the last word of a search can become in fsd's syntax: `size:` from
 * "si", `dm:lastweek` from "dm:la". `{ start, hints: [{ word, about }] }`, where a hint's word
 * replaces the text from `start` on, or null.
 */
export function complete(text) {
  return call("complete", text);
}

/**
 * A search's words for fsd, with the Match case, Whole word and Regular expression choices as
 * its modifiers on each word or "phrase" (`case: ww: word`), as Ferry's palette sends them.
 */
export function fsdWords(text, { caseSensitive = false, wholeWord = false, regex = false } = {}) {
  const flags = (caseSensitive ? 1 : 0) | (wholeWord ? 2 : 0) | (regex ? 4 : 0);
  return call("fsd_query", text, flags);
}

/** The places of `names` in the order Ferry lists them: ignoring case, numbers by value. */
export function nameOrder(names) {
  // NUL separates them, as no name has one; no names would read as one empty one.
  return names.length ? call("name_order", names.join("\0")) : [];
}

/**
 * The new names Rename many gives `items` (`{ folder, name, dir, mtime }`, mtime in seconds),
 * in their order: `[{ new, problem }]`, problem null when the name is fine. `rule` is
 * `{ swaps: [{ find, replace, pattern, matchCase, wholeWord, keepCase }], template, start, case }`;
 * `taken` maps a folder to the other names in it. Throws when a find's pattern doesn't work.
 */
export function renamePlan(items, rule, taken = {}) {
  // Fields apart by U+001F, records by U+001E (crates/ferry-logic/src/web/rename.rs), as no name has either.
  const rec = (...f) => f.join("\x1f") + "\x1e";
  let s = rec("r", rule.template ?? "", rule.start ?? 1, rule.case ?? 0);
  for (const w of rule.swaps ?? []) {
    const o = (w.pattern ? 1 : 0) | (w.matchCase ? 2 : 0) | (w.wholeWord ? 4 : 0) | (w.keepCase ? 8 : 0);
    s += rec("s", w.find ?? "", w.replace ?? "", o);
  }
  for (const i of items) s += rec("e", i.folder, i.name, i.dir ? 1 : 0, Math.floor(i.mtime || 0));
  for (const [folder, names] of Object.entries(taken)) for (const n of names) s += rec("t", folder, n);
  return call("rename_plan", s);
}

// ── Files read in pieces ────────────────────────────────────────────────────

// The end of a file read first: where a zip's directory ends (with the longest comment it can
// have), and usually the directory itself.
const TAIL = 22 + 65535 + 20;
// A range asked for alone is read with what follows it, up to this, as the next ask is often
// there. Ranges asked for together are what the module knows it will read: those are read as
// they are.
const READ_AHEAD = 256 * 1024;

/**
 * Opens the file at `url` to read in pieces: `{ size, ask(fn, input?, ...nums), close() }`,
 * where `ask` calls the module's `fn` on it, fetching the ranges it needs.
 */
export async function openFile(url) {
  const { buf, totalSize, etag } = await fetchTail(url, TAIL);
  const x = exports();
  const n = x.file_open(totalSize);
  const put = (start, bytes) => x.file_put(n, start, ...give(x, bytes));
  put(totalSize - buf.length, buf);
  let open = true;
  return {
    size: totalSize,
    async ask(fn, input = null, ...nums) {
      for (;;) {
        if (!open) throw new Error("The file was closed.");
        const v = call(fn, input, n, ...nums);
        if (!v?.need) return v;
        const ahead = v.need.length === 1 ? READ_AHEAD : 0;
        const pieces = await fetchRanges(
          url,
          v.need.map(({ start, len }) => [start, Math.min(totalSize, start + Math.max(len, ahead)) - 1]),
          etag,
        );
        if (open) v.need.forEach(({ start }, i) => put(start, pieces[i]));
      }
    },
    close() {
      if (open) x.file_close(n);
      open = false;
    },
  };
}

/** A zip's entries (but folders): `[{ index, filename, compression, compressedSize, uncompressedSize }]`. */
export async function zipEntries(file) {
  return (await file.ask("zip_list")).entries;
}

/** Entry `index` of a zip, unpacked. */
export function zipEntry(file, index) {
  return file.ask("zip_read", null, index);
}

/**
 * A zip entry's packed `data`, fetched by the page (fsd lists the zip), unpacked: `method` 0
 * (stored) or 8 (deflated), to `size` bytes, checked against `crc`.
 */
export function zipUnpack(data, method, size, crc) {
  return call("zip_unpack", data, method, size, crc);
}

/**
 * The spreadsheet at `url`, read only: `{ sheets: [{ name, cols, widths, merges: [[r0, c0, r1, c1]],
 * moreRows, rows }] }`, a cell being its text, or `{ t, r, k, v, f }` when it's aligned right, has a
 * kind other than text (`k`), or a stored value (`v`) or formula (`f`). Only its sheets are fetched.
 */
export async function xlsxSheets(url) {
  const file = await openFile(url);
  try {
    return await file.ask("xlsx");
  } finally {
    file.close();
  }
}

/**
 * Delimited text (`ext` csv, tsv, tab or psv) as `xlsxSheets` gives a workbook, of one sheet:
 * fields split as RFC 4180 says, a .csv's separator guessed (comma, semicolon or tab).
 */
export function delimitedSheet(bytes, ext) {
  return call("delimited", bytes, { tsv: 1, tab: 1, psv: 2 }[ext] ?? 0);
}

/** A Word document at `url` as HTML, every part of it escaped; only the parts it uses are fetched. */
export async function docxHtml(url) {
  const file = await openFile(url);
  try {
    return (await file.ask("docx")).html;
  } finally {
    file.close();
  }
}

/**
 * Opens the EPUB book at `url`: `{ title, creators, chapters: [{ path, label, depth }],
 * chapter(path) → HTML of its body with its pictures, close() }`. Only the book's contents are
 * fetched to open it, then a chapter and its pictures at a time.
 */
export async function openEpub(url) {
  const file = await openFile(url);
  try {
    const about = await file.ask("epub_open");
    return {
      ...about,
      chapter: async (path) => (await file.ask("epub_chapter", path)).html,
      close: () => file.close(),
    };
  } catch (e) {
    file.close();
    throw e;
  }
}

/**
 * Reads a tar archive's entries as its stream comes: `{ step(bytes) → { entry, next }, close() }`.
 * The first step takes the first header (512 bytes); each answer's `next` says how many bytes to
 * skip and how many to hand over after them, null at the end. An entry is
 * `{ name, size, mtime (seconds), isDir, offset (where its data starts in the stream) }`.
 */
export function tarScan() {
  const x = exports();
  const n = x.tar_open();
  return {
    step: (bytes) => call("tar_step", bytes, n),
    close: () => x.tar_close(n),
  };
}
