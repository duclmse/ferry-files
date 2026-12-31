// What `api/js.rs` runs in QuickJS, as a module, before a request's script: it reads the request,
// its answer, the variables and the script from `__given`, runs the script, and leaves what it did
// in `__done`. The `sandbox:` modules are hello_api's; `client`, `request` and `response` are
// JetBrains'. QuickJS has no files, programs or network: all a script reaches is `__ferry`'s
// functions, which this takes and hides.

const ferry = globalThis.__ferry;
const given = JSON.parse(globalThis.__given);
delete globalThis.__ferry;
delete globalThis.__given;

const own = (o, k) => Object.prototype.hasOwnProperty.call(o, k);

// Bytes: Uint8Arrays, to and from text, hex and base64.
const utf8 = (s) => {
  const out = [];
  for (const ch of String(s)) {
    let c = ch.codePointAt(0);
    if (c < 0x80) out.push(c);
    else if (c < 0x800) out.push(0xc0 | (c >> 6), 0x80 | (c & 63));
    else if (c < 0x10000) out.push(0xe0 | (c >> 12), 0x80 | ((c >> 6) & 63), 0x80 | (c & 63));
    else out.push(0xf0 | (c >> 18), 0x80 | ((c >> 12) & 63), 0x80 | ((c >> 6) & 63), 0x80 | (c & 63));
  }
  return Uint8Array.from(out);
};
const fromUtf8 = (b) => {
  let s = "";
  for (let i = 0; i < b.length; ) {
    const c = b[i++];
    let n =
      c < 0x80 ? c
      : c < 0xe0 ? ((c & 31) << 6) | (b[i++] & 63)
      : c < 0xf0 ? ((c & 15) << 12) | ((b[i++] & 63) << 6) | (b[i++] & 63)
      : ((c & 7) << 18) | ((b[i++] & 63) << 12) | ((b[i++] & 63) << 6) | (b[i++] & 63);
    if (Number.isNaN(n)) n = 0xfffd;
    s += String.fromCodePoint(n);
  }
  return s;
};
const toHex = (b) => Array.from(b, (x) => x.toString(16).padStart(2, "0")).join("");
const fromHex = (s) => Uint8Array.from(String(s).match(/../g) ?? [], (h) => parseInt(h, 16));
const latin = (b) => Array.from(b, (x) => String.fromCharCode(x)).join("");
const toBase64 = (b, url) => {
  const s = btoa(latin(b));
  return url ? s.replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "") : s;
};
const fromBase64 = (s) => {
  let t = String(s).replace(/-/g, "+").replace(/_/g, "/").replace(/\s/g, "");
  while (t.length % 4) t += "=";
  return Uint8Array.from(atob(t), (c) => c.charCodeAt(0));
};
const bytes = (s, encoding = "utf8") => {
  if (s instanceof Uint8Array) return s;
  if (s instanceof ArrayBuffer) return new Uint8Array(s);
  const e = String(encoding).toLowerCase();
  if (e === "hex") return fromHex(s);
  if (e === "base64" || e === "base64url") return fromBase64(s);
  if (e === "latin1" || e === "binary" || e === "ascii") return Uint8Array.from(String(s), (c) => c.charCodeAt(0) & 255);
  return utf8(s);
};

class TextEncoder {
  get encoding() { return "utf-8"; }
  encode(s = "") { return utf8(s); }
}
class TextDecoder {
  get encoding() { return "utf-8"; }
  decode(b) { return b == null ? "" : fromUtf8(b instanceof Uint8Array ? b : new Uint8Array(b.buffer ?? b)); }
}

// How Node shows a value in a log line.
const inspect = (v, depth = 0, seen = new Set()) => {
  if (typeof v === "string") return depth ? JSON.stringify(v) : v;
  if (typeof v === "function") return `[Function: ${v.name || "(anonymous)"}]`;
  if (typeof v === "bigint") return `${v}n`;
  if (typeof v === "symbol") return v.toString();
  if (v === null || typeof v !== "object") return String(v);
  if (seen.has(v)) return "[Circular]";
  if (v instanceof Date) return v.toISOString();
  if (v instanceof RegExp) return String(v);
  if (v instanceof Error) return v.stack ? `${v.name}: ${v.message}` : String(v);
  if (depth > 2) return Array.isArray(v) ? "[Array]" : "[Object]";
  seen.add(v);
  const inner = (x) => inspect(x, depth + 1, seen);
  let out;
  if (Array.isArray(v) || ArrayBuffer.isView(v)) {
    const items = Array.from(v, inner);
    out = items.length ? `[ ${items.join(", ")} ]` : "[]";
  } else if (v instanceof Map) {
    out = `Map(${v.size}) { ${[...v].map(([k, x]) => `${inner(k)} => ${inner(x)}`).join(", ")} }`;
  } else if (v instanceof Set) {
    out = `Set(${v.size}) { ${[...v].map(inner).join(", ")} }`;
  } else {
    const key = (k) => (/^[A-Za-z_$][\w$]*$/.test(k) ? k : JSON.stringify(k));
    const items = Object.keys(v).map((k) => `${key(k)}: ${inner(v[k])}`);
    out = items.length ? `{ ${items.join(", ")} }` : "{}";
  }
  seen.delete(v);
  return out;
};

const deepEquals = (a, b) => {
  if (Object.is(a, b)) return true;
  if (typeof a !== "object" || typeof b !== "object" || a === null || b === null) return false;
  if (Object.getPrototypeOf(a) !== Object.getPrototypeOf(b)) return false;
  if (a instanceof Date) return a.getTime() === b.getTime();
  if (a instanceof Map || a instanceof Set) {
    if (a.size !== b.size) return false;
    if (a instanceof Set) return [...a].every((x) => b.has(x));
    return [...a].every(([k, x]) => b.has(k) && deepEquals(x, b.get(k)));
  }
  const ka = Object.keys(a), kb = Object.keys(b);
  return ka.length === kb.length && ka.every((k) => own(b, k) && deepEquals(a[k], b[k]));
};
const copy = (v) => (v == null ? v : JSON.parse(JSON.stringify(v)));
const structuredClone = (v) => {
  const seen = new Map();
  const c = (x) => {
    if (x === null || typeof x !== "object") return x;
    if (seen.has(x)) return seen.get(x);
    if (x instanceof Date) return new Date(x.getTime());
    if (x instanceof RegExp) return new RegExp(x.source, x.flags);
    if (ArrayBuffer.isView(x)) return x.slice();
    if (x instanceof Map) { const m = new Map(); seen.set(x, m); for (const [k, y] of x) m.set(c(k), c(y)); return m; }
    if (x instanceof Set) { const s = new Set(); seen.set(x, s); for (const y of x) s.add(c(y)); return s; }
    const o = Array.isArray(x) ? [] : {};
    seen.set(x, o);
    for (const k of Object.keys(x)) o[k] = c(x[k]);
    return o;
  };
  return c(v);
};

// Logs.
const logs = [];
const log = (...a) => void logs.push(a.map((v) => inspect(v)).join(" "));
const console = {};
for (const k of ["log", "info", "warn", "error", "debug", "trace"]) console[k] = log;

// Timers: Ferry waits for the next when nothing else is left to run (`js.rs`).
const timers = new Map();
let timerIds = 0;
const setTimeout = (f, ms = 0, ...args) => {
  const id = ++timerIds;
  timers.set(id, { at: Date.now() + Math.max(0, Number(ms) || 0), run: () => f(...args) });
  return id;
};
const clearTimeout = (id) => void timers.delete(id);
const setInterval = (f, ms = 0, ...args) => {
  const id = ++timerIds;
  const every = Math.max(1, Number(ms) || 0);
  const again = () => {
    timers.set(id, { at: Date.now() + every, run: () => { again(); f(...args); } });
  };
  again();
  return id;
};
globalThis.__timers = {
  // How long until the next timer is due, in milliseconds; -1 without one.
  next: () => {
    let first = null;
    for (const t of timers.values()) if (!first || t.at < first.at) first = t;
    return first ? Math.max(0, first.at - Date.now()) : -1;
  },
  fire: () => {
    let first = null;
    for (const [id, t] of timers) if (!first || t.at < first[1].at) first = [id, t];
    if (!first) return;
    timers.delete(first[0]);
    first[1].run();
  },
};

// Form fields: what URLSearchParams has, enough for a body.
class URLSearchParams {
  constructor(init = "") {
    this.list = [];
    if (typeof init === "string") {
      for (const p of init.replace(/^\?/, "").split("&").filter(Boolean)) {
        const [k, ...v] = p.split("=");
        const d = (s) => decodeURIComponent(s.replace(/\+/g, " "));
        this.list.push([d(k), d(v.join("="))]);
      }
    } else if (init instanceof URLSearchParams) this.list = init.list.map((p) => [...p]);
    else if (Array.isArray(init)) this.list = init.map(([k, v]) => [String(k), String(v)]);
    else if (init) this.list = Object.entries(init).map(([k, v]) => [k, String(v)]);
  }
  append(k, v) { this.list.push([String(k), String(v)]); }
  set(k, v) { this.delete(k); this.append(k, v); }
  get(k) { return this.list.find(([n]) => n === k)?.[1] ?? null; }
  getAll(k) { return this.list.filter(([n]) => n === k).map(([, v]) => v); }
  has(k) { return this.list.some(([n]) => n === k); }
  delete(k) { this.list = this.list.filter(([n]) => n !== k); }
  entries() { return this.list[Symbol.iterator](); }
  [Symbol.iterator]() { return this.entries(); }
  forEach(f) { for (const [k, v] of this.list) f(v, k, this); }
  toString() {
    const e = (s) => encodeURIComponent(s).replace(/%20/g, "+");
    return this.list.map(([k, v]) => `${e(k)}=${e(v)}`).join("&");
  }
}

// Variables, by where they're kept (`Vars` in api.rs). `local` lasts for this request
// (pm.variables, request.variables); the others for the run. Kept as text, and read back by this
// script as they were set.
const words = (v) => (typeof v === "string" ? v : v == null ? "" : (JSON.stringify(v) ?? String(v)));
const set = new Map();
const unset = new Set();
const scope = (from, told = true) => {
  const all = new Map(Object.entries(from));
  const gone = (k) => {
    if (all.delete(k) && told) set.delete(k), unset.add(k);
  };
  return {
    all,
    get: (k) => all.get(String(k)),
    set: (k, v) => {
      all.set(String(k), v);
      if (told) unset.delete(String(k)), set.set(String(k), v);
    },
    has: (k) => all.has(String(k)),
    unset: (k) => gone(String(k)),
    clear: () => [...all.keys()].forEach(gone),
    toObject: () => Object.fromEntries(all),
    replaceIn: (s) => fill(s, (k) => all.get(k)),
  };
};
const globals = scope(given.vars.globals);
const collection = scope(given.vars.file);
const clientGlobals = scope(given.vars.client);
const environment = scope(given.vars.environment);
const runtime = scope(given.vars.runtime);
const local = scope(given.local, false);
environment.name = given.vars.env_name;
// The later wins.
const scopes = [globals, collection, clientGlobals, environment, runtime, local];
const variables = {
  ...local,
  get: (k) => scopes.findLast((s) => s.has(k))?.get(k),
  has: (k) => scopes.some((s) => s.has(k)),
  toObject: () => Object.assign({}, ...scopes.map((s) => s.toObject())),
  replaceIn: (s) => fill(s, variables.get),
};
const random = (n) => fromHex(ferry.random(n));
const randomUUID = () => {
  const b = random(16);
  b[6] = (b[6] & 15) | 0x40;
  b[8] = (b[8] & 63) | 0x80;
  const h = toHex(b);
  return `${h.slice(0, 8)}-${h.slice(8, 12)}-${h.slice(12, 16)}-${h.slice(16, 20)}-${h.slice(20)}`;
};
const dynamic = {
  $guid: () => randomUUID(),
  $randomUUID: () => randomUUID(),
  $timestamp: () => String(Math.floor(Date.now() / 1000)),
  $isoTimestamp: () => new Date().toISOString(),
  $randomInt: () => String(Math.floor(Math.random() * 1001)),
};
const fill = (s, get) =>
  String(s).replace(/\{\{([^{}]+)\}\}/g, (all, name) => {
    name = name.trim();
    const v = get(name);
    return v !== undefined ? words(v) : own(dynamic, name) ? dynamic[name]() : all;
  });

// Headers: a list of [name, value].
const same = (a, b) => String(a).toLowerCase() === String(b).toLowerCase();
const find = (list, name) => list.find(([k]) => same(k, name))?.[1] ?? null;
const put = (list, name, value) => {
  const was = list.find(([k]) => same(k, name));
  if (was) was[1] = String(value);
  else list.push([String(name), String(value)]);
};
const drop = (list, name) => {
  for (let i = list.length - 1; i >= 0; i--) if (same(list[i][0], name)) list.splice(i, 1);
};
const pairs = (h) =>
  h == null ? []
  : typeof h === "string" ? h.split("\n").filter((l) => l.includes(":")).map((l) => [l.slice(0, l.indexOf(":")).trim(), l.slice(l.indexOf(":") + 1).trim()])
  : Array.isArray(h) ? h.filter((p) => Array.isArray(p) || !p.disabled).map((p) => (Array.isArray(p) ? p : [p.key, p.value]).map(String))
  : typeof h.entries === "function" ? [...h.entries()].map((p) => p.map(String))
  : Object.entries(h).map(([k, v]) => [k, String(v)]);

// Requests a script sends (pm.sendRequest, fetch): Ferry sends them, one at a time, and the
// script waits for each.
const send = async (r) => {
  const asked = {
    method: String(r.method || "GET").toUpperCase(),
    url: variables.replaceIn(r.url),
    headers: pairs(r.headers).map((p) => p.map((s) => variables.replaceIn(s))),
    body: r.body == null ? null : variables.replaceIn(r.body),
  };
  const got = JSON.parse(ferry.send(JSON.stringify(asked)));
  logs.push(`sent ${asked.method} ${asked.url}: ${got.error ?? got.status}`);
  if (got.error) throw new Error(got.error);
  return got;
};
class Headers {
  constructor(h) { this.list = pairs(h); }
  get(n) { const all = this.list.filter(([k]) => same(k, n)).map(([, v]) => v); return all.length ? all.join(", ") : null; }
  has(n) { return find(this.list, n) !== null; }
  set(n, v) { drop(this.list, n); this.list.push([String(n), String(v)]); }
  append(n, v) { this.list.push([String(n), String(v)]); }
  delete(n) { drop(this.list, n); }
  entries() { return this.list.map(([k, v]) => [k.toLowerCase(), v])[Symbol.iterator](); }
  [Symbol.iterator]() { return this.entries(); }
  forEach(f) { for (const [k, v] of this.entries()) f(v, k, this); }
}
const fetched = async (url, o = {}) => {
  if (url !== null && typeof url === "object" && !(url instanceof URLSearchParams)) url = url.url ?? url.href ?? url;
  const { body } = o;
  if (body != null && typeof body !== "string" && !(body instanceof URLSearchParams))
    throw new Error("fetch takes text as its body here.");
  const r = await send({ url: String(url), method: o.method, headers: o.headers, body: body?.toString() });
  // 204, 205 and 304 come without a body.
  const text = [101, 204, 205, 304].includes(r.status) ? "" : r.body;
  return {
    status: r.status, statusText: r.reason, ok: r.ok, url: String(url), redirected: false,
    headers: new Headers(r.headers),
    text: async () => text,
    json: async () => JSON.parse(text),
    arrayBuffer: async () => utf8(text).buffer,
  };
};
const sentBody = (b) => {
  if (b == null || typeof b === "string") return [b ?? null, null];
  const list = (l) => (l || []).filter((p) => !p.disabled).map((p) => [variables.replaceIn(p.key), variables.replaceIn(p.value ?? "")]);
  if (b.mode === "raw") return [b.raw ?? "", null];
  if (b.mode === "urlencoded") return [new URLSearchParams(typeof b.urlencoded === "string" ? b.urlencoded : list(b.urlencoded)).toString(), "application/x-www-form-urlencoded"];
  throw new Error(`pm.sendRequest can't send a ${b.mode || "nameless"} body here: use raw or urlencoded.`);
};
const sendRequest = (r, then) => {
  const go = async () => {
    if (typeof r === "string") return answer(await send({ url: r }));
    const headers = pairs(r.header ?? r.headers);
    const [body, kind] = sentBody(r.body);
    if (kind && find(headers, "content-type") === null) headers.push(["Content-Type", kind]);
    return answer(await send({ url: r.url?.raw ?? r.url, method: r.method, headers, body }));
  };
  const got = go();
  if (typeof then !== "function") return got;
  // The script's end waits for its callback.
  const called = got.then((a) => then(null, a), (e) => then(e, null));
  waiting.push(called);
  return called.then(() => got);
};

// pm.expect: Chai's words, a check that fails throwing.
const show = (v) => (v === undefined ? "undefined" : typeof v === "function" ? "a function" : (JSON.stringify(v) ?? String(v)));
const FLUENT = "to be been is have that which and has with at of same but does deep".split(" ");
const chain = (value, not = false, deep = false) => {
  const c = {};
  const check = (ok, said) => {
    if (not ? ok : !ok) throw new Error(`Expected ${show(value)} ${not ? "not " : ""}${said}`);
    return c;
  };
  const getter = (name, get) => Object.defineProperty(c, name, { get, enumerable: true });
  for (const w of FLUENT) getter(w, () => (w === "deep" ? chain(value, not, true) : c));
  getter("not", () => chain(value, !not, deep));
  const is = {
    ok: [() => !!value, "to be truthy"],
    true: [() => value === true, "to be true"],
    false: [() => value === false, "to be false"],
    null: [() => value === null, "to be null"],
    undefined: [() => value === undefined, "to be undefined"],
    exist: [() => value != null, "to exist"],
    empty: [() => value == null || (typeof value === "object" ? Object.keys(value).length === 0 : value === ""), "to be empty"],
  };
  for (const [name, [ok, said]] of Object.entries(is)) getter(name, () => check(ok(), said));
  const alias = (names, f) => names.split(" ").forEach((n) => (c[n] = f));
  const type = Array.isArray(value) ? "array" : value === null ? "null" : typeof value;
  alias("equal equals eq", (v) => check(deep ? deepEquals(value, v) : value === v, `to equal ${show(v)}`));
  alias("eql eqls", (v) => check(deepEquals(value, v), `to equal ${show(v)}`));
  const has = (v) =>
    typeof value === "string" ? value.includes(String(v))
    : Array.isArray(value) ? value.some((x) => deepEquals(x, v))
    : value === null || typeof value !== "object" ? false
    : v !== null && typeof v === "object" ? Object.entries(v).every(([k, x]) => own(value, k) && deepEquals(value[k], x))
    : own(value, v);
  alias("include includes contain contains", (v) => check(has(v), `to include ${show(v)}`));
  alias("a an", (t) => check(type === String(t).toLowerCase(), `to be a ${t}`));
  alias("above greaterThan gt", (n) => check(value > n, `to be above ${show(n)}`));
  alias("below lessThan lt", (n) => check(value < n, `to be below ${show(n)}`));
  alias("least gte", (n) => check(value >= n, `to be at least ${show(n)}`));
  alias("most lte", (n) => check(value <= n, `to be at most ${show(n)}`));
  alias("within", (a, b) => check(value >= a && value <= b, `to be from ${show(a)} to ${show(b)}`));
  alias("oneOf", (l) => check(l.some((x) => x === value), `to be one of ${show(l)}`));
  alias("property", (k, ...v) => {
    const there = value != null && Object(value)[k] !== undefined;
    return check(there && (!v.length || deepEquals(value[k], v[0])), `to have the property ${show(k)}${v.length ? ` as ${show(v[0])}` : ""}`);
  });
  alias("keys key", (...k) => {
    const keys = k.flat();
    const there = value === null || typeof value !== "object" ? [] : Object.keys(value);
    return check(keys.length === there.length && keys.every((x) => there.includes(x)), `to have the keys ${show(keys)}`);
  });
  alias("members", (l) => check(Array.isArray(value) && value.length === l.length && l.every(has), `to have the members ${show(l)}`));
  alias("lengthOf length", (n) => check(value?.length === n, `to have the length ${n}`));
  alias("match", (re) => check(re.test(String(value)), `to match ${re}`));
  alias("string", (s) => check(typeof value === "string" && value.includes(s), `to include ${show(s)}`));
  alias("startsWith", (s) => check(String(value).startsWith(s), `to start with ${show(s)}`));
  alias("endsWith", (s) => check(String(value).endsWith(s), `to end with ${show(s)}`));
  alias("status", (n) => check((value !== null && typeof value === "object" ? value.code || value.status : value) === n, `to have the status ${n}`));
  return c;
};

// sandbox:test's expect: Jest's words, a check that fails noted and the script going on.
const failures = [];
class Assertion {
  constructor(value, not) {
    this.value = value;
    this.negated = not;
    if (!not) this.not = new Assertion(value, true);
  }
  check(ok, said, msg) {
    if (this.negated ? ok : !ok) failures.push(msg || `Expected ${show(this.value)} ${this.negated ? "not " : ""}${said}`);
    return this;
  }
  toBe(v, msg) { return this.check(this.value === v, `to be ${show(v)}`, msg); }
  toEqual(v, msg) { return this.check(deepEquals(this.value, v), `to equal ${show(v)}`, msg); }
  toContain(v, msg) {
    const a = this.value;
    const ok = typeof a === "string" ? a.includes(String(v)) : Array.isArray(a) && a.some((x) => deepEquals(x, v));
    return this.check(ok, `to contain ${show(v)}`, msg);
  }
  toMatch(re, msg) { return this.check(new RegExp(re).test(String(this.value)), `to match ${re}`, msg); }
  toHaveLength(n, msg) { return this.check(this.value?.length === n, `to have the length ${n}`, msg); }
  toBeTruthy(msg) { return this.check(!!this.value, "to be truthy", msg); }
  toBeFalsy(msg) { return this.check(!this.value, "to be falsy", msg); }
  toBeNull(msg) { return this.check(this.value === null, "to be null", msg); }
  toBeUndefined(msg) { return this.check(this.value === undefined, "to be undefined", msg); }
  toBeDefined(msg) { return this.check(this.value !== undefined, "to be defined", msg); }
  toBeGreaterThan(n, msg) { return this.check(this.value > n, `to be greater than ${show(n)}`, msg); }
  toBeLessThan(n, msg) { return this.check(this.value < n, `to be less than ${show(n)}`, msg); }
}

// Tests. Those that take time are waited for at the end of the script.
const waiting = [];
const EXIT = new Error("client.exit() ended the script.");
const test = (name, f) => {
  const failed = (e) => {
    if (e === EXIT) throw e;
    failures.push(`${name}: ${e?.message ?? e}`);
  };
  try {
    const got = f();
    if (typeof got?.then === "function") {
      const done = got.then(() => {}, failed);
      waiting.push(done);
      return done;
    }
  } catch (e) {
    failed(e);
  }
};
const results = () => Object.freeze({ pass: failures.length === 0, failures: [...failures] });

const readHeaders = (list) => ({
  get: (n) => find(list, n),
  has: (n) => find(list, n) !== null,
  toObject: () => Object.fromEntries(list),
});
const answer = (raw) => {
  if (!raw) return null;
  const headers = readHeaders(raw.headers);
  const must = (ok, said) => {
    if (!ok) throw new Error(said);
  };
  const text = () => raw.body;
  const json = () => JSON.parse(raw.body || "null");
  const to = {
    have: {
      status: (s) => must(typeof s === "string" ? same(s, raw.reason) : raw.status === s, `Expected status ${s} but got ${raw.status} ${raw.reason}`),
      header: (n, v) => must(v === undefined ? headers.has(n) : headers.get(n) === String(v), `Expected the header ${n}${v === undefined ? "" : `: ${v}`}`),
      body: (b) => must(b === undefined ? raw.body !== "" : raw.body === b, "Expected another body"),
      jsonBody: (b) => must(b === undefined ? json() !== undefined : deepEquals(json(), b), "Expected another JSON body"),
    },
    be: {
      get ok() { must(raw.ok, `Expected a 2xx status but got ${raw.status}`); return true; },
      get success() { return to.be.ok; },
      get json() { try { json(); } catch { must(false, "Expected a JSON body"); } return true; },
    },
  };
  return {
    code: raw.status, status: raw.status, reason: () => raw.reason, ok: raw.ok, headers, text, json, to,
    responseTime: raw.response_time_ms, responseSize: raw.body.length, redirected: false,
  };
};

// The request. A pre-script changes this one, or returns another.
const request = given.request;
const before = !given.response;
const pm = {
  test, expect: (v) => chain(v), sendRequest,
  environment, collectionVariables: collection, globals, variables,
  response: answer(given.response),
  request: {
    get url() { return request.url; },
    set url(v) { request.url = String(v); },
    get method() { return request.method; },
    set method(v) { request.method = String(v); },
    get body() { return request.body; },
    set body(v) { request.body = v == null ? null : words(v?.mode === "raw" ? v.raw : v); },
    headers: {
      ...readHeaders(request.headers),
      add: (h) => void request.headers.push([String(h.key), String(h.value)]),
      upsert: (h) => put(request.headers, h.key, h.value),
      remove: (n) => drop(request.headers, n),
    },
  },
  info: Object.freeze({ eventName: before ? "prerequest" : "test", iterationCount: 1, iteration: 0, requestName: given.name, requestId: "" }),
  visualizer: { set: () => log("pm.visualizer: Ferry shows no pages.") },
};
const raw = given.response;
const res = {
  status: raw?.status ?? null, body: raw?.body ?? "", headers: raw?.headers ?? [],
  getStatus: () => res.status, getBody: () => res.body, getHeaders: () => res.headers,
  getHeader: (n) => find(res.headers, n), getResponseTime: () => raw?.response_time_ms ?? 0, getSize: () => res.body.length,
};
const req = {
  get url() { return request.url; }, get method() { return request.method; },
  get headers() { return request.headers; }, get body() { return request.body; },
  getUrl: () => request.url, getMethod: () => request.method, getBody: () => request.body,
  getHeaders: () => request.headers, getHeader: (n) => find(request.headers, n),
  setUrl: (v) => void (pm.request.url = v), setMethod: (v) => void (pm.request.method = v),
  setBody: (v) => void (pm.request.body = v), setHeader: (n, v) => put(request.headers, n, v),
};
const bru = {
  getEnvVar: environment.get, setEnvVar: environment.set, hasEnvVar: environment.has, deleteEnvVar: environment.unset,
  getVar: runtime.get, setVar: runtime.set, hasVar: runtime.has, deleteVar: runtime.unset,
  getGlobalEnvVar: globals.get, setGlobalEnvVar: globals.set, getCollectionVar: collection.get,
  getEnvName: () => environment.name, interpolate: variables.replaceIn,
};
const wrapResponse = (r) => answer({ reason: "", ...r });

// A Set-Cookie header, read as a browser reads one.
const cookie = (line) => {
  const [first, ...rest] = String(line).split(";").map((p) => p.trim());
  const at = first.indexOf("=");
  const c = {
    name: at < 0 ? first : first.slice(0, at), value: at < 0 ? "" : decodeURIComponent(first.slice(at + 1)),
    domain: null, path: "/", expires: null, maxAge: null, secure: false, httpOnly: false, sameSite: "lax", partitioned: false,
  };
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

// JetBrains' HTTP Client: client, request, response, and more of crypto.
const headersKept = given.vars.headers;
const none = (v) => (v === undefined ? null : v);
const later = [];
const client = {
  // Run when the script is over, as there.
  test: (name, f) => void later.push(() => test(name, f)),
  assert: (ok, message) => {
    if (!ok) throw new Error(message ?? "The check failed.");
  },
  log,
  exit: () => {
    throw EXIT;
  },
  global: {
    get: (k) => none(clientGlobals.get(k)), set: clientGlobals.set, isEmpty: () => clientGlobals.all.size === 0,
    clear: clientGlobals.unset, clearAll: clientGlobals.clear,
    headers: {
      set: (k, v) => {
        if (v === null) return client.global.headers.clear(k);
        put(headersKept, k, v);
        if (before && find(request.headers, k) === null) put(request.headers, k, v);
      },
      clear: (k) => drop(headersKept, k),
    },
  },
};
const reads = (s) => ({ get: (k) => none(s.get(k)) });
const written = given.raw ?? request;
// `request.url()` after the answer, `request.url.getRaw()` before.
const both = (now, was) => Object.assign(() => now(), { getRaw: () => was, tryGetSubstituted: () => variables.replaceIn(now()) });
const header = ([name, value]) => ({
  name, value: () => value, getRawValue: () => find(written.headers, name) ?? value,
  tryGetSubstitutedValue: () => variables.replaceIn(value), tryGetSubstituted: () => variables.replaceIn(value),
});
const jbRequest = {
  get method() { return request.method; },
  url: both(() => request.url, written.url),
  body: both(() => request.body ?? "", written.body ?? ""),
  headers: {
    all: () => request.headers.map(header),
    findByName: (n) => {
      const h = request.headers.find(([k]) => same(k, n));
      return h ? header(h) : null;
    },
  },
  environment: reads(environment),
  variables: { ...reads(local), set: local.set, clearAll: local.clear },
  iteration: () => 0,
};
client.variables = {
  global: client.global, environment: reads(environment), request: jbRequest.variables,
  file: { ...reads(collection), set: collection.set },
};
const jbResponse = (r) => {
  const valuesOf = (n) => r.headers.filter(([k]) => same(k, n)).map(([, v]) => v);
  const [type, ...more] = (valuesOf("content-type")[0] ?? "").split(";").map((p) => p.trim());
  const cookies = () => valuesOf("set-cookie").map(cookie);
  let body = r.body;
  if (/[/+]json$/i.test(type)) try { body = JSON.parse(r.body); } catch {}
  return {
    status: r.status, body,
    headers: { valueOf: (n) => valuesOf(n)[0] ?? null, valuesOf },
    contentType: { mimeType: type, charset: more.find((p) => /^charset=/i.test(p))?.slice(8).replace(/"/g, "") ?? "" },
    cookies, cookiesByName: (n) => cookies().filter((c) => c.name === n),
  };
};

// Hashes: what's added is kept here, and Ferry makes the digest (`js.rs`).
const digest = (algorithm, data, key = null) => fromHex(ferry.digest(algorithm, key === null ? null : toHex(key), toHex(data)));
const join = (parts) => {
  const all = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
  let at = 0;
  for (const p of parts) all.set(p, at), (at += p.length);
  return all;
};
const hasher = (algorithm, key = null) => {
  const parts = [];
  const more = (b) => (parts.push(b), hash);
  const hash = {
    updateWithText: (s, encoding = "utf8") => more(bytes(String(s), encoding)),
    updateWithHex: (s) => more(fromHex(s)),
    updateWithBase64: (s) => more(fromBase64(s)),
    digest: () => {
      const d = digest(algorithm, join(parts), key);
      return { toHex: () => toHex(d), toBase64: (urlSafe) => toBase64(d, urlSafe) };
    },
  };
  return hash;
};
const hashes = { hmac: {} };
for (const a of ["md5", "sha1", "sha224", "sha256", "sha384", "sha512", "sha3"]) {
  const name = (bits) => (a === "sha3" ? `sha3-${bits ?? 256}` : a);
  hashes[a] = (bits) => hasher(name(bits));
  hashes.hmac[a] = (bits) => ({
    withTextSecret: (s, encoding = "utf8") => hasher(name(bits), bytes(String(s), encoding)),
    withHexSecret: (s) => hasher(name(bits), fromHex(s)),
    withBase64Secret: (s) => hasher(name(bits), fromBase64(s)),
  });
}
const crypto = {
  randomUUID,
  getRandomValues: (a) => {
    const b = random(a.byteLength);
    new Uint8Array(a.buffer, a.byteOffset, a.byteLength).set(b);
    return a;
  },
  ...hashes,
};

// sandbox:kv is kept for the run; sandbox:sqlite's database, in memory, for this script.
const kept = new Map(Object.entries(given.vars.kv));
const kv = {
  get: async (k) => copy(kept.get(String(k))) ?? null,
  set: async (k, v) => void kept.set(String(k), JSON.parse(JSON.stringify(v ?? null))),
  delete: async (k) => void kept.delete(String(k)),
  list: async (prefix = "") => [...kept.keys()].filter((k) => k.startsWith(prefix)).sort(),
};
const bound = (l = []) => l.map((v) => (v === undefined ? null : typeof v === "boolean" ? Number(v) : v instanceof Uint8Array ? { blob: toBase64(v) } : v !== null && typeof v === "object" ? JSON.stringify(v) : v));
const sql = (text, params, rows) => {
  const got = JSON.parse(ferry.sql(String(text), JSON.stringify(bound(params)), rows));
  if (got.error) throw new Error(got.error);
  return got.value;
};
const db = {
  query: async (text, params) => sql(text, params, true),
  execute: async (text, params) => sql(text, params, false),
};

const modules = {
  "sandbox:pm": { pm, test, expect: pm.expect, res, req, bru, results },
  "sandbox:test": { test, expect: (v) => new Assertion(v, false), wrapResponse, results },
  "sandbox:http": { fetch: fetched },
  "sandbox:kv": { kv },
  "sandbox:sqlite": { db },
  "sandbox:crypto": {
    crypto: {
      hash: async (a, data) => toHex(digest(String(a).toLowerCase(), bytes(data))),
      randomBytes: (n) => random(n),
      randomUUID,
    },
  },
};
// What `js.rs` loads a `sandbox:` module from.
globalThis.__modules = modules;

// The script, its imports taken out of it so that the rest can `await` and `return`, on the lines
// it had.
const code = given.code.replace(/\r\n/g, "\n");
let imports = "";
const body = code.replace(/^[ \t]*import\b(?!\s*[(.])[^;'"`]*?(["'])([^"'\n]*)\1[ \t]*;?/gm, (all, _, from) => {
  if (from.startsWith("sandbox:") && !own(modules, from)) imports ||= "!" + from;
  if (!imports.startsWith("!")) imports += all.replace(/\/\/.*/g, "").replace(/\s+/g, " ").trim().replace(/;?$/, "; ");
  return all.replace(/[^\n]/g, "");
});

const done = { logs, failures, request };
try {
  if (imports.startsWith("!")) throw new Error(`Ferry has no ${imports.slice(1)}.`);
  // As in hello_api, a script that names `pm` gets its expect, else the other.
  const { expect } = modules[/\bpm\./.test(code) ? "sandbox:pm" : "sandbox:test"];
  Object.assign(globalThis, {
    pm, res, req, bru, test, expect, results, wrapResponse, fetch: fetched, client, request: jbRequest,
    console, crypto, setTimeout, clearTimeout, setInterval, clearInterval: clearTimeout, structuredClone,
    TextEncoder, TextDecoder, URLSearchParams, Headers,
  });
  if (!before) globalThis.response = jbResponse(given.response);
  globalThis._request = copy(request);
  globalThis._response = copy(given.response);
  globalThis.sandbox = {
    readInput: (k) => copy({ _request: request, _response: given.response, _env: variables.toObject() }[k]),
    tags: () => ({ _test: given.name }),
  };
  const left = (e) => {
    if (e !== EXIT) throw e;
  };
  // On one line, for the script to keep its own.
  ferry.define(`${imports}export default async () => {${body}\n}`);
  const got = await (await import("ferry:script")).default().catch(left);
  for (const check of later) {
    try {
      check();
    } catch (e) {
      left(e);
    }
  }
  // What's waited for may add to it.
  for (let i = 0; i < waiting.length; i++) await waiting[i].catch(left);
  if (before && got && typeof got === "object") {
    if (got.url != null) request.url = String(got.url);
    if (got.method != null) request.method = String(got.method);
    if (got.body !== undefined) request.body = got.body === null ? null : words(got.body);
    // A list is all of them, as hello_api has it; an object adds or replaces some.
    if (Array.isArray(got.headers)) request.headers = pairs(got.headers);
    else for (const [k, v] of pairs(got.headers)) put(request.headers, k, v);
  } else if (!before && Array.isArray(got?.failures)) {
    for (const f of got.failures.map(words)) if (!failures.includes(f)) failures.push(f);
  }
} catch (e) {
  done.error = { message: String(e?.message ?? inspect(e)), name: String(e?.name ?? ""), stack: String(e?.stack ?? "") };
}
done.set = [...set].map(([k, v]) => [k, words(v)]);
done.unset = [...unset];
const text = ({ all }) => Object.fromEntries([...all].map(([k, v]) => [k, words(v)]));
done.local = text(local);
done.vars = {
  globals: text(globals), file: text(collection), client: text(clientGlobals), environment: text(environment), runtime: text(runtime),
  kv: Object.fromEntries(kept), headers: headersKept, env_name: given.vars.env_name,
};
globalThis.__done = JSON.stringify(done);
