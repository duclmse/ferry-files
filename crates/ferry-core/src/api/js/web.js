// What a script has of a browser, of Node and of Bun, run before the runner (`js.js`): its
// globals, and the modules `node:crypto`, `bun:sqlite` and the others import. What reaches out
// is `__ferry`'s (`js.rs`): requests, hashes, Intl, crypto.subtle, URLs, zlib and SQLite. Files,
// programs, the network and the computer's own details aren't here: `fs`, `child_process`,
// `os`, `Bun.file` and `Bun.spawn` aren't either.
//
// What the runner needs of this is left in `__web`, which it takes and hides.

(() => {
"use strict";
const ferry = globalThis.__ferry;
const G = globalThis;
const own = (o, k) => Object.prototype.hasOwnProperty.call(o, k);
// As a browser's globals are: not enumerable.
const put = (o, all) => {
  for (const [k, v] of Object.entries(all))
    Object.defineProperty(o, k, { value: v, writable: true, configurable: true, enumerable: false });
};
// What Ferry answers: its value, or the error it said.
const asked = (fn, op, a, wrong = (m) => new Error(m)) => {
  const r = JSON.parse(fn(op, JSON.stringify(a)));
  if (own(r, "error")) throw wrong(r.error);
  return r.value;
};
const custom = Symbol.for("nodejs.util.inspect.custom");

// ---------------------------------------------------------------------------------------------
// Bytes: Uint8Arrays, to and from text, hex and base64.

const utf8 = (s) => {
  s = String(s);
  const out = new Uint8Array(s.length * 3);
  let n = 0;
  for (let i = 0; i < s.length; i++) {
    let c = s.charCodeAt(i);
    if (c >= 0xd800 && c < 0xdc00 && i + 1 < s.length) {
      const d = s.charCodeAt(i + 1);
      if (d >= 0xdc00 && d < 0xe000) {
        c = 0x10000 + ((c - 0xd800) << 10) + (d - 0xdc00);
        i++;
      } else c = 0xfffd;
    } else if (c >= 0xd800 && c < 0xe000) c = 0xfffd;
    if (c < 0x80) out[n++] = c;
    else if (c < 0x800) (out[n++] = 0xc0 | (c >> 6)), (out[n++] = 0x80 | (c & 63));
    else if (c < 0x10000) (out[n++] = 0xe0 | (c >> 12)), (out[n++] = 0x80 | ((c >> 6) & 63)), (out[n++] = 0x80 | (c & 63));
    else (out[n++] = 0xf0 | (c >> 18)), (out[n++] = 0x80 | ((c >> 12) & 63)), (out[n++] = 0x80 | ((c >> 6) & 63)), (out[n++] = 0x80 | (c & 63));
  }
  return out.slice(0, n);
};
const fromCodes = (codes) => {
  let s = "";
  for (let i = 0; i < codes.length; i += 8192) s += String.fromCharCode.apply(null, codes.slice(i, i + 8192));
  return s;
};
const fromUtf8 = (b, fatal = false) => {
  const units = [];
  const bad = () => {
    if (fatal) throw new TypeError("The encoded data was not valid utf-8.");
    units.push(0xfffd);
  };
  for (let i = 0; i < b.length; ) {
    const c = b[i];
    if (c < 0x80) {
      units.push(c);
      i++;
      continue;
    }
    const need = c >= 0xc2 && c < 0xe0 ? 1 : c >= 0xe0 && c < 0xf0 ? 2 : c >= 0xf0 && c < 0xf5 ? 3 : 0;
    if (!need) {
      bad();
      i++;
      continue;
    }
    let n = c & (need === 1 ? 31 : need === 2 ? 15 : 7);
    let j = 1;
    for (; j <= need; j++) {
      const d = b[i + j];
      if (d === undefined || (d & 0xc0) !== 0x80) break;
      // The second byte's range rules out overlong and surrogate forms.
      if (j === 1 && ((c === 0xe0 && d < 0xa0) || (c === 0xed && d > 0x9f) || (c === 0xf0 && d < 0x90) || (c === 0xf4 && d > 0x8f))) break;
      n = (n << 6) | (d & 63);
    }
    if (j <= need) {
      bad();
      i += Math.max(1, j);
      continue;
    }
    if (n >= 0x10000) units.push(0xd800 + ((n - 0x10000) >> 10), 0xdc00 + ((n - 0x10000) & 1023));
    else units.push(n);
    i += need + 1;
  }
  return fromCodes(units);
};
const HEX = Array.from({ length: 256 }, (_, i) => i.toString(16).padStart(2, "0"));
const toHex = (b) => {
  let s = "";
  for (let i = 0; i < b.length; i++) s += HEX[b[i]];
  return s;
};
const fromHex = (s) => {
  s = String(s);
  const n = s.length >> 1;
  const out = new Uint8Array(n);
  let i = 0;
  for (; i < n; i++) {
    const v = parseInt(s.substr(i * 2, 2), 16);
    if (Number.isNaN(v)) break;
    out[i] = v;
  }
  return i < n ? out.slice(0, i) : out;
};
const latin = (b) => fromCodes(Array.from(b));
const toBase64 = (b, url) => {
  const s = btoa(latin(b));
  return url ? s.replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "") : s;
};
const fromBase64 = (s) => {
  let t = String(s).replace(/-/g, "+").replace(/_/g, "/").replace(/[^A-Za-z0-9+/]/g, "");
  while (t.length % 4) t += "=";
  if (t.length % 4 === 1) t = t.slice(0, -1);
  try {
    return Uint8Array.from(atob(t), (c) => c.charCodeAt(0));
  } catch {
    return new Uint8Array(0);
  }
};
const fromUtf16 = (b) => {
  const units = [];
  for (let i = 0; i + 1 < b.length; i += 2) units.push(b[i] | (b[i + 1] << 8));
  return fromCodes(units);
};
const toUtf16 = (s) => {
  s = String(s);
  const out = new Uint8Array(s.length * 2);
  for (let i = 0; i < s.length; i++) (out[i * 2] = s.charCodeAt(i) & 255), (out[i * 2 + 1] = s.charCodeAt(i) >> 8);
  return out;
};
const encodings = {
  utf8: "utf8", "utf-8": "utf8", hex: "hex", base64: "base64", base64url: "base64url",
  latin1: "latin1", binary: "latin1", ascii: "ascii", ucs2: "utf16le", "ucs-2": "utf16le",
  utf16le: "utf16le", "utf-16le": "utf16le",
};
const encodingOf = (e = "utf8") => {
  const got = encodings[String(e).toLowerCase()];
  if (!got) throw new TypeError(`Unknown encoding: ${e}`);
  return got;
};
// Text, or bytes of any kind, as a Uint8Array.
const bytes = (s, encoding = "utf8") => {
  if (s instanceof Uint8Array) return s;
  if (s instanceof ArrayBuffer) return new Uint8Array(s);
  if (ArrayBuffer.isView(s)) return new Uint8Array(s.buffer, s.byteOffset, s.byteLength);
  if (Array.isArray(s)) return Uint8Array.from(s);
  switch (encodingOf(encoding)) {
    case "hex": return fromHex(s);
    case "base64": case "base64url": return fromBase64(s);
    case "latin1": return Uint8Array.from(String(s), (c) => c.charCodeAt(0) & 255);
    case "ascii": return Uint8Array.from(String(s), (c) => c.charCodeAt(0) & 127);
    case "utf16le": return toUtf16(s);
    default: return utf8(s);
  }
};
const words = (b, encoding = "utf8") => {
  switch (encodingOf(encoding)) {
    case "hex": return toHex(b);
    case "base64": return toBase64(b, false);
    case "base64url": return toBase64(b, true);
    case "latin1": return latin(b);
    case "ascii": return fromCodes(Array.from(b, (x) => x & 127));
    case "utf16le": return fromUtf16(b);
    default: return fromUtf8(b);
  }
};
const join = (parts) => {
  let n = 0;
  for (const p of parts) n += p.length;
  const all = new Uint8Array(n);
  let at = 0;
  for (const p of parts) all.set(p, at), (at += p.length);
  return all;
};
const buffer = (b) => b.buffer.slice(b.byteOffset, b.byteOffset + b.byteLength);

class TextEncoder {
  get encoding() { return "utf-8"; }
  encode(s = "") { return utf8(s); }
  encodeInto(s, into) {
    const b = utf8(s);
    let n = Math.min(b.length, into.length);
    // Not past the start of a character that doesn't fit.
    while (n < b.length && n > 0 && (b[n] & 0xc0) === 0x80) n--;
    into.set(b.subarray(0, n));
    return { read: fromUtf8(b.subarray(0, n)).length, written: n };
  }
}
const LABELS = {
  "utf-8": "utf-8", utf8: "utf-8", "unicode-1-1-utf-8": "utf-8",
  "utf-16le": "utf-16le", "utf-16": "utf-16le",
  latin1: "windows-1252", "iso-8859-1": "windows-1252", "windows-1252": "windows-1252", ascii: "windows-1252", "us-ascii": "windows-1252",
};
class TextDecoder {
  #e; #fatal; #bom;
  constructor(label = "utf-8", o = {}) {
    const e = LABELS[String(label).trim().toLowerCase()];
    if (!e) throw new RangeError(`The "${label}" encoding is not supported.`);
    this.#e = e;
    this.#fatal = !!o.fatal;
    this.#bom = !!o.ignoreBOM;
  }
  get encoding() { return this.#e; }
  get fatal() { return this.#fatal; }
  get ignoreBOM() { return this.#bom; }
  decode(b) {
    if (b == null) return "";
    b = bytes(b);
    if (this.#e === "utf-16le") return fromUtf16(!this.#bom && b[0] === 0xff && b[1] === 0xfe ? b.subarray(2) : b);
    if (this.#e === "windows-1252") return latin(b);
    if (!this.#bom && b[0] === 0xef && b[1] === 0xbb && b[2] === 0xbf) b = b.subarray(3);
    return fromUtf8(b, this.#fatal);
  }
}

// ---------------------------------------------------------------------------------------------
// Values shown as Bun shows them, compared and copied.

const named = (v) => {
  const p = Object.getPrototypeOf(v);
  if (p === null) return "[Object: null prototype] ";
  const c = p.constructor?.name;
  return c && c !== "Object" ? `${c} ` : "";
};
const inspect = (v, depth = 0, seen = new Set()) => {
  if (typeof v === "string") return depth ? JSON.stringify(v) : v;
  if (typeof v === "function") return v.toString().startsWith("class") ? `[class ${v.name || "(anonymous)"}]` : `[Function: ${v.name || "(anonymous)"}]`;
  if (typeof v === "bigint") return `${v}n`;
  if (typeof v === "symbol") return v.toString();
  if (v === null || typeof v !== "object") return Object.is(v, -0) ? "-0" : String(v);
  if (typeof v[custom] === "function") {
    const got = v[custom](2 - depth, { stylize: (s) => s }, inspect);
    return typeof got === "string" ? got : inspect(got, depth, seen);
  }
  if (seen.has(v)) return "[Circular]";
  if (v instanceof Date) return Number.isNaN(v.getTime()) ? "Invalid Date" : v.toISOString();
  if (v instanceof RegExp) return String(v);
  if (v instanceof Error) return v.stack ? `${v.name}: ${v.message}` : String(v);
  if (v instanceof Promise) return "Promise { }";
  if (v instanceof WeakMap || v instanceof WeakSet) return `${v.constructor.name} { <items unknown> }`;
  if (v instanceof ArrayBuffer) return `ArrayBuffer(${v.byteLength}) ${inspect(new Uint8Array(v), depth, seen)}`;
  if (depth > 2) return Array.isArray(v) ? "[Array]" : `[${named(v).trim() || "Object"}]`;
  seen.add(v);
  const inner = (x) => inspect(x, depth + 1, seen);
  const many = (items, more) => (more > 0 ? [...items, `... ${more} more item${more > 1 ? "s" : ""}`] : items);
  let out;
  if (Array.isArray(v)) {
    const items = many(v.slice(0, 100).map(inner), v.length - 100);
    const keys = Object.keys(v).filter((k) => !/^\d+$/.test(k));
    items.push(...keys.map((k) => `${k}: ${inner(v[k])}`));
    out = items.length ? `[ ${items.join(", ")} ]` : "[]";
  } else if (ArrayBuffer.isView(v) && !(v instanceof DataView)) {
    const items = many(Array.from(v.subarray(0, 100), inner), v.length - 100);
    out = `${v.constructor.name}(${v.length}) [ ${items.join(", ")} ]`.replace("[  ]", "[]");
  } else if (v instanceof Map) {
    out = `Map(${v.size}) { ${[...v].map(([k, x]) => `${inner(k)} => ${inner(x)}`).join(", ")} }`.replace("{  }", "{}");
  } else if (v instanceof Set) {
    out = `Set(${v.size}) { ${[...v].map(inner).join(", ")} }`.replace("{  }", "{}");
  } else {
    const key = (k) => (/^[A-Za-z_$][\w$]*$/.test(k) ? k : JSON.stringify(k));
    const items = Object.keys(v).map((k) => `${key(k)}: ${inner(v[k])}`);
    out = `${named(v)}${items.length ? `{ ${items.join(", ")} }` : "{}"}`;
  }
  seen.delete(v);
  return out;
};
inspect.custom = custom;

const deepEquals = (a, b, strict = false) => {
  if (Object.is(a, b)) return true;
  if (!strict && a == b && (typeof a !== "object" || a === null) && (typeof b !== "object" || b === null)) return true;
  if (typeof a !== "object" || typeof b !== "object" || a === null || b === null) return false;
  if (Object.getPrototypeOf(a) !== Object.getPrototypeOf(b)) return false;
  if (a instanceof Date) return a.getTime() === b.getTime();
  if (a instanceof RegExp) return String(a) === String(b);
  if (ArrayBuffer.isView(a)) return a.length === b.length && Array.prototype.every.call(a, (x, i) => Object.is(x, b[i]));
  if (a instanceof Map || a instanceof Set) {
    if (a.size !== b.size) return false;
    if (a instanceof Set) return [...a].every((x) => b.has(x) || [...b].some((y) => deepEquals(x, y, strict)));
    return [...a].every(([k, x]) => b.has(k) && deepEquals(x, b.get(k), strict));
  }
  const ka = Object.keys(a), kb = Object.keys(b);
  return ka.length === kb.length && ka.every((k) => own(b, k) && deepEquals(a[k], b[k], strict));
};
const structuredClone = (v) => {
  const seen = new Map();
  const c = (x) => {
    if (typeof x === "function" || typeof x === "symbol") throw new DOMException(`${String(x)} could not be cloned.`, "DataCloneError");
    if (x === null || typeof x !== "object") return x;
    if (seen.has(x)) return seen.get(x);
    if (x instanceof Date) return new Date(x.getTime());
    if (x instanceof RegExp) return new RegExp(x.source, x.flags);
    if (x instanceof ArrayBuffer) return x.slice(0);
    if (ArrayBuffer.isView(x)) return new x.constructor(x.buffer.slice(x.byteOffset, x.byteOffset + x.byteLength));
    if (x instanceof Error) {
      const e = new (G[x.name] ?? Error)(x.message);
      e.stack = x.stack;
      return e;
    }
    if (x instanceof Blob) return x.slice(0, x.size, x.type);
    if (x instanceof Map) { const m = new Map(); seen.set(x, m); for (const [k, y] of x) m.set(c(k), c(y)); return m; }
    if (x instanceof Set) { const s = new Set(); seen.set(x, s); for (const y of x) s.add(c(y)); return s; }
    const o = Array.isArray(x) ? [] : {};
    seen.set(x, o);
    for (const k of Object.keys(x)) o[k] = c(x[k]);
    return o;
  };
  return c(v);
};

// ---------------------------------------------------------------------------------------------
// The console: what's logged is the script's, shown under Script.

const logs = [];
const format = (...a) => {
  if (typeof a[0] !== "string" || !a[0].includes("%")) return a.map((v) => inspect(v)).join(" ");
  let i = 1;
  const first = a[0].replace(/%([sdifjoOc%])/g, (all, k) => {
    if (k === "%") return "%";
    if (i >= a.length) return all;
    const v = a[i++];
    switch (k) {
      case "s": return typeof v === "string" ? v : inspect(v, 1);
      case "d": case "i": return typeof v === "bigint" ? `${v}n` : String(k === "i" ? Math.trunc(Number(v)) : Number(v));
      case "f": return String(Number(v));
      case "j": try { return JSON.stringify(v); } catch { return "[Circular]"; }
      case "c": return "";
      default: return inspect(v);
    }
  });
  return [first, ...a.slice(i).map((v) => inspect(v))].join(" ");
};
let indent = "";
const log = (...a) => void logs.push(indent + format(...a));
const counts = new Map();
const started = new Map();
const console = {
  log, info: log, warn: log, error: log, debug: log, trace: log,
  dir: (v) => log(inspect(v)),
  assert: (ok, ...a) => { if (!ok) log(...(a.length ? ["Assertion failed:", ...a] : ["Assertion failed"])); },
  count: (label = "default") => { counts.set(label, (counts.get(label) ?? 0) + 1); log(`${label}: ${counts.get(label)}`); },
  countReset: (label = "default") => void counts.delete(label),
  time: (label = "default") => void started.set(label, now()),
  timeLog: (label = "default", ...a) => log(`${label}: ${(now() - (started.get(label) ?? now())).toFixed(3)}ms`, ...a),
  timeEnd: (label = "default") => { console.timeLog(label); started.delete(label); },
  group: (...a) => { if (a.length) log(...a); indent += "  "; },
  groupCollapsed: (...a) => console.group(...a),
  groupEnd: () => void (indent = indent.slice(2)),
  table: (v) => log(inspect(v)),
};

// ---------------------------------------------------------------------------------------------
// Time: timers Ferry waits for when nothing else is left to run (`js.rs`), and the clock.

const now = () => ferry.clock() * 1000;
const timers = new Map();
let timerIds = 0;
const later = (f, ms, args, every) => {
  if (typeof f !== "function") throw new TypeError("The callback must be a function.");
  const id = ++timerIds;
  const wait = Math.max(every ? 1 : 0, Number(ms) || 0);
  const again = () => timers.set(id, { at: now() + wait, run: () => { if (every) again(); f(...args); } });
  again();
  return id;
};
const setTimeout = (f, ms = 0, ...args) => later(f, ms, args, false);
const setInterval = (f, ms = 0, ...args) => later(f, ms, args, true);
const clearTimeout = (id) => void timers.delete(typeof id === "object" && id ? id.id : id);
const setImmediate = (f, ...args) => later(f, 0, args, false);
const queueMicrotask = (f) => void Promise.resolve().then(f);
G.__timers = {
  // How long until the next timer is due, in milliseconds; -1 without one.
  next: () => {
    let first = null;
    for (const t of timers.values()) if (!first || t.at < first.at) first = t;
    return first ? Math.max(0, first.at - now()) : -1;
  },
  fire: () => {
    let first = null;
    for (const [id, t] of timers) if (!first || t.at < first[1].at) first = [id, t];
    if (!first) return;
    timers.delete(first[0]);
    first[1].run();
  },
};
const performance = {
  now,
  timeOrigin: Date.now(),
  mark: (name) => ({ name, entryType: "mark", startTime: now(), duration: 0 }),
  measure: (name) => ({ name, entryType: "measure", startTime: 0, duration: now() }),
  toJSON: () => ({ timeOrigin: performance.timeOrigin }),
};

// ---------------------------------------------------------------------------------------------
// Events, and aborting.

const CODES = {
  IndexSizeError: 1, HierarchyRequestError: 3, WrongDocumentError: 4, InvalidCharacterError: 5, NotFoundError: 8,
  NotSupportedError: 9, InvalidStateError: 11, SyntaxError: 12, InvalidAccessError: 15, TypeMismatchError: 17,
  SecurityError: 18, NetworkError: 19, AbortError: 20, QuotaExceededError: 22, TimeoutError: 23, DataCloneError: 25,
};
class DOMException extends Error {
  #name;
  constructor(message = "", name = "Error") {
    super(message);
    this.#name = String(name);
  }
  get name() { return this.#name; }
  get code() { return CODES[this.#name] ?? 0; }
}
class Event {
  #type; #o; #prevented = false; #stopped = false;
  constructor(type, o = {}) {
    if (arguments.length === 0) throw new TypeError("An Event needs a type.");
    this.#type = String(type);
    this.#o = o;
    this.timeStamp = now();
    this.target = null;
    this.currentTarget = null;
  }
  get type() { return this.#type; }
  get bubbles() { return !!this.#o.bubbles; }
  get cancelable() { return !!this.#o.cancelable; }
  get defaultPrevented() { return this.#prevented; }
  preventDefault() { if (this.cancelable) this.#prevented = true; }
  stopPropagation() {}
  stopImmediatePropagation() { this.#stopped = true; }
  get [Symbol.for("ferry.stopped")]() { return this.#stopped; }
}
class CustomEvent extends Event {
  #detail;
  constructor(type, o = {}) { super(type, o); this.#detail = o.detail ?? null; }
  get detail() { return this.#detail; }
}
class EventTarget {
  #all = new Map();
  addEventListener(type, f, o = {}) {
    if (!f) return;
    const once = typeof o === "object" && !!o.once;
    const list = this.#all.get(type) ?? [];
    if (list.some((l) => l.f === f)) return;
    list.push({ f, once });
    this.#all.set(type, list);
    o?.signal?.addEventListener?.("abort", () => this.removeEventListener(type, f));
  }
  removeEventListener(type, f) {
    const list = this.#all.get(type);
    if (list) this.#all.set(type, list.filter((l) => l.f !== f));
  }
  dispatchEvent(e) {
    e.target = this;
    e.currentTarget = this;
    const on = this[`on${e.type}`];
    if (typeof on === "function") on.call(this, e);
    for (const l of [...(this.#all.get(e.type) ?? [])]) {
      if (l.once) this.removeEventListener(e.type, l.f);
      typeof l.f === "function" ? l.f.call(this, e) : l.f.handleEvent(e);
      if (e[Symbol.for("ferry.stopped")]) break;
    }
    return !e.defaultPrevented;
  }
}
const ABORT = Symbol("abort");
class AbortSignal extends EventTarget {
  #aborted = false; #reason;
  constructor(key) {
    if (key !== ABORT) throw new TypeError("Illegal constructor");
    super();
    this.onabort = null;
  }
  get aborted() { return this.#aborted; }
  get reason() { return this.#reason; }
  throwIfAborted() { if (this.#aborted) throw this.#reason; }
  [ABORT](reason) {
    if (this.#aborted) return;
    this.#aborted = true;
    this.#reason = reason === undefined ? new DOMException("This operation was aborted", "AbortError") : reason;
    this.dispatchEvent(new Event("abort"));
  }
  static abort(reason) {
    const s = new AbortSignal(ABORT);
    s[ABORT](reason);
    return s;
  }
  static timeout(ms) {
    const s = new AbortSignal(ABORT);
    setTimeout(() => s[ABORT](new DOMException("The operation timed out.", "TimeoutError")), ms);
    return s;
  }
  static any(list) {
    const s = new AbortSignal(ABORT);
    for (const one of list) {
      if (one.aborted) return AbortSignal.abort(one.reason);
      one.addEventListener("abort", () => s[ABORT](one.reason));
    }
    return s;
  }
}
class AbortController {
  #signal = new AbortSignal(ABORT);
  get signal() { return this.#signal; }
  abort(reason) { this.#signal[ABORT](reason); }
}

// ---------------------------------------------------------------------------------------------
// URLs, read as browsers read them (the url crate, in `js.rs`).

const urlAsk = (op, a) => asked(ferry.url, op, a, (m) => new TypeError(m));
const formEncode = (s) =>
  encodeURIComponent(s).replace(/[!'()~]/g, (c) => "%" + c.charCodeAt(0).toString(16).toUpperCase()).replace(/%20/g, "+");
const formDecode = (s) => {
  const b = [];
  const t = String(s).replace(/\+/g, " ");
  const raw = utf8(t);
  for (let i = 0; i < raw.length; i++) {
    if (raw[i] === 37 && i + 2 < raw.length) {
      const v = parseInt(String.fromCharCode(raw[i + 1], raw[i + 2]), 16);
      if (!Number.isNaN(v) && /^[0-9a-fA-F]{2}$/.test(String.fromCharCode(raw[i + 1], raw[i + 2]))) {
        b.push(v);
        i += 2;
        continue;
      }
    }
    b.push(raw[i]);
  }
  return fromUtf8(Uint8Array.from(b));
};
const PARAMS = Symbol("params");
class URLSearchParams {
  #list = [];
  #url = null;
  constructor(init = "") {
    if (init instanceof URLSearchParams) this.#list = init.#list.map((p) => [...p]);
    else if (typeof init === "object" && init !== null && typeof init[Symbol.iterator] === "function")
      this.#list = [...init].map((p) => {
        const pair = [...p];
        if (pair.length !== 2) throw new TypeError("Each pair needs a name and a value.");
        return pair.map(String);
      });
    else if (typeof init === "object" && init !== null) this.#list = Object.entries(init).map(([k, v]) => [k, String(v)]);
    else this.#read(String(init));
  }
  #read(s) {
    this.#list = [];
    for (const p of s.replace(/^\?/, "").split("&")) {
      if (!p) continue;
      const at = p.indexOf("=");
      this.#list.push(at < 0 ? [formDecode(p), ""] : [formDecode(p.slice(0, at)), formDecode(p.slice(at + 1))]);
    }
  }
  #changed() { if (this.#url) this.#url[PARAMS](this.toString()); }
  [PARAMS](url, search) { this.#url = url; this.#read(search); return this; }
  get size() { return this.#list.length; }
  append(k, v) { this.#list.push([String(k), String(v)]); this.#changed(); }
  set(k, v) {
    k = String(k);
    const at = this.#list.findIndex(([n]) => n === k);
    if (at < 0) this.#list.push([k, String(v)]);
    else (this.#list[at][1] = String(v)), (this.#list = this.#list.filter(([n], i) => n !== k || i === at));
    this.#changed();
  }
  get(k) { return this.#list.find(([n]) => n === String(k))?.[1] ?? null; }
  getAll(k) { return this.#list.filter(([n]) => n === String(k)).map(([, v]) => v); }
  has(k, v) { return this.#list.some(([n, x]) => n === String(k) && (v === undefined || x === String(v))); }
  delete(k, v) { this.#list = this.#list.filter(([n, x]) => n !== String(k) || (v !== undefined && x !== String(v))); this.#changed(); }
  sort() { this.#list.sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)); this.#changed(); }
  entries() { return this.#list.map((p) => [...p])[Symbol.iterator](); }
  keys() { return this.#list.map(([k]) => k)[Symbol.iterator](); }
  values() { return this.#list.map(([, v]) => v)[Symbol.iterator](); }
  [Symbol.iterator]() { return this.entries(); }
  forEach(f, that) { for (const [k, v] of this.#list) f.call(that, v, k, this); }
  toString() { return this.#list.map(([k, v]) => `${formEncode(k)}=${formEncode(v)}`).join("&"); }
  [custom]() { return `URLSearchParams { ${this.#list.map(([k, v]) => `${JSON.stringify(k)} => ${JSON.stringify(v)}`).join(", ")} }`.replace("{  }", "{}"); }
}
const PARTS = ["href", "origin", "protocol", "username", "password", "host", "hostname", "port", "pathname", "search", "hash"];
class URL {
  #s; #q = null;
  constructor(url, base) {
    if (arguments.length === 0) throw new TypeError("URL needs a url.");
    this.#s = urlAsk("parse", { input: String(url), base: base === undefined ? null : String(base) });
  }
  static canParse(url, base) { try { new URL(url, base); return true; } catch { return false; } }
  static parse(url, base) { try { return new URL(url, base); } catch { return null; } }
  #set(part, v) {
    this.#s = urlAsk("set", { href: this.#s.href, part, value: String(v) });
    if (this.#q && (part === "search" || part === "href")) this.#q[PARAMS](this, this.#s.search);
  }
  [PARAMS](search) { this.#s = urlAsk("set", { href: this.#s.href, part: "search", value: search }); }
  get searchParams() { return (this.#q ??= new URLSearchParams()[PARAMS](this, this.#s.search)); }
  toString() { return this.#s.href; }
  toJSON() { return this.#s.href; }
  [custom]() { return `URL { ${PARTS.map((k) => `${k}: ${JSON.stringify(this.#s[k])}`).join(", ")} }`; }
  static createObjectURL() { throw new DOMException("A script has no object URLs.", "NotSupportedError"); }
  static revokeObjectURL() {}
  static {
    for (const k of PARTS)
      Object.defineProperty(URL.prototype, k, {
        get() { return this.#s[k]; },
        set: k === "origin" ? undefined : function (v) { this.#set(k, v); },
        enumerable: true, configurable: true,
      });
  }
}

// ---------------------------------------------------------------------------------------------
// Headers, bodies, Request, Response, fetch.

const pairsOf = (h) =>
  h == null ? []
  : h instanceof Headers ? [...h]
  : typeof h[Symbol.iterator] === "function" ? [...h].map((p) => [...p].map(String))
  : Object.entries(h).map(([k, v]) => [k, String(v)]);
class Headers {
  #list = [];
  constructor(h) {
    for (const [k, v] of pairsOf(h)) this.append(k, v);
  }
  #check(n) {
    if (!/^[!#$%&'*+\-.^_`|~0-9A-Za-z]+$/.test(n)) throw new TypeError(`Invalid header name: ${n}`);
    return n;
  }
  get(n) {
    n = String(n).toLowerCase();
    const all = this.#list.filter(([k]) => k === n).map(([, v]) => v);
    return all.length ? all.join(", ") : null;
  }
  getSetCookie() { return this.#list.filter(([k]) => k === "set-cookie").map(([, v]) => v); }
  has(n) { return this.#list.some(([k]) => k === String(n).toLowerCase()); }
  set(n, v) {
    n = this.#check(String(n)).toLowerCase();
    this.#list = this.#list.filter(([k]) => k !== n);
    this.#list.push([n, String(v).trim()]);
  }
  append(n, v) { this.#list.push([this.#check(String(n)).toLowerCase(), String(v).trim()]); }
  delete(n) { this.#list = this.#list.filter(([k]) => k !== String(n).toLowerCase()); }
  entries() {
    const names = [...new Set(this.#list.map(([k]) => k))].sort();
    const out = [];
    for (const k of names) {
      if (k === "set-cookie") for (const v of this.getSetCookie()) out.push([k, v]);
      else out.push([k, this.get(k)]);
    }
    return out[Symbol.iterator]();
  }
  keys() { return [...this.entries()].map(([k]) => k)[Symbol.iterator](); }
  values() { return [...this.entries()].map(([, v]) => v)[Symbol.iterator](); }
  [Symbol.iterator]() { return this.entries(); }
  forEach(f, that) { for (const [k, v] of this.entries()) f.call(that, v, k, this); }
  toJSON() { return Object.fromEntries(this.entries()); }
  get count() { return this.#list.length; }
  [custom]() { return `Headers ${inspect(Object.fromEntries(this.entries()), 1)}`; }
}
class Blob {
  #b; #type;
  constructor(parts = [], o = {}) {
    this.#b = join([...parts].map((p) => (p instanceof Blob ? p.#b : typeof p === "string" ? utf8(p) : bytes(p))));
    this.#type = /^[\x20-\x7e]*$/.test(o.type ?? "") ? String(o.type ?? "").toLowerCase() : "";
  }
  get size() { return this.#b.length; }
  get type() { return this.#type; }
  async text() { return fromUtf8(this.#b); }
  async arrayBuffer() { return buffer(this.#b); }
  async bytes() { return this.#b.slice(); }
  slice(start = 0, end = this.#b.length, type = "") { return new Blob([this.#b.slice(start, end)], { type }); }
  stream() { throw new DOMException("A script has no streams.", "NotSupportedError"); }
  get [Symbol.toStringTag]() { return "Blob"; }
  [custom]() { return `Blob (${this.size} bytes)`; }
}
class File extends Blob {
  #name; #when;
  constructor(parts, name, o = {}) {
    super(parts, o);
    this.#name = String(name);
    this.#when = o.lastModified ?? Date.now();
  }
  get name() { return this.#name; }
  get lastModified() { return this.#when; }
  get [Symbol.toStringTag]() { return "File"; }
}
class FormData {
  #list = [];
  #entry(n, v, file) {
    if (v instanceof Blob) {
      const name = file ?? (v instanceof File ? v.name : "blob");
      v = v instanceof File && file === undefined ? v : new File([v], name, { type: v.type });
    } else v = String(v);
    return [String(n), v];
  }
  append(n, v, file) { this.#list.push(this.#entry(n, v, file)); }
  set(n, v, file) {
    const e = this.#entry(n, v, file);
    const at = this.#list.findIndex(([k]) => k === e[0]);
    if (at < 0) this.#list.push(e);
    else (this.#list[at] = e), (this.#list = this.#list.filter(([k], i) => k !== e[0] || i === at));
  }
  get(n) { return this.#list.find(([k]) => k === String(n))?.[1] ?? null; }
  getAll(n) { return this.#list.filter(([k]) => k === String(n)).map(([, v]) => v); }
  has(n) { return this.#list.some(([k]) => k === String(n)); }
  delete(n) { this.#list = this.#list.filter(([k]) => k !== String(n)); }
  entries() { return this.#list.map((p) => [...p])[Symbol.iterator](); }
  keys() { return this.#list.map(([k]) => k)[Symbol.iterator](); }
  values() { return this.#list.map(([, v]) => v)[Symbol.iterator](); }
  [Symbol.iterator]() { return this.entries(); }
  forEach(f, that) { for (const [k, v] of this.#list) f.call(that, v, k, this); }
}
// A body as bytes and the type it says it is.
const bodyOf = async (b) => {
  if (b == null) return [null, null];
  if (typeof b === "string") return [utf8(b), "text/plain;charset=UTF-8"];
  if (b instanceof URLSearchParams) return [utf8(b.toString()), "application/x-www-form-urlencoded;charset=UTF-8"];
  if (b instanceof Blob) return [await b.bytes(), b.type || null];
  if (b instanceof ArrayBuffer || ArrayBuffer.isView(b)) return [bytes(b).slice(), null];
  if (b instanceof FormData) {
    const line = "----FerryFormBoundary" + toHex(random(12));
    const parts = [];
    const q = (s) => s.replace(/"/g, "%22").replace(/\r/g, "%0D").replace(/\n/g, "%0A");
    for (const [k, v] of b) {
      if (typeof v === "string") parts.push(utf8(`--${line}\r\nContent-Disposition: form-data; name="${q(k)}"\r\n\r\n${v}\r\n`));
      else {
        parts.push(utf8(`--${line}\r\nContent-Disposition: form-data; name="${q(k)}"; filename="${q(v.name)}"\r\nContent-Type: ${v.type || "application/octet-stream"}\r\n\r\n`));
        parts.push(await v.bytes(), utf8("\r\n"));
      }
    }
    parts.push(utf8(`--${line}--\r\n`));
    return [join(parts), `multipart/form-data; boundary=${line}`];
  }
  return [utf8(String(b)), "text/plain;charset=UTF-8"];
};
const readForm = (text, type) => {
  const f = new FormData();
  if (/^application\/x-www-form-urlencoded/i.test(type ?? "")) {
    for (const [k, v] of new URLSearchParams(text)) f.append(k, v);
    return f;
  }
  const line = /boundary="?([^";]+)"?/i.exec(type ?? "")?.[1];
  if (!line) throw new TypeError("The body isn't a form.");
  for (const part of text.split(`--${line}`).slice(1)) {
    if (part.startsWith("--")) break;
    const [head, ...rest] = part.replace(/^\r\n/, "").split("\r\n\r\n");
    const body = rest.join("\r\n\r\n").replace(/\r\n$/, "");
    const name = /name="([^"]*)"/i.exec(head)?.[1] ?? "";
    const file = /filename="([^"]*)"/i.exec(head)?.[1];
    const kind = /content-type:\s*([^\r\n]+)/i.exec(head)?.[1] ?? "";
    f.append(name, file === undefined ? body : new File([body], file, { type: kind }));
  }
  return f;
};
const BODY = Symbol("body");
class Body {
  #b = null; #used = false;
  [BODY](b) { this.#b = b; }
  get bodyUsed() { return this.#used; }
  get body() { return null; }
  #take() {
    if (this.#used) throw new TypeError("The body has already been read.");
    this.#used = true;
    return this.#b ?? new Uint8Array(0);
  }
  async bytes() { return this.#take().slice(); }
  async arrayBuffer() { return buffer(this.#take()); }
  async text() { return fromUtf8(this.#take()); }
  async json() { return JSON.parse(await this.text()); }
  async blob() { return new Blob([this.#take()], { type: this.headers.get("content-type") ?? "" }); }
  async formData() { return readForm(await this.text(), this.headers.get("content-type")); }
  get [Symbol.for("ferry.raw")]() { return this.#b; }
}
const METHODS = ["DELETE", "GET", "HEAD", "OPTIONS", "POST", "PUT", "PATCH"];
class Request extends Body {
  #url; #method; #headers; #signal; #o;
  constructor(input, o = {}) {
    super();
    const from = input instanceof Request ? input : null;
    this.#url = from ? from.url : new URL(String(input)).href;
    const m = String(o.method ?? from?.method ?? "GET");
    this.#method = METHODS.includes(m.toUpperCase()) ? m.toUpperCase() : m;
    this.#headers = new Headers(o.headers ?? from?.headers);
    this.#signal = o.signal ?? from?.signal ?? new AbortController().signal;
    this.#o = o;
    const body = o.body !== undefined ? o.body : from?.[Symbol.for("ferry.raw")] ?? null;
    if (body != null && (this.#method === "GET" || this.#method === "HEAD")) throw new TypeError("A GET or HEAD request has no body.");
    this[Symbol.for("ferry.pending")] = bodyOf(body).then(([b, type]) => {
      this[BODY](b);
      if (type && !this.#headers.has("content-type")) this.#headers.set("content-type", type);
    });
  }
  get url() { return this.#url; }
  get method() { return this.#method; }
  get headers() { return this.#headers; }
  get signal() { return this.#signal; }
  get redirect() { return this.#o.redirect ?? "follow"; }
  get credentials() { return "same-origin"; }
  get mode() { return "cors"; }
  get cache() { return "default"; }
  clone() { return new Request(this); }
  async text() { await this[Symbol.for("ferry.pending")]; return super.text(); }
  async bytes() { await this[Symbol.for("ferry.pending")]; return super.bytes(); }
  async arrayBuffer() { await this[Symbol.for("ferry.pending")]; return super.arrayBuffer(); }
}
class Response extends Body {
  #status; #reason; #headers; #url = ""; #type = "default";
  constructor(body = null, o = {}) {
    super();
    this.#status = o.status ?? 200;
    if (this.#status < 200 || this.#status > 599) throw new RangeError(`Invalid status: ${this.#status}`);
    this.#reason = String(o.statusText ?? "");
    this.#headers = new Headers(o.headers);
    if (typeof body === "string" || body == null) {
      this[BODY](body == null ? null : utf8(body));
      if (typeof body === "string" && !this.#headers.has("content-type")) this.#headers.set("content-type", "text/plain;charset=UTF-8");
    } else {
      const ready = bodyOf(body);
      this[Symbol.for("ferry.pending")] = ready.then(([b, type]) => {
        this[BODY](b);
        if (type && !this.#headers.has("content-type")) this.#headers.set("content-type", type);
      });
    }
  }
  [Symbol.for("ferry.answered")](url, type) { this.#url = url; this.#type = type; return this; }
  get status() { return this.#status; }
  get statusText() { return this.#reason; }
  get ok() { return this.#status >= 200 && this.#status < 300; }
  get headers() { return this.#headers; }
  get url() { return this.#url; }
  get type() { return this.#type; }
  get redirected() { return false; }
  clone() { return new Response(this[Symbol.for("ferry.raw")], { status: this.#status, statusText: this.#reason, headers: this.#headers })[Symbol.for("ferry.answered")](this.#url, this.#type); }
  async text() { await this[Symbol.for("ferry.pending")]; return super.text(); }
  async bytes() { await this[Symbol.for("ferry.pending")]; return super.bytes(); }
  async arrayBuffer() { await this[Symbol.for("ferry.pending")]; return super.arrayBuffer(); }
  async json() { await this[Symbol.for("ferry.pending")]; return super.json(); }
  static json(v, o = {}) {
    const h = new Headers(o.headers);
    if (!h.has("content-type")) h.set("content-type", "application/json");
    return new Response(JSON.stringify(v), { ...o, headers: h });
  }
  static error() { return new Response(null, { status: 200 })[Symbol.for("ferry.answered")]("", "error"); }
  static redirect(url, status = 302) { return new Response(null, { status, headers: { location: new URL(url).href } }); }
  [custom]() { return `Response (${this.#status} ${this.#reason}) { url: ${JSON.stringify(this.#url)}, headers: ${inspect(this.#headers, 1)} }`; }
}
// Sends a request through the runner (variables filled in, listed under Script).
let sender = null;
const fetch = async (input, o = {}) => {
  const r = input instanceof Request && Object.keys(o).length === 0 ? input : new Request(input, o);
  r.signal.throwIfAborted();
  if (!/^https?:/i.test(r.url)) throw new TypeError(`fetch sends http and https requests, not ${r.url}.`);
  const body = await r.bytes();
  let text = null;
  if (body.length || o.body != null) {
    try {
      text = fromUtf8(body, true);
    } catch {
      throw new TypeError("fetch sends text bodies here, and this one isn't UTF-8.");
    }
  }
  const got = await sender({ url: r.url, method: r.method, headers: [...r.headers], body: text });
  r.signal.throwIfAborted();
  const empty = [101, 204, 205, 304].includes(got.status) || r.method === "HEAD";
  const headers = new Headers();
  for (const [k, v] of got.headers) headers.append(k, v);
  return new Response(empty ? null : got.body, { status: Math.max(200, got.status), statusText: got.reason, headers })[
    Symbol.for("ferry.answered")
  ](r.url, "basic");
};

// ---------------------------------------------------------------------------------------------
// Random numbers, hashes and crypto.subtle (`subtle.rs`).

const random = (n) => fromHex(ferry.random(n));
const randomUUID = () => {
  const b = random(16);
  b[6] = (b[6] & 15) | 0x40;
  b[8] = (b[8] & 63) | 0x80;
  const h = toHex(b);
  return `${h.slice(0, 8)}-${h.slice(8, 12)}-${h.slice(12, 16)}-${h.slice(16, 20)}-${h.slice(20)}`;
};
const getRandomValues = (a) => {
  if (!ArrayBuffer.isView(a) || a instanceof Float32Array || a instanceof Float64Array || a instanceof DataView)
    throw new TypeError("getRandomValues takes an integer typed array.");
  if (a.byteLength > 65536) throw new DOMException("At most 65536 bytes can be asked for at once.", "QuotaExceededError");
  new Uint8Array(a.buffer, a.byteOffset, a.byteLength).set(random(a.byteLength));
  return a;
};
const digest = (algorithm, data, key = null) => fromHex(ferry.digest(algorithm, key === null ? null : toHex(key), toHex(data)));
const subtleAsk = (op, a) =>
  asked(ferry.subtle, op, a, (m) => {
    const at = m.indexOf(": ");
    return new DOMException(at > 0 ? m.slice(at + 2) : m, at > 0 ? m.slice(0, at) : "OperationError");
  });
const ALGS = [
  "AES-CBC", "AES-CTR", "AES-GCM", "AES-KW", "ECDH", "ECDSA", "Ed25519", "HKDF", "HMAC", "PBKDF2",
  "RSA-OAEP", "RSA-PSS", "RSASSA-PKCS1-v1_5", "SHA-1", "SHA-256", "SHA-384", "SHA-512",
];
const algorithm = (a) => {
  const o = typeof a === "string" ? { name: a } : { ...a };
  const name = ALGS.find((n) => n.toLowerCase() === String(o.name).toLowerCase());
  if (!name) throw new DOMException(`Unrecognized algorithm name: ${o.name}`, "NotSupportedError");
  o.name = name;
  if (o.hash !== undefined) o.hash = algorithm(o.hash);
  return o;
};
const KEY = new WeakMap();
class CryptoKey {
  constructor() { throw new TypeError("Illegal constructor"); }
  get [Symbol.toStringTag]() { return "CryptoKey"; }
  [custom]() { return `CryptoKey { type: "${this.type}", extractable: ${this.extractable}, algorithm: ${inspect(this.algorithm, 1)}, usages: ${inspect(this.usages, 1)} }`; }
}
const cryptoKey = (type, extractable, alg, usages, material) => {
  const k = Object.create(CryptoKey.prototype);
  Object.defineProperties(k, {
    type: { value: type, enumerable: true },
    extractable: { value: !!extractable, enumerable: true },
    algorithm: { value: Object.freeze(alg), enumerable: true },
    usages: { value: Object.freeze([...usages]), enumerable: true },
  });
  KEY.set(k, material);
  return k;
};
const material = (k, use, alg) => {
  const m = KEY.get(k);
  if (!m) throw new TypeError("That isn't a CryptoKey.");
  if (use && !k.usages.includes(use)) throw new DOMException(`The key isn't for ${use}.`, "InvalidAccessError");
  if (alg && k.algorithm.name !== alg) throw new DOMException(`The key is for ${k.algorithm.name}, not ${alg}.`, "InvalidAccessError");
  return m;
};
const keyAlg = (a, extra = {}) => {
  const out = { name: a.name, ...extra };
  if (a.hash) out.hash = { name: a.hash.name };
  return out;
};
const PRIVATE_USES = { ECDSA: ["sign"], Ed25519: ["sign"], "RSASSA-PKCS1-v1_5": ["sign"], "RSA-PSS": ["sign"], "RSA-OAEP": ["decrypt", "unwrapKey"], ECDH: ["deriveKey", "deriveBits"] };
const PUBLIC_USES = { ECDSA: ["verify"], Ed25519: ["verify"], "RSASSA-PKCS1-v1_5": ["verify"], "RSA-PSS": ["verify"], "RSA-OAEP": ["encrypt", "wrapKey"], ECDH: [] };
const hashBits = { "SHA-1": 512, "SHA-256": 512, "SHA-384": 1024, "SHA-512": 1024 };
const asBytes = (d) => {
  if (!(d instanceof ArrayBuffer || ArrayBuffer.isView(d))) throw new TypeError("crypto.subtle takes an ArrayBuffer or a typed array.");
  return bytes(d);
};
const madeKey = (a, extractable, usages, got) => {
  const extra = {};
  if (got.bits) extra.modulusLength = got.bits;
  if (got.exp) extra.publicExponent = fromHex(got.exp.length % 2 ? "0" + got.exp : got.exp);
  if (got.curve) extra.namedCurve = got.curve;
  if (a.name === "HMAC") extra.length = (got.der.length / 2) * 8;
  if (a.name.startsWith("AES")) extra.length = (got.der.length / 2) * 8;
  return cryptoKey(got.kind, extractable, keyAlg(a, extra), usages, { kind: got.kind, der: got.der, curve: got.curve });
};
const subtle = {
  async digest(a, data) {
    a = algorithm(a);
    if (!a.name.startsWith("SHA-")) throw new DOMException(`${a.name} isn't a hash.`, "NotSupportedError");
    return buffer(digest(a.name.replace("-", "").toLowerCase(), asBytes(data)));
  },
  async generateKey(a, extractable, usages) {
    a = algorithm(a);
    const got = subtleAsk("generate", {
      alg: a.name, hash: a.hash?.name, length: a.length, curve: a.namedCurve,
      bits: a.modulusLength, exp: a.publicExponent ? toHex(bytes(a.publicExponent)) : "",
    });
    if (got.secret) return madeKey(a, extractable, usages, { kind: "secret", der: got.secret });
    const pub = subtleAsk("import", { alg: a.name, format: "spki", data: got.public, curve: a.namedCurve });
    const priv = subtleAsk("import", { alg: a.name, format: "pkcs8", data: got.private, curve: a.namedCurve });
    return {
      publicKey: madeKey(a, true, usages.filter((u) => PUBLIC_USES[a.name]?.includes(u)), pub),
      privateKey: madeKey(a, extractable, usages.filter((u) => PRIVATE_USES[a.name]?.includes(u)), priv),
    };
  },
  async importKey(format, data, a, extractable, usages) {
    a = algorithm(a);
    const jwk = format === "jwk" ? data : null;
    if (jwk && a.name === "HMAC" && !a.hash && jwk.alg) a.hash = { name: `SHA-${jwk.alg.slice(2)}` };
    const got = subtleAsk("import", {
      alg: a.name, format, curve: a.namedCurve, jwk,
      data: jwk ? "" : toHex(asBytes(data)),
    });
    if (got.kind === "secret" && a.name === "HMAC" && a.length) got.der = got.der.slice(0, Math.ceil(a.length / 8) * 2);
    return madeKey(a, a.name === "PBKDF2" || a.name === "HKDF" ? false : extractable, usages, got);
  },
  async exportKey(format, k) {
    const m = material(k);
    if (!k.extractable) throw new DOMException("The key isn't extractable.", "InvalidAccessError");
    const got = subtleAsk("export", { alg: k.algorithm.name, format, key: m });
    if (format !== "jwk") return buffer(fromHex(got));
    const a = k.algorithm;
    const bits = a.hash?.name?.slice(4);
    const name = {
      HMAC: `HS${bits}`, "AES-GCM": `A${a.length}GCM`, "AES-CBC": `A${a.length}CBC`, "AES-CTR": `A${a.length}CTR`, "AES-KW": `A${a.length}KW`,
      "RSASSA-PKCS1-v1_5": `RS${bits}`, "RSA-PSS": `PS${bits}`, "RSA-OAEP": bits === "1" ? "RSA-OAEP" : `RSA-OAEP-${bits}`, Ed25519: "Ed25519",
    }[a.name];
    return { ...(name ? { alg: name } : {}), ...got, ext: true, key_ops: [...k.usages] };
  },
  async sign(a, k, data) {
    a = algorithm(a);
    const m = material(k, "sign", a.name);
    const hash = (a.hash ?? k.algorithm.hash)?.name;
    return buffer(fromHex(subtleAsk("sign", { alg: a.name, hash, saltLength: a.saltLength, key: m, data: toHex(asBytes(data)) })));
  },
  async verify(a, k, sig, data) {
    a = algorithm(a);
    const m = material(k, "verify", a.name);
    const hash = (a.hash ?? k.algorithm.hash)?.name;
    return subtleAsk("verify", { alg: a.name, hash, saltLength: a.saltLength, key: m, sig: toHex(asBytes(sig)), data: toHex(asBytes(data)) });
  },
  async encrypt(a, k, data) { return crypt("encrypt", a, k, data); },
  async decrypt(a, k, data) { return crypt("decrypt", a, k, data); },
  async deriveBits(a, k, length) {
    a = algorithm(a);
    const m = material(k, "deriveBits", a.name);
    return buffer(fromHex(derived(a, m, length)));
  },
  async deriveKey(a, k, to, extractable, usages) {
    a = algorithm(a);
    to = algorithm(to);
    const m = material(k, "deriveKey", a.name);
    const length = to.length ?? hashBits[to.hash?.name] ?? 256;
    const bits = derived(a, m, length);
    return subtle.importKey("raw", fromHex(bits), to, extractable, usages);
  },
  async wrapKey(format, k, wrapping, a) {
    const out = await subtle.exportKey(format, k);
    const data = format === "jwk" ? utf8(JSON.stringify(out)) : out;
    return crypt("encrypt", a, wrapping, data, "wrapKey");
  },
  async unwrapKey(format, data, wrapping, a, to, extractable, usages) {
    const raw = await crypt("decrypt", a, wrapping, data, "unwrapKey");
    return subtle.importKey(format, format === "jwk" ? JSON.parse(fromUtf8(bytes(raw))) : raw, to, extractable, usages);
  },
};
const derived = (a, m, length) =>
  subtleAsk("derive", {
    alg: a.name, hash: a.hash?.name, key: m, bits: length, iterations: a.iterations,
    salt: a.salt ? toHex(asBytes(a.salt)) : "", info: a.info ? toHex(asBytes(a.info)) : "",
    public: a.public ? material(a.public) : null,
  });
const crypt = (op, a, k, data, use = op) => {
  a = algorithm(a);
  const m = material(k, use, a.name);
  return buffer(fromHex(subtleAsk(op, {
    alg: a.name, key: m, data: toHex(asBytes(data)), hash: k.algorithm.hash?.name,
    iv: a.iv ? toHex(asBytes(a.iv)) : "", aad: a.additionalData ? toHex(asBytes(a.additionalData)) : "",
    tagLength: a.tagLength, counter: a.counter ? toHex(asBytes(a.counter)) : "", length: a.length,
    label: a.label ? toHex(asBytes(a.label)) : "",
  })));
};
const crypto = { randomUUID, getRandomValues, subtle };

// ---------------------------------------------------------------------------------------------
// Intl (`intl.rs`): ICU4X's data, as browsers have it.

const intlAsk = (op, a) => asked(ferry.intl, op, a, (m) => new RangeError(m));
const DEFAULT_LOCALE = "en-US";
const canonical = (locales) => {
  if (locales === undefined) return [];
  const list = typeof locales === "string" || locales instanceof Locale ? [locales] : [...Object(locales)];
  return intlAsk("locales", { list: list.map((l) => (l instanceof Locale ? l.toString() : typeof l === "string" ? l : (() => { throw new TypeError("A locale is a string."); })())) });
};
const localeOf = (locales) => canonical(locales)[0] ?? DEFAULT_LOCALE;
// A tag with Unicode keywords added ("nu-arab-hc-h12"), as its options give them.
const withKeys = (tag, keys) => {
  const ext = Object.entries(keys).filter(([, v]) => v != null).map(([k, v]) => `${k}-${v}`).join("-");
  if (!ext) return tag;
  return tag.includes("-u-") ? `${tag}-${ext}` : `${tag}-u-${ext}`;
};
const keyOf = (tag, k) => {
  const m = new RegExp(`-u-(?:.*-)?${k}-([a-z0-9]{3,8}(?:-[a-z0-9]{3,8})*?)(?:-[a-z0-9]{2}-|$)`).exec(tag);
  return m?.[1];
};
const baseOf = (tag) => tag.split(/-[a-wyz]-/)[0];
const option = (o, k, allowed, fallback) => {
  const v = o?.[k];
  if (v === undefined) return fallback;
  const s = typeof fallback === "boolean" ? Boolean(v) : String(v);
  if (allowed && !allowed.includes(s)) throw new RangeError(`Value ${s} out of range for Intl options property ${k}`);
  return s;
};
const digitsOpt = (o, k, min, max, fallback) => {
  const v = o?.[k];
  if (v === undefined) return fallback;
  const n = Number(v);
  if (!Number.isFinite(n) || n < min || n > max) throw new RangeError(`${k} value is out of range.`);
  return Math.floor(n);
};
const CURRENCY_DIGITS = { BHD: 3, BIF: 0, CLF: 4, CLP: 0, DJF: 0, GNF: 0, IQD: 3, ISK: 0, JOD: 3, JPY: 0, KMF: 0, KRW: 0, KWD: 3, LYD: 3, OMR: 3, PYG: 0, RWF: 0, TND: 3, UGX: 0, UYI: 0, UYW: 4, VND: 0, VUV: 0, XAF: 0, XOF: 0, XPF: 0 };
const UNITS = {
  bit: ["bit", "bit", "bits"], byte: ["byte", "byte", "bytes"], kilobit: ["kb", "kilobit", "kilobits"], kilobyte: ["kB", "kilobyte", "kilobytes"],
  megabit: ["Mb", "megabit", "megabits"], megabyte: ["MB", "megabyte", "megabytes"], gigabit: ["Gb", "gigabit", "gigabits"],
  gigabyte: ["GB", "gigabyte", "gigabytes"], terabyte: ["TB", "terabyte", "terabytes"], petabyte: ["PB", "petabyte", "petabytes"],
  nanosecond: ["ns", "nanosecond", "nanoseconds"], microsecond: ["μs", "microsecond", "microseconds"], millisecond: ["ms", "millisecond", "milliseconds"],
  second: ["sec", "second", "seconds"], minute: ["min", "minute", "minutes"], hour: ["hr", "hour", "hours"], day: ["day", "day", "days"],
  week: ["wk", "week", "weeks"], month: ["mth", "month", "months"], year: ["yr", "year", "years"],
  millimeter: ["mm", "millimeter", "millimeters"], centimeter: ["cm", "centimeter", "centimeters"], meter: ["m", "meter", "meters"],
  kilometer: ["km", "kilometer", "kilometers"], inch: ["in", "inch", "inches"], foot: ["ft", "foot", "feet"], mile: ["mi", "mile", "miles"],
  gram: ["g", "gram", "grams"], kilogram: ["kg", "kilogram", "kilograms"], pound: ["lb", "pound", "pounds"], liter: ["L", "liter", "liters"],
  milliliter: ["mL", "milliliter", "milliliters"], percent: ["%", "percent", "percent"], celsius: ["°C", "degree Celsius", "degrees Celsius"],
  fahrenheit: ["°F", "degree Fahrenheit", "degrees Fahrenheit"], "kilometer-per-hour": ["km/h", "kilometer per hour", "kilometers per hour"],
  "mile-per-hour": ["mph", "mile per hour", "miles per hour"],
};
const numberValue = (n) => {
  if (typeof n === "bigint") return { v: String(n) };
  n = Number(n);
  if (Number.isNaN(n)) return { special: "NaN" };
  if (!Number.isFinite(n)) return { special: n > 0 ? "∞" : "-∞" };
  return { v: n };
};
class NumberFormat {
  #o; #tag;
  constructor(locales, options) {
    const o = options === undefined ? {} : Object(options);
    const tag = localeOf(locales);
    const style = option(o, "style", ["decimal", "percent", "currency", "unit"], "decimal");
    const currency = o.currency === undefined ? undefined : String(o.currency).toUpperCase();
    if (currency !== undefined && !/^[A-Z]{3}$/.test(currency)) throw new RangeError(`Invalid currency code : ${o.currency}`);
    if (style === "currency" && currency === undefined) throw new TypeError("Currency code is required with currency style.");
    const unit = o.unit === undefined ? undefined : String(o.unit);
    if (style === "unit" && unit === undefined) throw new TypeError("Unit is required with unit style.");
    const notation = option(o, "notation", ["standard", "scientific", "engineering", "compact"], "standard");
    const cd = style === "currency" ? CURRENCY_DIGITS[currency] ?? 2 : 0;
    const [minF, maxF] = style === "currency" ? [cd, cd] : style === "percent" ? [0, 0] : [0, notation === "compact" ? 0 : 3];
    const r = {
      locale: baseOf(tag), numberingSystem: option(o, "numberingSystem", null, keyOf(tag, "nu") ?? "latn"), style,
      ...(style === "currency" ? { currency, currencyDisplay: option(o, "currencyDisplay", ["code", "symbol", "narrowSymbol", "name"], "symbol"), currencySign: option(o, "currencySign", ["standard", "accounting"], "standard") } : {}),
      ...(style === "unit" ? { unit, unitDisplay: option(o, "unitDisplay", ["short", "narrow", "long"], "short") } : {}),
      minimumIntegerDigits: digitsOpt(o, "minimumIntegerDigits", 1, 21, 1),
    };
    const sig = o.minimumSignificantDigits !== undefined || o.maximumSignificantDigits !== undefined;
    if (sig) {
      r.minimumSignificantDigits = digitsOpt(o, "minimumSignificantDigits", 1, 21, 1);
      r.maximumSignificantDigits = digitsOpt(o, "maximumSignificantDigits", r.minimumSignificantDigits, 21, 21);
    } else {
      const min = digitsOpt(o, "minimumFractionDigits", 0, 100, undefined);
      const max = digitsOpt(o, "maximumFractionDigits", 0, 100, undefined);
      r.minimumFractionDigits = min ?? Math.min(minF, max ?? minF);
      r.maximumFractionDigits = max ?? Math.max(maxF, r.minimumFractionDigits);
      if (r.minimumFractionDigits > r.maximumFractionDigits) throw new RangeError("maximumFractionDigits value is out of range.");
    }
    const grouping = o.useGrouping === undefined ? (notation === "compact" ? "min2" : "auto") : o.useGrouping === false || o.useGrouping === "false" ? false : o.useGrouping === true || o.useGrouping === "true" ? "always" : String(o.useGrouping);
    Object.assign(r, {
      useGrouping: grouping, notation,
      ...(notation === "compact" ? { compactDisplay: option(o, "compactDisplay", ["short", "long"], "short") } : {}),
      signDisplay: option(o, "signDisplay", ["auto", "never", "always", "exceptZero", "negative"], "auto"),
      roundingIncrement: 1, roundingMode: option(o, "roundingMode", ["ceil", "floor", "expand", "trunc", "halfCeil", "halfFloor", "halfExpand", "halfTrunc", "halfEven"], "halfExpand"),
      roundingPriority: "auto", trailingZeroDisplay: option(o, "trailingZeroDisplay", ["auto", "stripIfInteger"], "auto"),
    });
    this.#o = r;
    this.#tag = withKeys(tag, { nu: o.numberingSystem });
    const f = (n) => this.#parts(n).map(([, s]) => s).join("");
    Object.defineProperty(this, "format", { get: () => f, configurable: true });
  }
  #parts(n) {
    const v = numberValue(n);
    const o = this.#o;
    if (v.special) {
      const minus = v.special.startsWith("-");
      return [...(minus ? [["minusSign", "-"]] : []), [v.special === "NaN" ? "nan" : "infinity", minus ? "∞" : v.special]];
    }
    const a = { ...o, locale: this.#tag, ...v };
    if (o.trailingZeroDisplay === "stripIfInteger" && Number.isInteger(v.v)) a.minimumFractionDigits = 0;
    if (o.style === "unit") a.style = "decimal";
    const got = intlAsk("number", a);
    let parts = got.parts;
    if (o.style === "unit") {
      const [short, one, many] = UNITS[o.unit] ?? [o.unit, o.unit, o.unit];
      const word = o.unitDisplay === "long" ? (Math.abs(v.v) === 1 ? one : many) : short;
      parts = [...parts, ...(o.unitDisplay === "narrow" && short.length <= 2 ? [] : [["literal", " "]]), ["unit", word]];
    }
    return parts;
  }
  formatToParts(n) { return this.#parts(n).map(([type, value]) => ({ type, value })); }
  formatRange(a, b) { return `${this.format(a)}–${this.format(b)}`; }
  formatRangeToParts(a, b) { return [...this.formatToParts(a), { type: "literal", value: "–" }, ...this.formatToParts(b)]; }
  resolvedOptions() { return { ...this.#o }; }
  static supportedLocalesOf(l) { return canonical(l); }
}
const PLURALS = ["zero", "one", "two", "few", "many", "other"];
class PluralRules {
  #o; #tag;
  constructor(locales, options) {
    const o = options === undefined ? {} : Object(options);
    this.#tag = localeOf(locales);
    const n = new NumberFormat(this.#tag, o).resolvedOptions();
    this.#o = { locale: baseOf(this.#tag), type: option(o, "type", ["cardinal", "ordinal"], "cardinal"), ...n };
    for (const k of ["style", "currency", "currencyDisplay", "currencySign", "unit", "unitDisplay", "notation", "compactDisplay", "signDisplay", "useGrouping", "numberingSystem"]) delete this.#o[k];
  }
  select(n) {
    const v = numberValue(n);
    if (v.special) return "other";
    return intlAsk("plural", { ...this.#o, locale: this.#tag, ...v });
  }
  selectRange(a, b) { return this.select(b); }
  resolvedOptions() {
    const seen = new Set([0, 1, 2, 3, 4, 5, 6, 7, 8, 10, 11, 12, 13, 20, 21, 22, 100, 101, 1000000, 0.5, 1.5].map((n) => this.select(n)));
    return { ...this.#o, pluralCategories: PLURALS.filter((c) => seen.has(c)) };
  }
  static supportedLocalesOf(l) { return canonical(l); }
}
class Collator {
  #o; #tag;
  constructor(locales, options) {
    const o = options === undefined ? {} : Object(options);
    const tag = localeOf(locales);
    const usage = option(o, "usage", ["sort", "search"], "sort");
    const numeric = o.numeric === undefined ? keyOf(tag, "kn") === "true" || keyOf(tag, "kn") === "" : !!o.numeric;
    const caseFirst = option(o, "caseFirst", ["upper", "lower", "false"], keyOf(tag, "kf") ?? "false");
    this.#o = {
      locale: baseOf(tag), usage, sensitivity: option(o, "sensitivity", ["base", "accent", "case", "variant"], "variant"),
      ignorePunctuation: option(o, "ignorePunctuation", null, false), collation: "default", numeric, caseFirst,
    };
    this.#tag = withKeys(baseOf(tag), { kn: numeric ? "true" : null, kf: caseFirst !== "false" ? caseFirst : null });
    const compare = (x, y) => intlAsk("compare", { locale: this.#tag, o: this.#o, x: String(x), y: String(y) });
    Object.defineProperty(this, "compare", { get: () => compare, configurable: true });
  }
  resolvedOptions() { return { ...this.#o }; }
  static supportedLocalesOf(l) { return canonical(l); }
}
const DATE_FIELDS = ["weekday", "era", "year", "month", "day", "dayPeriod", "hour", "minute", "second", "fractionalSecondDigits", "timeZoneName"];
class DateTimeFormat {
  #o; #tag; #zone;
  constructor(locales, options, need = "any", defaults = "date") {
    const o = options === undefined ? {} : { ...Object(options) };
    const tag = localeOf(locales);
    const has = (list) => list.some((k) => o[k] !== undefined);
    const styled = o.dateStyle !== undefined || o.timeStyle !== undefined;
    if (styled && has(DATE_FIELDS.filter((k) => k !== "timeZoneName"))) throw new TypeError("dateStyle and timeStyle can't be used with other date and time options.");
    if (!styled) {
      const dated = has(["weekday", "year", "month", "day"]);
      const timed = has(["dayPeriod", "hour", "minute", "second", "fractionalSecondDigits"]);
      if ((need === "date" || need === "any") && !dated && !timed && (defaults === "date" || defaults === "all"))
        Object.assign(o, { year: "numeric", month: "numeric", day: "numeric" });
      if ((need === "time" || need === "any") && !dated && !timed && (defaults === "time" || defaults === "all"))
        Object.assign(o, { hour: "numeric", minute: "numeric", second: "numeric" });
    }
    const zone = o.timeZone === undefined ? undefined : String(o.timeZone);
    this.#zone = intlAsk("zone", zone === undefined ? {} : { timeZone: zone });
    const hc = o.hour12 !== undefined ? (o.hour12 ? "h12" : "h23") : o.hourCycle ?? keyOf(tag, "hc");
    const fields = {};
    for (const k of DATE_FIELDS) if (o[k] !== undefined) fields[k] = String(o[k]);
    if (o.fractionalSecondDigits !== undefined) fields.fractionalSecondDigits = Number(o.fractionalSecondDigits);
    if (o.dateStyle !== undefined) fields.dateStyle = option(o, "dateStyle", ["full", "long", "medium", "short"]);
    if (o.timeStyle !== undefined) fields.timeStyle = option(o, "timeStyle", ["full", "long", "medium", "short"]);
    if (o.hour12 !== undefined && fields.hour) fields.hour12 = !!o.hour12;
    this.#o = { locale: baseOf(tag), calendar: keyOf(tag, "ca") ?? "gregory", numberingSystem: keyOf(tag, "nu") ?? "latn", timeZone: this.#zone, ...(hc && (fields.hour || fields.timeStyle) ? { hourCycle: hc, hour12: hc === "h12" || hc === "h11" } : {}), ...fields };
    this.#tag = withKeys(tag, { hc: o.hour12 === undefined && o.hourCycle ? o.hourCycle : null, nu: o.numberingSystem, ca: o.calendar });
    const f = (d) => this.#parts(d).map(([, s]) => s).join("");
    Object.defineProperty(this, "format", { get: () => f, configurable: true });
  }
  #parts(d) {
    const ms = d === undefined ? Date.now() : d instanceof Date ? d.getTime() : Number(d);
    if (!Number.isFinite(ms)) throw new RangeError("Invalid time value");
    const o = { ...this.#o };
    for (const k of ["locale", "calendar", "numberingSystem", "timeZone", "hourCycle"]) delete o[k];
    return intlAsk("date", { locale: this.#tag, timeZone: this.#zone, o, v: ms }).parts;
  }
  formatToParts(d) { return this.#parts(d).map(([type, value]) => ({ type, value })); }
  formatRange(a, b) { return `${this.format(a)} – ${this.format(b)}`; }
  formatRangeToParts(a, b) {
    return [...this.formatToParts(a).map((p) => ({ ...p, source: "startRange" })), { type: "literal", value: " – ", source: "shared" }, ...this.formatToParts(b).map((p) => ({ ...p, source: "endRange" }))];
  }
  resolvedOptions() { const o = { ...this.#o }; delete o.hour12; return this.#o.hour12 === undefined ? o : { ...o, hour12: this.#o.hour12 }; }
  static supportedLocalesOf(l) { return canonical(l); }
}
class ListFormat {
  #o; #tag;
  constructor(locales, options) {
    const o = options === undefined ? {} : Object(options);
    this.#tag = localeOf(locales);
    this.#o = { locale: baseOf(this.#tag), type: option(o, "type", ["conjunction", "disjunction", "unit"], "conjunction"), style: option(o, "style", ["long", "short", "narrow"], "long") };
  }
  #parts(list) {
    const items = [...list].map((x) => {
      if (typeof x !== "string") throw new TypeError("A list to format holds strings.");
      return x;
    });
    return intlAsk("list", { ...this.#o, locale: this.#tag, items }).parts;
  }
  format(list) { return this.#parts(list).map(([, s]) => s).join(""); }
  formatToParts(list) { return this.#parts(list).map(([type, value]) => ({ type, value })); }
  resolvedOptions() { return { ...this.#o }; }
  static supportedLocalesOf(l) { return canonical(l); }
}
const TIME_UNITS = ["second", "minute", "hour", "day", "week", "month", "quarter", "year"];
class RelativeTimeFormat {
  #o; #tag;
  constructor(locales, options) {
    const o = options === undefined ? {} : Object(options);
    this.#tag = localeOf(locales);
    this.#o = { locale: baseOf(this.#tag), style: option(o, "style", ["long", "short", "narrow"], "long"), numeric: option(o, "numeric", ["always", "auto"], "always"), numberingSystem: "latn" };
  }
  #parts(v, unit) {
    const u = String(unit).replace(/s$/, "");
    if (!TIME_UNITS.includes(u)) throw new RangeError(`Invalid unit argument for format() '${unit}'`);
    const n = Number(v);
    if (!Number.isFinite(n)) throw new RangeError("The value must be finite.");
    return intlAsk("relative", { ...this.#o, locale: this.#tag, unit: u, v: n }).parts;
  }
  format(v, unit) { return this.#parts(v, unit).map(([, s]) => s).join(""); }
  formatToParts(v, unit) { return this.#parts(v, unit).map(([type, value]) => ({ type, value })); }
  resolvedOptions() { return { ...this.#o }; }
  static supportedLocalesOf(l) { return canonical(l); }
}
class DisplayNames {
  #o; #tag;
  constructor(locales, options) {
    const o = Object(options ?? {});
    if (o.type === undefined) throw new TypeError("DisplayNames needs a type.");
    this.#tag = localeOf(locales);
    this.#o = { locale: baseOf(this.#tag), style: option(o, "style", ["long", "short", "narrow"], "long"), type: option(o, "type", ["language", "region", "script", "currency", "calendar", "dateTimeField"]), fallback: option(o, "fallback", ["code", "none"], "code") };
  }
  of(code) {
    code = String(code);
    const name = intlAsk("display", { ...this.#o, locale: this.#tag, code });
    return name ?? (this.#o.fallback === "code" ? (this.#o.type === "region" || this.#o.type === "currency" ? code.toUpperCase() : code) : undefined);
  }
  resolvedOptions() { return { ...this.#o }; }
  static supportedLocalesOf(l) { return canonical(l); }
}
class Segmenter {
  #o;
  constructor(locales, options) {
    const o = options === undefined ? {} : Object(options);
    this.#o = { locale: baseOf(localeOf(locales)), granularity: option(o, "granularity", ["grapheme", "word", "sentence"], "grapheme") };
  }
  segment(input) {
    input = String(input);
    const g = this.#o.granularity;
    const list = intlAsk("segment", { granularity: g, text: input }).map(([from, to, word]) => ({
      segment: input.slice(from, to), index: from, input, ...(g === "word" ? { isWordLike: word } : {}),
    }));
    return {
      [Symbol.iterator]: () => list[Symbol.iterator](),
      containing: (i = 0) => list.find((s) => s.index <= i && i < s.index + s.segment.length),
    };
  }
  resolvedOptions() { return { ...this.#o }; }
  static supportedLocalesOf(l) { return canonical(l); }
}
class Locale {
  #tag;
  constructor(tag, o = {}) {
    if (typeof tag !== "string" && !(tag instanceof Locale)) throw new TypeError("A locale is a string.");
    let t = canonical(String(tag))[0];
    const parts = baseOf(t).split("-");
    if (o.language) parts[0] = o.language;
    let base = parts.join("-");
    if (o.script || o.region) {
      const p = base.split("-");
      const lang = p[0];
      const script = o.script ?? p.find((x, i) => i && x.length === 4);
      const region = o.region ?? p.find((x, i) => i && (x.length === 2 || /^\d{3}$/.test(x)));
      base = [lang, script, region].filter(Boolean).join("-");
    }
    t = base + t.slice(baseOf(t).length);
    t = withKeys(t, { ca: o.calendar, co: o.collation, hc: o.hourCycle, kf: o.caseFirst, kn: o.numeric === undefined ? null : String(!!o.numeric), nu: o.numberingSystem });
    this.#tag = canonical(t)[0];
  }
  get baseName() { return baseOf(this.#tag); }
  get language() { return this.baseName.split("-")[0]; }
  get script() { return this.baseName.split("-").find((x, i) => i && x.length === 4); }
  get region() { return this.baseName.split("-").find((x, i) => i && (x.length === 2 || /^\d{3}$/.test(x))); }
  get calendar() { return keyOf(this.#tag, "ca"); }
  get collation() { return keyOf(this.#tag, "co"); }
  get hourCycle() { return keyOf(this.#tag, "hc"); }
  get caseFirst() { return keyOf(this.#tag, "kf"); }
  get numeric() { return keyOf(this.#tag, "kn") === "true"; }
  get numberingSystem() { return keyOf(this.#tag, "nu"); }
  maximize() { return new Locale(intlAsk("maximize", { locale: this.#tag })); }
  minimize() { return new Locale(intlAsk("minimize", { locale: this.#tag })); }
  toString() { return this.#tag; }
  toJSON() { return this.#tag; }
}
const Intl = {
  NumberFormat, PluralRules, Collator, DateTimeFormat, ListFormat, RelativeTimeFormat, DisplayNames, Segmenter, Locale,
  getCanonicalLocales: (l) => canonical(l),
  supportedValuesOf: (k) =>
    ({
      calendar: ["gregory", "iso8601"], collation: ["default"], currency: ["EUR", "GBP", "JPY", "USD"],
      numberingSystem: ["arab", "latn"], timeZone: ["UTC"], unit: Object.keys(UNITS).filter((u) => !u.includes("-")),
    })[k] ?? (() => { throw new RangeError(`Invalid key : ${k}`); })(),
};
Object.defineProperty(Intl, Symbol.toStringTag, { value: "Intl" });
// What uses Intl in the language itself.
put(Number.prototype, { toLocaleString(l, o) { return new NumberFormat(l, o).format(this.valueOf()); } });
put(BigInt.prototype, { toLocaleString(l, o) { return new NumberFormat(l, o).format(this.valueOf()); } });
put(Date.prototype, {
  toLocaleString(l, o) { return Number.isNaN(this.getTime()) ? "Invalid Date" : new DateTimeFormat(l, o, "any", "all").format(this); },
  toLocaleDateString(l, o) { return Number.isNaN(this.getTime()) ? "Invalid Date" : new DateTimeFormat(l, o, "date", "date").format(this); },
  toLocaleTimeString(l, o) { return Number.isNaN(this.getTime()) ? "Invalid Date" : new DateTimeFormat(l, o, "time", "time").format(this); },
});
put(String.prototype, { localeCompare(that, l, o) { return new Collator(l, o).compare(String(this), String(that)); } });

// ---------------------------------------------------------------------------------------------
// Node's Buffer.

class Buffer extends Uint8Array {
  static from(v, enc, length) {
    if (typeof v === "string") return Buffer.#of(bytes(v, enc ?? "utf8"));
    if (v instanceof ArrayBuffer) return new Buffer(v, enc ?? 0, length ?? v.byteLength - (enc ?? 0));
    if (ArrayBuffer.isView(v)) return Buffer.#of(new Uint8Array(v.buffer, v.byteOffset, v.byteLength).slice());
    if (Array.isArray(v)) return Buffer.#of(Uint8Array.from(v, (x) => x & 255));
    if (v && v.type === "Buffer" && Array.isArray(v.data)) return Buffer.#of(Uint8Array.from(v.data));
    if (v && typeof v[Symbol.iterator] === "function") return Buffer.#of(Uint8Array.from(v));
    if (v && typeof v.valueOf === "function" && v.valueOf() !== v) return Buffer.from(v.valueOf(), enc, length);
    throw new TypeError("Buffer.from takes a string, an array, a buffer or an ArrayBuffer.");
  }
  static #of(b) { return new Buffer(b.buffer, b.byteOffset, b.byteLength); }
  static alloc(n, fill, enc) { const b = new Buffer(n); if (fill !== undefined) b.fill(fill, 0, n, enc); return b; }
  static allocUnsafe(n) { return new Buffer(n); }
  static allocUnsafeSlow(n) { return new Buffer(n); }
  static isBuffer(b) { return b instanceof Buffer; }
  static isEncoding(e) { return own(encodings, String(e).toLowerCase()); }
  static byteLength(s, enc) { return typeof s === "string" ? bytes(s, enc).length : s.byteLength; }
  static concat(list, total) {
    const all = join(list.map((b) => bytes(b)));
    return Buffer.#of(total === undefined ? all : all.slice(0, total));
  }
  static compare(a, b) { return Buffer.from(a).compare(b); }
  toString(enc = "utf8", start = 0, end = this.length) { return words(this.subarray(start, end), enc); }
  toJSON() { return { type: "Buffer", data: Array.from(this) }; }
  equals(b) { return this.compare(b) === 0; }
  compare(b, ts = 0, te = b.length, ss = 0, se = this.length) {
    const x = this.subarray(ss, se), y = bytes(b).subarray(ts, te);
    for (let i = 0; i < Math.min(x.length, y.length); i++) if (x[i] !== y[i]) return x[i] < y[i] ? -1 : 1;
    return x.length === y.length ? 0 : x.length < y.length ? -1 : 1;
  }
  slice(start, end) { return this.subarray(start, end); }
  write(s, offset = 0, length, enc) {
    if (typeof offset === "string") (enc = offset), (offset = 0);
    if (typeof length === "string") (enc = length), (length = undefined);
    const b = bytes(String(s), enc ?? "utf8").subarray(0, length ?? this.length - offset);
    this.set(b.subarray(0, this.length - offset), offset);
    return Math.min(b.length, this.length - offset);
  }
  fill(v, start = 0, end = this.length, enc) {
    if (typeof start === "string") (enc = start), (start = 0);
    if (typeof v === "number") return super.fill(v & 255, start, end);
    const b = bytes(v, enc ?? "utf8");
    if (!b.length) return super.fill(0, start, end);
    for (let i = start; i < end; i++) this[i] = b[(i - start) % b.length];
    return this;
  }
  copy(target, ts = 0, ss = 0, se = this.length) {
    const part = this.subarray(ss, Math.min(se, ss + target.length - ts));
    target.set(part, ts);
    return part.length;
  }
  indexOf(v, from = 0, enc) {
    if (typeof v === "number") return super.indexOf(v & 255, from);
    const b = bytes(v, enc);
    outer: for (let i = from < 0 ? Math.max(0, this.length + from) : from; i + b.length <= this.length; i++) {
      for (let j = 0; j < b.length; j++) if (this[i + j] !== b[j]) continue outer;
      return i;
    }
    return -1;
  }
  includes(v, from, enc) { return this.indexOf(v, from, enc) >= 0; }
  #view() { return new DataView(this.buffer, this.byteOffset, this.byteLength); }
  [custom]() { return `<Buffer ${Array.from(this.subarray(0, 50), (x) => HEX[x]).join(" ")}${this.length > 50 ? ` ... ${this.length - 50} more bytes` : ""}>`; }
}
for (const [name, size, get, set] of [
  ["UInt8", 1, "getUint8", "setUint8"], ["Int8", 1, "getInt8", "setInt8"],
  ["UInt16", 2, "getUint16", "setUint16"], ["Int16", 2, "getInt16", "setInt16"],
  ["UInt32", 4, "getUint32", "setUint32"], ["Int32", 4, "getInt32", "setInt32"],
  ["Float", 4, "getFloat32", "setFloat32"], ["Double", 8, "getFloat64", "setFloat64"],
  ["BigUInt64", 8, "getBigUint64", "setBigUint64"], ["BigInt64", 8, "getBigInt64", "setBigInt64"],
]) {
  const view = (b) => new DataView(b.buffer, b.byteOffset, b.byteLength);
  const ends = size === 1 ? [""] : ["LE", "BE"];
  for (const end of ends) {
    const little = end === "LE";
    const define = (n, f) => {
      Object.defineProperty(Buffer.prototype, n, { value: f, writable: true, configurable: true });
      if (name.includes("UInt")) Object.defineProperty(Buffer.prototype, n.replace("UInt", "Uint"), { value: f, writable: true, configurable: true });
    };
    define(`read${name}${end}`, function (at = 0) { return view(this)[get](at, little); });
    define(`write${name}${end}`, function (v, at = 0) { view(this)[set](at, v, little); return at + size; });
  }
}

// ---------------------------------------------------------------------------------------------
// Node's modules: the ones that need nothing of the computer.

const nodeHash = (a) => {
  const s = String(a).toLowerCase().replace(/^rsa-/, "");
  const name = { "sha-1": "sha1", "sha-224": "sha224", "sha-256": "sha256", "sha-384": "sha384", "sha-512": "sha512", "sha3-224": "sha3-224", "sha3-256": "sha3-256", "sha3-384": "sha3-384", "sha3-512": "sha3-512" }[s] ?? s;
  if (!["md5", "sha1", "sha224", "sha256", "sha384", "sha512", "sha3-224", "sha3-256", "sha3-384", "sha3-512"].includes(name)) throw new Error(`Digest method not supported: ${a}`);
  return name;
};
const webHash = (a) => ({ sha1: "SHA-1", sha256: "SHA-256", sha384: "SHA-384", sha512: "SHA-512" })[nodeHash(a)] ?? (() => { throw new Error(`Ferry has no ${a} for this.`); })();
class Hash {
  #alg; #key; #parts = []; #done = false;
  constructor(alg, key = null) { this.#alg = nodeHash(alg); this.#key = key; }
  update(d, enc) {
    if (this.#done) throw new Error("Digest already called");
    this.#parts.push(typeof d === "string" ? bytes(d, enc ?? "utf8") : bytes(d));
    return this;
  }
  digest(enc) {
    this.#done = true;
    const out = Buffer.from(digest(this.#alg, join(this.#parts), this.#key));
    return enc ? out.toString(enc) : out;
  }
  copy() { const h = new Hash(this.#alg, this.#key); for (const p of this.#parts) h.update(p); return h; }
}
// A key as Node takes one: PEM text, DER bytes, a JWK, a KeyObject or a secret.
class KeyObject {
  #m; #type;
  constructor(type, m) { this.#type = type; this.#m = m; }
  get type() { return this.#type; }
  get asymmetricKeyType() { return this.#type === "secret" ? undefined : { RSA: "rsa", EC: "ec", Ed25519: "ed25519" }[this.#m.alg]; }
  get symmetricKeySize() { return this.#type === "secret" ? this.#m.der.length / 2 : undefined; }
  get asymmetricKeyDetails() { return this.#m.curve ? { namedCurve: { "P-256": "prime256v1", "P-384": "secp384r1" }[this.#m.curve] } : this.#m.bits ? { modulusLength: this.#m.bits } : undefined; }
  get [Symbol.for("ferry.key")]() { return this.#m; }
  export(o = {}) {
    if (this.#type === "secret") return o.format === "jwk" ? { kty: "oct", k: toBase64(fromHex(this.#m.der), true) } : Buffer.from(fromHex(this.#m.der));
    const alg = { RSA: "RSASSA-PKCS1-v1_5", EC: "ECDSA", Ed25519: "Ed25519" }[this.#m.alg];
    if (o.format === "jwk") return subtleAsk("export", { alg, format: "jwk", key: this.#m });
    const der = Buffer.from(fromHex(this.#m.der));
    if (o.format === "der") return der;
    const label = this.#type === "private" ? "PRIVATE KEY" : "PUBLIC KEY";
    return `-----BEGIN ${label}-----\n${der.toString("base64").match(/.{1,64}/g).join("\n")}\n-----END ${label}-----\n`;
  }
  equals(k) { return this.#m.der === k[Symbol.for("ferry.key")]?.der; }
}
const keyObject = (k, want) => {
  if (k instanceof KeyObject) return k;
  if (k instanceof CryptoKey) {
    const m = material(k);
    const alg = { "RSASSA-PKCS1-v1_5": "RSA", "RSA-PSS": "RSA", "RSA-OAEP": "RSA", ECDSA: "EC", ECDH: "EC", Ed25519: "Ed25519" }[k.algorithm.name];
    return new KeyObject(k.type, { ...m, alg });
  }
  const o = typeof k === "string" || ArrayBuffer.isView(k) ? { key: k } : k;
  if (o.format === "jwk" || (o.key && typeof o.key === "object" && !ArrayBuffer.isView(o.key) && o.key.kty)) {
    const jwk = o.key;
    const alg = { RSA: "RSASSA-PKCS1-v1_5", EC: "ECDSA", OKP: "Ed25519" }[jwk.kty];
    const got = subtleAsk("import", { alg, format: "jwk", jwk });
    return new KeyObject(got.kind, { ...got, alg: { RSA: "RSA", EC: "EC", OKP: "Ed25519" }[jwk.kty], curve: jwk.crv });
  }
  const text = typeof o.key === "string" ? o.key : o.format === "der" ? null : fromUtf8(bytes(o.key));
  const got = subtleAsk("pem", text !== null && text.includes("-----BEGIN") ? { pem: text } : { der: toHex(bytes(o.key)), type: o.type, want });
  return new KeyObject(got.kind, got);
};
const publicOf = (k) => {
  if (k.type !== "private") return k;
  const m = k[Symbol.for("ferry.key")];
  const alg = { RSA: "RSASSA-PKCS1-v1_5", EC: "ECDSA", Ed25519: "Ed25519" }[m.alg];
  return new KeyObject("public", { ...m, kind: "public", der: subtleAsk("public", { alg, key: m }) });
};
// ECDSA signatures as Node writes them: DER, not r and s side by side.
const derOfSignature = (raw) => {
  const half = raw.length / 2;
  const int = (b) => {
    let i = 0;
    while (i < b.length - 1 && b[i] === 0) i++;
    b = b.subarray(i);
    return b[0] & 0x80 ? [2, b.length + 1, 0, ...b] : [2, b.length, ...b];
  };
  const body = [...int(raw.subarray(0, half)), ...int(raw.subarray(half))];
  return Uint8Array.from([0x30, ...(body.length > 127 ? [0x81, body.length] : [body.length]), ...body]);
};
const rawOfSignature = (der, size) => {
  let at = 2;
  if (der[1] & 0x80) at += der[1] & 0x7f;
  const read = () => {
    const n = der[at + 1];
    let b = der.subarray(at + 2, at + 2 + n);
    at += 2 + n;
    while (b.length > size && b[0] === 0) b = b.subarray(1);
    const out = new Uint8Array(size);
    out.set(b, size - b.length);
    return out;
  };
  return join([read(), read()]);
};
const nodeSign = (alg, data, key, verifySig) => {
  const k = keyObject(key);
  const m = k[Symbol.for("ferry.key")];
  const o = typeof key === "object" && !(key instanceof KeyObject) && !ArrayBuffer.isView(key) ? key : {};
  const hash = alg == null ? null : webHash(alg);
  const web = m.alg === "EC" ? "ECDSA" : m.alg === "Ed25519" ? "Ed25519" : o.padding === 6 ? "RSA-PSS" : "RSASSA-PKCS1-v1_5";
  const a = { alg: web, hash, saltLength: o.saltLength ?? { "SHA-1": 20, "SHA-256": 32, "SHA-384": 48, "SHA-512": 64 }[hash], data: toHex(bytes(data)) };
  const size = m.curve === "P-384" ? 48 : 32;
  if (verifySig === undefined) {
    let s = fromHex(subtleAsk("sign", { ...a, key: m }));
    if (web === "ECDSA" && o.dsaEncoding !== "ieee-p1363") s = derOfSignature(s);
    return Buffer.from(s);
  }
  let sig = bytes(verifySig);
  if (web === "ECDSA" && o.dsaEncoding !== "ieee-p1363") {
    try { sig = rawOfSignature(sig, size); } catch { return false; }
  }
  const pub = publicOf(k)[Symbol.for("ferry.key")];
  return subtleAsk("verify", { ...a, key: pub, sig: toHex(sig) });
};
class Sign {
  #alg; #parts = [];
  constructor(alg) { this.#alg = alg; }
  update(d, enc) { this.#parts.push(typeof d === "string" ? bytes(d, enc ?? "utf8") : bytes(d)); return this; }
  sign(key, enc) { const s = nodeSign(this.#alg, join(this.#parts), key); return enc ? s.toString(enc) : s; }
  verify(key, sig, enc) { return nodeSign(this.#alg, join(this.#parts), key, typeof sig === "string" ? bytes(sig, enc ?? "utf8") : sig); }
}
class Cipher {
  #alg; #key; #iv; #parts = []; #decrypt; #aad = null; #tag = null; #out = null;
  constructor(alg, key, iv, decrypt) {
    const m = /^aes-(128|192|256)-(cbc|ctr|gcm)$/.exec(String(alg).toLowerCase());
    if (!m) throw new Error(`Ferry has no cipher ${alg}: it has aes-128, -192 and -256, in cbc, ctr and gcm.`);
    this.#alg = m[2];
    this.#key = bytes(key instanceof KeyObject ? fromHex(key[Symbol.for("ferry.key")].der) : key);
    if (this.#key.length * 8 !== Number(m[1])) throw new RangeError("Invalid key length");
    this.#iv = bytes(iv);
    this.#decrypt = decrypt;
  }
  update(d, inEnc, outEnc) {
    this.#parts.push(typeof d === "string" ? bytes(d, inEnc ?? "utf8") : bytes(d));
    const empty = Buffer.alloc(0);
    return outEnc ? "" : empty;
  }
  final(enc) {
    let data = join(this.#parts);
    if (this.#decrypt && this.#alg === "gcm") data = join([data, this.#tag ?? new Uint8Array(16)]);
    const a = { alg: `AES-${this.#alg.toUpperCase()}`, key: { kind: "secret", der: toHex(this.#key) }, data: toHex(data), iv: toHex(this.#iv), counter: toHex(this.#iv), length: 128, aad: this.#aad ? toHex(this.#aad) : "" };
    let out = fromHex(subtleAsk(this.#decrypt ? "decrypt" : "encrypt", a));
    if (!this.#decrypt && this.#alg === "gcm") (this.#tag = out.slice(out.length - 16)), (out = out.slice(0, out.length - 16));
    this.#out = Buffer.from(out);
    return enc ? this.#out.toString(enc) : this.#out;
  }
  setAAD(b) { this.#aad = bytes(b); return this; }
  getAuthTag() { return Buffer.from(this.#tag); }
  setAuthTag(t) { this.#tag = bytes(t); return this; }
  setAutoPadding() { return this; }
}
const randomBytes = (n, cb) => {
  const b = Buffer.from(random(n));
  if (typeof cb === "function") return void setTimeout(() => cb(null, b));
  return b;
};
const nodeCrypto = {
  createHash: (a) => new Hash(a),
  createHmac: (a, key, ) => new Hash(a, typeof key === "string" ? utf8(key) : key instanceof KeyObject ? fromHex(key[Symbol.for("ferry.key")].der) : bytes(key)),
  hash: (a, d, enc = "hex") => new Hash(a).update(d).digest(enc),
  getHashes: () => ["md5", "sha1", "sha224", "sha256", "sha384", "sha512", "sha3-224", "sha3-256", "sha3-384", "sha3-512"],
  getCiphers: () => ["aes-128-cbc", "aes-128-ctr", "aes-128-gcm", "aes-192-cbc", "aes-192-ctr", "aes-192-gcm", "aes-256-cbc", "aes-256-ctr", "aes-256-gcm"],
  randomBytes, pseudoRandomBytes: randomBytes,
  randomFillSync: (b, at = 0, n) => { const v = bytes(b); v.set(random(n ?? v.length - at), at); return b; },
  randomInt: (min, max, cb) => {
    if (max === undefined || typeof max === "function") (cb = max), (max = min), (min = 0);
    const span = max - min;
    if (!(span > 0) || span > 2 ** 48) throw new RangeError("The range of randomInt is wrong.");
    const r = Number(BigInt("0x" + toHex(random(8))) % BigInt(span)) + min;
    if (typeof cb === "function") return void setTimeout(() => cb(null, r));
    return r;
  },
  randomUUID, getRandomValues, webcrypto: crypto, subtle,
  timingSafeEqual: (a, b) => {
    a = bytes(a), b = bytes(b);
    if (a.length !== b.length) throw new RangeError("Input buffers must have the same byte length");
    let d = 0;
    for (let i = 0; i < a.length; i++) d |= a[i] ^ b[i];
    return d === 0;
  },
  pbkdf2Sync: (pw, salt, iterations, keylen, alg = "sha1") =>
    Buffer.from(fromHex(subtleAsk("derive", { alg: "PBKDF2", hash: webHash(alg), key: { kind: "secret", der: toHex(bytes(pw)) }, salt: toHex(bytes(salt)), iterations, bits: keylen * 8 }))),
  pbkdf2: (pw, salt, iterations, keylen, alg, cb) => {
    try { const b = nodeCrypto.pbkdf2Sync(pw, salt, iterations, keylen, alg); setTimeout(() => cb(null, b)); } catch (e) { setTimeout(() => cb(e)); }
  },
  hkdfSync: (alg, ikm, salt, info, keylen) =>
    buffer(fromHex(subtleAsk("derive", { alg: "HKDF", hash: webHash(alg), key: { kind: "secret", der: toHex(bytes(ikm)) }, salt: toHex(bytes(salt)), info: toHex(bytes(info)), bits: keylen * 8 }))),
  hkdf: (alg, ikm, salt, info, keylen, cb) => {
    try { const b = nodeCrypto.hkdfSync(alg, ikm, salt, info, keylen); setTimeout(() => cb(null, b)); } catch (e) { setTimeout(() => cb(e)); }
  },
  createCipheriv: (alg, key, iv) => new Cipher(alg, key, iv, false),
  createDecipheriv: (alg, key, iv) => new Cipher(alg, key, iv, true),
  createSign: (alg) => new Sign(alg),
  createVerify: (alg) => new Sign(alg),
  sign: (alg, data, key, cb) => { const s = nodeSign(alg, data, key); if (typeof cb === "function") return void setTimeout(() => cb(null, s)); return s; },
  verify: (alg, data, key, sig, cb) => { const ok = nodeSign(alg, data, key, sig); if (typeof cb === "function") return void setTimeout(() => cb(null, ok)); return ok; },
  createPrivateKey: (k) => { const o = keyObject(k, "private"); if (o.type !== "private") throw new TypeError("That isn't a private key."); return o; },
  createPublicKey: (k) => publicOf(keyObject(k, "public")),
  createSecretKey: (k, enc) => new KeyObject("secret", { kind: "secret", der: toHex(typeof k === "string" ? bytes(k, enc) : bytes(k)) }),
  KeyObject, constants: { RSA_PKCS1_PADDING: 1, RSA_PKCS1_PSS_PADDING: 6, RSA_PSS_SALTLEN_DIGEST: -1 },
};

class EventEmitter {
  #on = new Map();
  #max = 10;
  on(name, f) { const l = this.#on.get(name) ?? []; l.push({ f, once: false }); this.#on.set(name, l); if (name !== "newListener") this.emit("newListener", name, f); return this; }
  addListener(name, f) { return this.on(name, f); }
  prependListener(name, f) { const l = this.#on.get(name) ?? []; l.unshift({ f, once: false }); this.#on.set(name, l); return this; }
  once(name, f) { const l = this.#on.get(name) ?? []; l.push({ f, once: true }); this.#on.set(name, l); return this; }
  prependOnceListener(name, f) { const l = this.#on.get(name) ?? []; l.unshift({ f, once: true }); this.#on.set(name, l); return this; }
  off(name, f) { const l = this.#on.get(name); if (l) { const i = l.findIndex((x) => x.f === f); if (i >= 0) l.splice(i, 1); } return this; }
  removeListener(name, f) { return this.off(name, f); }
  removeAllListeners(name) { if (name === undefined) this.#on.clear(); else this.#on.delete(name); return this; }
  emit(name, ...a) {
    const l = this.#on.get(name);
    if (!l?.length) {
      if (name === "error") throw a[0] instanceof Error ? a[0] : new Error(`Unhandled error. (${inspect(a[0])})`);
      return false;
    }
    for (const x of [...l]) {
      if (x.once) this.off(name, x.f);
      x.f.apply(this, a);
    }
    return true;
  }
  listeners(name) { return (this.#on.get(name) ?? []).map((x) => x.f); }
  rawListeners(name) { return this.listeners(name); }
  listenerCount(name) { return (this.#on.get(name) ?? []).length; }
  eventNames() { return [...this.#on.keys()].filter((k) => this.#on.get(k).length); }
  setMaxListeners(n) { this.#max = n; return this; }
  getMaxListeners() { return this.#max; }
  static once(e, name) { return new Promise((ok, no) => { e.once(name, (...a) => ok(a)); if (name !== "error") e.once("error", no); }); }
  static defaultMaxListeners = 10;
}
EventEmitter.EventEmitter = EventEmitter;

class AssertionError extends Error {
  constructor(o) {
    super(o.message ?? `${inspect(o.actual, 1)} ${o.operator} ${inspect(o.expected, 1)}`);
    this.name = "AssertionError";
    Object.assign(this, { actual: o.actual, expected: o.expected, operator: o.operator, code: "ERR_ASSERTION", generatedMessage: o.message === undefined });
  }
}
const fail = (ok, actual, expected, operator, message, said) => {
  if (ok) return;
  if (message instanceof Error) throw message;
  throw new AssertionError({ message: message ?? said, actual, expected, operator });
};
const throwsWith = (e, want) => {
  if (want === undefined) return true;
  if (typeof want === "function" && want.prototype !== undefined && e instanceof want) return true;
  if (typeof want === "function" && want.prototype === undefined) return want(e) === true;
  if (want instanceof RegExp) return want.test(String(e?.message ?? e));
  if (typeof want === "object") return Object.entries(want).every(([k, v]) => (v instanceof RegExp ? v.test(e?.[k]) : deepEquals(e?.[k], v, true)));
  return false;
};
const assertMethods = (strict) => ({
  ok: (v, m) => fail(!!v, v, true, "==", m, "The expression evaluated to a falsy value"),
  equal: (a, b, m) => fail(strict ? Object.is(a, b) : a == b || (a !== a && b !== b), a, b, strict ? "strictEqual" : "==", m),
  notEqual: (a, b, m) => fail(strict ? !Object.is(a, b) : a != b, a, b, strict ? "notStrictEqual" : "!=", m),
  strictEqual: (a, b, m) => fail(Object.is(a, b), a, b, "strictEqual", m, `Expected values to be strictly equal:\n\n${inspect(a, 1)} !== ${inspect(b, 1)}\n`),
  notStrictEqual: (a, b, m) => fail(!Object.is(a, b), a, b, "notStrictEqual", m),
  deepEqual: (a, b, m) => fail(deepEquals(a, b, strict), a, b, strict ? "deepStrictEqual" : "deepEqual", m),
  notDeepEqual: (a, b, m) => fail(!deepEquals(a, b, strict), a, b, strict ? "notDeepStrictEqual" : "notDeepEqual", m),
  deepStrictEqual: (a, b, m) => fail(deepEquals(a, b, true), a, b, "deepStrictEqual", m, `Expected values to be strictly deep-equal:\n${inspect(a, 1)} !== ${inspect(b, 1)}`),
  notDeepStrictEqual: (a, b, m) => fail(!deepEquals(a, b, true), a, b, "notDeepStrictEqual", m),
  throws: (f, want, m) => {
    if (typeof want === "string") (m = want), (want = undefined);
    try { f(); } catch (e) { return fail(throwsWith(e, want), e, want, "throws", m, "The error is not the one expected."); }
    fail(false, undefined, want, "throws", m, "Missing expected exception.");
  },
  doesNotThrow: (f, m) => { try { f(); } catch (e) { fail(false, e, undefined, "doesNotThrow", typeof m === "string" ? m : undefined, `Got unwanted exception.\nActual message: "${e?.message}"`); } },
  rejects: async (p, want, m) => {
    if (typeof want === "string") (m = want), (want = undefined);
    try { await (typeof p === "function" ? p() : p); } catch (e) { return fail(throwsWith(e, want), e, want, "rejects", m, "The rejection is not the one expected."); }
    fail(false, undefined, want, "rejects", m, "Missing expected rejection.");
  },
  doesNotReject: async (p, m) => { try { await (typeof p === "function" ? p() : p); } catch (e) { fail(false, e, undefined, "doesNotReject", m, "Got unwanted rejection."); } },
  match: (s, re, m) => fail(re.test(s), s, re, "match", m, `The input did not match the regular expression ${re}. Input:\n\n${inspect(s, 1)}\n`),
  doesNotMatch: (s, re, m) => fail(!re.test(s), s, re, "doesNotMatch", m),
  fail: (m = "Failed") => fail(false, undefined, undefined, "fail", m),
  ifError: (v) => { if (v !== null && v !== undefined) throw v; },
  AssertionError,
});
const makeAssert = (strict) => {
  const m = assertMethods(strict);
  const a = (v, msg) => m.ok(v, msg);
  Object.assign(a, m);
  return a;
};
const assert = makeAssert(false);
assert.strict = makeAssert(true);
assert.strict.strict = assert.strict;

const types = {
  isPromise: (v) => v instanceof Promise, isDate: (v) => v instanceof Date, isRegExp: (v) => v instanceof RegExp,
  isMap: (v) => v instanceof Map, isSet: (v) => v instanceof Set, isTypedArray: (v) => ArrayBuffer.isView(v) && !(v instanceof DataView),
  isUint8Array: (v) => v instanceof Uint8Array, isArrayBuffer: (v) => v instanceof ArrayBuffer, isAnyArrayBuffer: (v) => v instanceof ArrayBuffer,
  isNativeError: (v) => v instanceof Error, isAsyncFunction: (v) => typeof v === "function" && v.constructor?.name === "AsyncFunction",
  isGeneratorFunction: (v) => typeof v === "function" && /^(Async)?GeneratorFunction$/.test(v.constructor?.name ?? ""), isBoxedPrimitive: (v) => v instanceof Number || v instanceof String || v instanceof Boolean,
};
const promisify = (f) => {
  if (typeof f !== "function") throw new TypeError("promisify takes a function.");
  return (...a) => new Promise((ok, no) => f(...a, (e, v) => (e ? no(e) : ok(v))));
};
const util = {
  inspect, format, isDeepStrictEqual: (a, b) => deepEquals(a, b, true), promisify, types, TextEncoder, TextDecoder,
  callbackify: (f) => (...a) => { const cb = a.pop(); f(...a).then((v) => cb(null, v), (e) => cb(e)); },
  deprecate: (f) => f, inherits: (c, p) => Object.setPrototypeOf(c.prototype, p.prototype),
  isArray: Array.isArray, debuglog: () => () => {}, stripVTControlCharacters: (s) => String(s).replace(/\x1b\[[0-9;]*[A-Za-z]/g, ""),
  toUSVString: (s) => String(s).replace(/[\ud800-\udfff]/g, (c, i, all) => (/[\ud800-\udbff]/.test(c) && /[\udc00-\udfff]/.test(all[i + 1] ?? "")) || (/[\udc00-\udfff]/.test(c) && /[\ud800-\udbff]/.test(all[i - 1] ?? "")) ? c : "\ufffd"),
};
const qs = {
  escape: (s) => encodeURIComponent(s),
  unescape: (s) => { try { return decodeURIComponent(s); } catch { return s; } },
  parse: (s, sep = "&", eq = "=") => {
    const o = Object.create(null);
    for (const p of String(s ?? "").split(sep)) {
      if (!p) continue;
      const at = p.indexOf(eq);
      const k = qs.unescape((at < 0 ? p : p.slice(0, at)).replace(/\+/g, " "));
      const v = at < 0 ? "" : qs.unescape(p.slice(at + eq.length).replace(/\+/g, " "));
      if (k in o) o[k] = [].concat(o[k], v);
      else o[k] = v;
    }
    return o;
  },
  stringify: (o, sep = "&", eq = "=") =>
    Object.entries(o ?? {}).flatMap(([k, v]) => (Array.isArray(v) ? v : [v]).map((x) => `${qs.escape(k)}${eq}${qs.escape(typeof x === "object" ? "" : String(x ?? ""))}`)).join(sep),
};
qs.decode = qs.parse;
qs.encode = qs.stringify;
const posix = {
  sep: "/", delimiter: ":",
  normalize: (p) => {
    const abs = p.startsWith("/");
    const out = [];
    for (const part of p.split("/")) {
      if (!part || part === ".") continue;
      if (part === "..") { if (out.length && out[out.length - 1] !== "..") out.pop(); else if (!abs) out.push(".."); }
      else out.push(part);
    }
    const s = (abs ? "/" : "") + out.join("/");
    return (s || (abs ? "/" : ".")) + (p.endsWith("/") && out.length ? "/" : "");
  },
  join: (...a) => posix.normalize(a.filter((x) => x !== "").join("/") || "."),
  resolve: (...a) => {
    let p = "";
    for (const x of a.reverse()) { p = p ? `${x}/${p}` : x; if (x.startsWith("/")) break; }
    const s = posix.normalize(p.startsWith("/") ? p : `/${p}`);
    return s.length > 1 ? s.replace(/\/$/, "") : s;
  },
  isAbsolute: (p) => p.startsWith("/"),
  dirname: (p) => { const s = p.replace(/\/+$/, ""); const i = s.lastIndexOf("/"); return i < 0 ? "." : i === 0 ? "/" : s.slice(0, i); },
  basename: (p, ext) => { const b = p.replace(/\/+$/, "").split("/").pop() ?? ""; return ext && b.endsWith(ext) && b !== ext ? b.slice(0, -ext.length) : b; },
  extname: (p) => { const b = posix.basename(p); const i = b.lastIndexOf("."); return i <= 0 ? "" : b.slice(i); },
  relative: (from, to) => {
    const a = posix.resolve(from).split("/").filter(Boolean), b = posix.resolve(to).split("/").filter(Boolean);
    let i = 0;
    while (i < a.length && a[i] === b[i]) i++;
    return [...a.slice(i).map(() => ".."), ...b.slice(i)].join("/");
  },
  parse: (p) => { const base = posix.basename(p), ext = posix.extname(p), dir = posix.dirname(p); return { root: p.startsWith("/") ? "/" : "", dir: dir === "." && !p.includes("/") ? "" : dir, base, ext, name: ext ? base.slice(0, -ext.length) : base }; },
  format: (o) => `${o.dir ?? o.root ?? ""}${o.dir && o.dir !== "/" ? "/" : ""}${o.base ?? `${o.name ?? ""}${o.ext ?? ""}`}`,
  toNamespacedPath: (p) => p,
};
posix.posix = posix;
posix.win32 = posix;
class StringDecoder {
  #enc; #rest = new Uint8Array(0);
  constructor(enc = "utf8") { this.#enc = encodingOf(enc); }
  get encoding() { return this.#enc; }
  write(b) {
    b = join([this.#rest, bytes(b)]);
    if (this.#enc !== "utf8") { this.#rest = new Uint8Array(0); return words(b, this.#enc); }
    // Bytes of a character not all here yet wait for the next write.
    let cut = b.length;
    for (let i = Math.max(0, b.length - 3); i < b.length; i++) {
      const c = b[i];
      const n = c >= 0xf0 ? 4 : c >= 0xe0 ? 3 : c >= 0xc0 ? 2 : 1;
      if (n > 1 && i + n > b.length) { cut = i; break; }
    }
    this.#rest = b.slice(cut);
    return fromUtf8(b.subarray(0, cut));
  }
  end(b) { const s = b ? this.write(b) : ""; const rest = this.#rest; this.#rest = new Uint8Array(0); return s + (rest.length ? fromUtf8(rest) : ""); }
}
const zip = (op, data, o) => Buffer.from(fromHex(asked(ferry.zlib, op, { data: toHex(typeof data === "string" ? utf8(data) : bytes(data)), level: o?.level })));
const zipOps = { gzip: "gzip", gunzip: "gunzip", deflate: "deflate", inflate: "inflate", deflateRaw: "deflateRaw", inflateRaw: "inflateRaw", unzip: "unzip" };
const zlib = { constants: { Z_NO_COMPRESSION: 0, Z_BEST_SPEED: 1, Z_BEST_COMPRESSION: 9, Z_DEFAULT_COMPRESSION: -1 } };
for (const [name, op] of Object.entries(zipOps)) {
  zlib[`${name}Sync`] = (data, o) => zip(op, data, o);
  zlib[name] = (data, o, cb) => {
    if (typeof o === "function") (cb = o), (o = {});
    try { const b = zip(op, data, o); setTimeout(() => cb(null, b)); } catch (e) { setTimeout(() => cb(e)); }
  };
}
for (const name of ["brotliCompressSync", "brotliDecompressSync", "createGzip", "createGunzip", "createDeflate", "createInflate"])
  zlib[name] = () => { throw new Error(`Ferry has no zlib.${name}: it has the gzip and deflate functions that take a whole buffer.`); };

// What `process` is to a script: nothing of the computer's.
const EXIT = new Error("The script ended itself.");
const hrtime = (prev) => {
  const ns = BigInt(Math.round(ferry.clock() * 1e9));
  let s = Number(ns / 1000000000n), n = Number(ns % 1000000000n);
  if (prev) (s -= prev[0]), (n -= prev[1]), n < 0 && ((s -= 1), (n += 1e9));
  return [s, n];
};
hrtime.bigint = () => BigInt(Math.round(ferry.clock() * 1e9));
const process = new EventEmitter();
Object.assign(process, {
  env: {}, argv: ["ferry"], argv0: "ferry", execArgv: [], title: "ferry", exitCode: undefined, versions: {},
  exit: (code) => { process.exitCode = code; throw EXIT; },
  nextTick: (f, ...a) => queueMicrotask(() => f(...a)),
  hrtime, uptime: () => ferry.clock(), cwd: () => "/", emitWarning: (w) => log(`Warning: ${w?.message ?? w}`),
  memoryUsage: Object.assign(() => ({ rss: 0, heapTotal: 0, heapUsed: 0, external: 0, arrayBuffers: 0 }), { rss: () => 0 }),
});

// ---------------------------------------------------------------------------------------------
// Bun's own, that need nothing of the computer.

const cookieOf = (line) => {
  const [first, ...rest] = String(line).split(";").map((p) => p.trim());
  const at = first.indexOf("=");
  const raw = at < 0 ? "" : first.slice(at + 1);
  let value = raw;
  try { value = decodeURIComponent(raw); } catch {}
  const c = { name: at < 0 ? first : first.slice(0, at), value, domain: null, path: "/", expires: null, maxAge: null, secure: false, httpOnly: false, sameSite: "lax", partitioned: false };
  for (const p of rest) {
    const i = p.indexOf("=");
    const k = (i < 0 ? p : p.slice(0, i)).toLowerCase();
    const v = i < 0 ? "" : p.slice(i + 1);
    if (k === "domain") c.domain = v;
    else if (k === "path") c.path = v;
    else if (k === "expires") c.expires = new Date(v);
    else if (k === "max-age") c.maxAge = Number(v);
    else if (k === "secure") c.secure = true;
    else if (k === "httponly") c.httpOnly = true;
    else if (k === "samesite") c.sameSite = v.toLowerCase();
    else if (k === "partitioned") c.partitioned = true;
  }
  return c;
};
class Cookie {
  constructor(name, value = "", o = {}) {
    if (typeof name === "object") Object.assign(this, { path: "/", sameSite: "lax", secure: false, httpOnly: false, partitioned: false, domain: null, expires: null, maxAge: null }, name);
    else Object.assign(this, { name: String(name), value: String(value), domain: o.domain ?? null, path: o.path ?? "/", expires: o.expires == null ? null : new Date(o.expires), maxAge: o.maxAge ?? null, secure: !!o.secure, httpOnly: !!o.httpOnly, sameSite: o.sameSite ?? "lax", partitioned: !!o.partitioned });
  }
  static parse(s) { return new Cookie(cookieOf(s)); }
  static from(name, value, o) { return new Cookie(name, value, o); }
  isExpired() { return this.expires !== null && this.expires.getTime() < Date.now(); }
  serialize() { return this.toString(); }
  toString() {
    const p = [`${this.name}=${encodeURIComponent(this.value)}`];
    if (this.domain) p.push(`Domain=${this.domain}`);
    if (this.path) p.push(`Path=${this.path}`);
    if (this.expires) p.push(`Expires=${this.expires.toUTCString()}`);
    if (this.maxAge !== null) p.push(`Max-Age=${this.maxAge}`);
    if (this.secure) p.push("Secure");
    if (this.httpOnly) p.push("HttpOnly");
    if (this.sameSite) p.push(`SameSite=${this.sameSite[0].toUpperCase()}${this.sameSite.slice(1)}`);
    if (this.partitioned) p.push("Partitioned");
    return p.join("; ");
  }
  toJSON() { return { ...this }; }
}
class CookieMap {
  #all = new Map(); #changed = new Map();
  constructor(init) {
    if (typeof init === "string") for (const p of init.split(";")) { const at = p.indexOf("="); if (at > 0) this.#all.set(p.slice(0, at).trim(), decodeURIComponent(p.slice(at + 1).trim())); }
    else if (init) for (const [k, v] of Array.isArray(init) ? init : Object.entries(init)) this.#all.set(String(k), String(v));
  }
  get size() { return this.#all.size; }
  get(k) { return this.#all.get(k) ?? null; }
  has(k) { return this.#all.has(k); }
  set(k, v, o) { const c = typeof k === "object" ? new Cookie(k) : new Cookie(k, v, o); this.#all.set(c.name, c.value); this.#changed.set(c.name, c); }
  delete(k) { this.#all.delete(typeof k === "object" ? k.name : k); this.#changed.set(typeof k === "object" ? k.name : k, new Cookie(typeof k === "object" ? k.name : k, "", { maxAge: 0, expires: new Date(0) })); }
  toSetCookieHeaders() { return [...this.#changed.values()].map(String); }
  toJSON() { return Object.fromEntries(this.#all); }
  entries() { return this.#all.entries(); }
  keys() { return this.#all.keys(); }
  values() { return this.#all.values(); }
  forEach(f) { this.#all.forEach((v, k) => f(v, k, this)); }
  [Symbol.iterator]() { return this.#all.entries(); }
}
class CryptoHasher {
  #h; #alg;
  constructor(alg, key) {
    this.#alg = String(alg).toLowerCase().replace(/^sha-/, "sha").replace("sha3", "sha3-").replace("--", "-");
    this.#h = new Hash(this.#alg === "sha3-" ? "sha3-256" : this.#alg, key === undefined ? null : typeof key === "string" ? utf8(key) : bytes(key));
  }
  get algorithm() { return this.#alg; }
  update(d, enc) { this.#h.update(d, enc); return this; }
  digest(enc) {
    const b = this.#h.digest();
    if (typeof enc === "string") return b.toString(enc);
    if (ArrayBuffer.isView(enc)) { enc.set(b); return enc; }
    return b;
  }
  copy() { const c = Object.create(CryptoHasher.prototype); c.#h = this.#h.copy(); c.#alg = this.#alg; return c; }
  static hash(alg, d, enc) { return new CryptoHasher(alg).update(d).digest(enc); }
  static get algorithms() { return nodeCrypto.getHashes(); }
}
const bunHash = (alg) => ({ hash: (d, enc) => CryptoHasher.hash(alg, d, enc), byteLength: { md5: 16, sha1: 20, sha224: 28, sha256: 32, sha384: 48, sha512: 64 }[alg] });
const randomUUIDv7 = (enc = "hex", when = Date.now()) => {
  const b = random(16);
  const t = BigInt(when instanceof Date ? when.getTime() : when);
  for (let i = 0; i < 6; i++) b[i] = Number((t >> BigInt(8 * (5 - i))) & 255n);
  b[6] = (b[6] & 15) | 0x70;
  b[8] = (b[8] & 63) | 0x80;
  if (enc === "buffer") return Buffer.from(b);
  if (enc === "base64" || enc === "base64url") return toBase64(b, enc === "base64url");
  const h = toHex(b);
  return `${h.slice(0, 8)}-${h.slice(8, 12)}-${h.slice(12, 16)}-${h.slice(16, 20)}-${h.slice(20)}`;
};
const Bun = {
  inspect: Object.assign((v) => inspect(v), { custom }),
  deepEquals: (a, b, strict = false) => deepEquals(a, b, strict),
  sleep: (ms) => new Promise((ok) => setTimeout(ok, ms instanceof Date ? ms.getTime() - Date.now() : ms)),
  nanoseconds: () => Math.round(ferry.clock() * 1e9),
  escapeHTML: (s) => String(s).replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#x27;" })[c]),
  randomUUIDv7, env: process.env, CryptoHasher, Cookie, CookieMap,
  MD5: bunHash("md5"), SHA1: bunHash("sha1"), SHA224: bunHash("sha224"), SHA256: bunHash("sha256"), SHA384: bunHash("sha384"), SHA512: bunHash("sha512"),
  gzipSync: (d, o) => new Uint8Array(zip("gzip", d, o)), gunzipSync: (d) => new Uint8Array(zip("gunzip", d)),
  deflateSync: (d, o) => new Uint8Array(zip("deflateRaw", d, o)), inflateSync: (d) => new Uint8Array(zip("inflateRaw", d)),
  stringWidth: (s) => [...String(s).replace(/\x1b\[[0-9;]*m/g, "")].length,
  fetch: (...a) => fetch(...a),
};

// bun:sqlite: databases in memory, Ferry's (`js.rs`), a few to a script.
let databases = 0;
const run = (id, text, params, rows) => {
  const named = params.length === 1 && params[0] !== null && typeof params[0] === "object" && !ArrayBuffer.isView(params[0]) && !(params[0] instanceof Date);
  const bind = (v) => (v === undefined ? null : typeof v === "boolean" ? Number(v) : typeof v === "bigint" ? Number(v) : ArrayBuffer.isView(v) || v instanceof ArrayBuffer ? { blob: toBase64(bytes(v)) } : v instanceof Date ? v.toISOString() : v);
  const p = named ? Object.fromEntries(Object.entries(params[0]).map(([k, v]) => [/^[$:@?]/.test(k) ? k : `$${k}`, bind(v)])) : params.map(bind);
  const got = JSON.parse(ferry.sql(id, String(text), JSON.stringify(p), rows));
  if (got.error) throw new Error(got.error);
  return got;
};
class Statement {
  #db; #sql;
  constructor(db, sql) { this.#db = db; this.#sql = sql; }
  #rows(params) { return run(this.#db[Symbol.for("ferry.db")], this.#sql, params, true); }
  all(...p) { const g = this.#rows(p); return g.value.map((r) => Object.fromEntries(g.columns.map((c, i) => [c, r[i]]))); }
  get(...p) { return this.all(...p)[0] ?? null; }
  values(...p) { return this.#rows(p).value; }
  run(...p) { const g = run(this.#db[Symbol.for("ferry.db")], this.#sql, p, false); return { changes: g.changes, lastInsertRowid: g.lastInsertRowid }; }
  get columnNames() { return this.#rows([]).columns; }
  finalize() {}
  toString() { return this.#sql; }
  *iterate(...p) { yield* this.all(...p); }
}
class Database {
  #id;
  constructor(name = ":memory:") {
    if (name !== ":memory:" && name !== "" && name !== undefined) throw new Error("A script's database is in memory: it opens no file.");
    this.#id = ++databases;
  }
  get [Symbol.for("ferry.db")]() { return this.#id; }
  query(sql) { return new Statement(this, sql); }
  prepare(sql) { return new Statement(this, sql); }
  run(sql, ...p) { return new Statement(this, sql).run(...p); }
  exec(sql, ...p) { return this.run(sql, ...p); }
  close() {}
  transaction(f) {
    const t = (...a) => {
      this.run("begin");
      try { const r = f(...a); this.run("commit"); return r; } catch (e) { this.run("rollback"); throw e; }
    };
    return Object.assign(t, { deferred: t, immediate: t, exclusive: t });
  }
  get inTransaction() { return false; }
  get filename() { return ":memory:"; }
}

// ---------------------------------------------------------------------------------------------
// The modules a script imports or requires, beside the runner's `sandbox:` ones.

const NONE = ["fs", "fs/promises", "child_process", "net", "http", "https", "http2", "dgram", "dns", "os", "tls", "cluster", "worker_threads", "vm", "v8", "inspector", "module", "repl", "readline", "tty", "perf_hooks", "async_hooks", "stream", "wasi", "bun:ffi", "bun:jsc"];
const builtins = {
  "node:crypto": nodeCrypto,
  "node:buffer": { Buffer, Blob, File, atob, btoa, constants: { MAX_LENGTH: 2 ** 32 - 1 }, kMaxLength: 2 ** 32 - 1 },
  "node:util": util,
  "node:assert": assert, "node:assert/strict": assert.strict,
  "node:events": EventEmitter,
  "node:querystring": qs,
  "node:url": { URL, URLSearchParams, parse: (s) => { const u = new URL(s); return { protocol: u.protocol, host: u.host, hostname: u.hostname, port: u.port || null, pathname: u.pathname, search: u.search || null, query: u.search.slice(1) || null, hash: u.hash || null, href: u.href }; }, format: (u) => String(u.href ?? u) },
  "node:path": posix, "node:path/posix": posix,
  "node:string_decoder": { StringDecoder },
  "node:timers": { setTimeout, setInterval, clearTimeout, clearInterval: clearTimeout, setImmediate, clearImmediate: clearTimeout },
  "node:timers/promises": { setTimeout: (ms, v) => new Promise((ok) => setTimeout(() => ok(v), ms)), setImmediate: (v) => new Promise((ok) => setImmediate(() => ok(v))) },
  "node:zlib": zlib,
  "node:process": process,
  "node:punycode": { toASCII: (d) => new URL(`http://${d}`).hostname, toUnicode: (d) => d },
  bun: Bun,
  "bun:sqlite": { Database, Statement, default: Database },
};
for (const k of Object.keys(builtins)) if (k.startsWith("node:")) builtins[k.slice(5)] = builtins[k];
// Each module's own default, for `import x from`.
const modules = {};
for (const [k, v] of Object.entries(builtins)) modules[k] = v;

// `require`, for what CommonJS files ask for: the same modules, and the request file's folder's
// files, each run once.
const required = new Map();
const requireFrom = (from) => (name) => {
  name = String(name);
  if (own(G.__modules, name)) return G.__modules[name];
  const bare = name.replace(/^node:/, "");
  if (NONE.includes(bare) || name.startsWith("node:") || name.startsWith("bun:"))
    throw new Error(`Ferry has no ${name}: a script gets no files, programs or network.`);
  if (!name.startsWith("./") && !name.startsWith("../"))
    throw new Error(`A script can't require ${name}: only files in the request file's folder (./name), and Node's and Bun's modules that Ferry has.`);
  const f = JSON.parse(ferry.file(from, name));
  if (f.error) throw new Error(f.error);
  if (required.has(f.module)) return required.get(f.module).exports;
  const module = { exports: {}, id: f.module, filename: f.module, loaded: false };
  required.set(f.module, module);
  if (f.json) {
    module.exports = JSON.parse(f.code);
    return module.exports;
  }
  if (/^\s*(import\s[^(]|export\s)/m.test(f.code)) throw new Error(`${name} is an ES module: import it instead.`);
  const run = ferry.script(`(function (exports, require, module, __filename, __dirname) {${f.code}\n})`, f.module);
  // Named as in the request file's folder.
  const file = f.module.replace(/^ferry:file\//, "");
  const dir = file.includes("/") ? file.replace(/\/[^/]*$/, "") : ".";
  run.call(module.exports, module.exports, requireFrom(f.module), module, file, dir);
  module.loaded = true;
  return module.exports;
};

put(G, {
  console, TextEncoder, TextDecoder, structuredClone, queueMicrotask, setTimeout, setInterval, clearTimeout,
  clearInterval: clearTimeout, setImmediate, clearImmediate: clearTimeout, performance,
  Event, EventTarget, CustomEvent, DOMException, AbortController, AbortSignal,
  URL, URLSearchParams, Headers, Blob, File, FormData, Request, Response, fetch,
  crypto, CryptoKey, Intl, Buffer, process, Bun, require: requireFrom(""), global: G, self: G,
  navigator: { userAgent: "Ferry", language: DEFAULT_LOCALE, languages: [DEFAULT_LOCALE], hardwareConcurrency: 1, onLine: true },
});

G.__modules = modules;
G.__web = {
  utf8, fromUtf8, toHex, fromHex, toBase64, fromBase64, bytes, join, inspect, deepEquals, logs, log, random, randomUUID,
  digest, cookieOf, EXIT, URLSearchParams, Headers, setSender: (f) => void (sender = f),
};
})();
