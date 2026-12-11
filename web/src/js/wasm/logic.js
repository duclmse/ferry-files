// ferry-logic, Ferry's Rust, in the page (crates/ferry-wasm; `npm run wasm` builds it). Started
// on first use. Text goes in through memory the module gives (`alloc`); the answer comes back
// as JSON, its place and length packed in one number, and is handed back (`dealloc`).
import { WASM } from "./logic.wasm.js";

let rust = null;

function exports() {
  if (!rust) {
    const bytes = Uint8Array.from(atob(WASM), (c) => c.charCodeAt(0));
    rust = new WebAssembly.Instance(new WebAssembly.Module(bytes), {}).exports;
  }
  return rust;
}

/** Calls `fn` of the module with `text`, and gives what it answers, read as JSON. */
function call(fn, text) {
  const x = exports();
  const input = new TextEncoder().encode(text);
  const at = x.alloc(input.length);
  new Uint8Array(x.memory.buffer, at, input.length).set(input);
  const packed = BigInt.asUintN(64, x[fn](at, input.length));
  const place = Number(packed >> 32n);
  const len = Number(packed & 0xffffffffn);
  const out = new TextDecoder().decode(new Uint8Array(x.memory.buffer, place, len));
  x.dealloc(place, len);
  return JSON.parse(out);
}

/**
 * What the last word of a search can become in fsd's and Everything's syntax: `size:` from
 * "si", `dm:lastweek` from "dm:la". `{ start, hints: [{ word, about }] }`, where a hint's word
 * replaces the text from `start` on, or null.
 */
export function complete(text) {
  return call("complete", text);
}
