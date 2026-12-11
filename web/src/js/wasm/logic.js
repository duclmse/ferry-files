// ferry-logic, Ferry's Rust, in the page (crates/ferry-wasm; `npm run wasm` builds it). Started
// on first use. Text or a file's bytes go in through memory the module gives (`alloc`); the
// answer comes back as JSON, its place and length packed in one number, and is handed back
// (`dealloc`). A failure is `{error}`, thrown here.
import { WASM } from "./logic.wasm.js";

let rust = null;

function exports() {
  if (!rust) {
    const bytes = Uint8Array.from(atob(WASM), (c) => c.charCodeAt(0));
    const module = new WebAssembly.Module(bytes);
    // zip links getrandom's browser backend, which brings wasm-bindgen's imports along. Reading
    // a zip takes no random numbers, so nothing calls them; each throws if something ever did.
    const imports = {};
    for (const { module: m, name, kind } of WebAssembly.Module.imports(module)) {
      if (kind !== "function") continue;
      imports[m] ??= {};
      imports[m][name] = () => {
        throw new Error(`ferry-wasm called ${m}.${name}, which this page doesn't give`);
      };
    }
    rust = new WebAssembly.Instance(module, imports).exports;
  }
  return rust;
}

/**
 * Calls `fn` of the module with `input` (text, or bytes as a Uint8Array) after any numbers in
 * `before`, and gives what it answers, read as JSON.
 */
function call(fn, input, ...before) {
  const x = exports();
  const bytes = typeof input === "string" ? new TextEncoder().encode(input) : input;
  const at = x.alloc(bytes.length);
  new Uint8Array(x.memory.buffer, at, bytes.length).set(bytes);
  const packed = BigInt.asUintN(64, x[fn](...before, at, bytes.length));
  const place = Number(packed >> 32n);
  const len = Number(packed & 0xffffffffn);
  const out = new TextDecoder().decode(new Uint8Array(x.memory.buffer, place, len));
  x.dealloc(place, len);
  const v = JSON.parse(out);
  if (v && typeof v === "object" && !Array.isArray(v) && "error" in v) throw new Error(v.error);
  return v;
}

/**
 * What the last word of a search can become in fsd's and Everything's syntax: `size:` from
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
  return call("fsd_query", JSON.stringify({ text, case: caseSensitive, word: wholeWord, regex }));
}

/** The places of `names` in the order Ferry lists them: ignoring case, numbers by value. */
export function nameOrder(names) {
  return call("name_order", JSON.stringify(names));
}

/** A Word document (a .docx file's bytes) as HTML, every part of it escaped. */
export function docxHtml(bytes) {
  return call("docx", bytes).html;
}

/**
 * Opens an EPUB book (its bytes): `{ title, creators, chapters: [{ path, label, depth }],
 * chapter(path) → HTML of its body, pictures in it, close() }`. The book stays in the module
 * until it's closed.
 */
export function openEpub(bytes) {
  const { book, ...about } = call("epub_open", bytes);
  let open = true;
  return {
    ...about,
    chapter: (path) => call("epub_chapter", path, book).html,
    close() {
      if (open) exports().epub_close(book);
      open = false;
    },
  };
}
