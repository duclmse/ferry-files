// What `api/bun.rs` has Bun run (`bun -e`): it reads the request, its answer, the variables and
// the script from standard input as a line of JSON, runs the script, and writes what it did as
// another. The `sandbox:` modules are hello_api's, written for
// Bun; `client`, `request` and `response` are JetBrains'. Bun itself runs with no files, programs or network (`platform::confined`).

const { plugin, deepEquals, inspect } = require("bun");
const { writeSync } = require("fs");

// Lines to Ferry start with this; any other line the script writes is a log.
const MARK = "\u0001ferry ";
const tell = (o) => {
  let bytes = Buffer.from("\n" + MARK + JSON.stringify(o) + "\n");
  while (bytes.length) bytes = bytes.subarray(writeSync(1, bytes));
};

const reader = Bun.stdin.stream().getReader();
const decoder = new TextDecoder();
let pieces = [];
const line = async () => {
  for (;;) {
    const last = pieces.length - 1;
    const end = last < 0 ? -1 : pieces[last].indexOf("\n");
    if (end >= 0) {
      const rest = pieces[last].slice(end + 1);
      const got = pieces.slice(0, last).join("") + pieces[last].slice(0, end);
      pieces = rest ? [rest] : [];
      return got;
    }
    const { done, value } = await reader.read();
    if (done) throw new Error("Ferry has gone.");
    pieces.push(decoder.decode(value, { stream: true }));
  }
};

const given = JSON.parse(await line());
const copy = (v) => (v == null ? v : structuredClone(v));
const own = (o, k) => Object.prototype.hasOwnProperty.call(o, k);

// Logs.
const logs = [];
const log = (...a) => void logs.push(a.map((v) => (typeof v === "string" ? v : inspect(v))).join(" "));
for (const k of ["log", "info", "warn", "error", "debug", "trace"]) console[k] = log;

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
const dynamic = {
  $guid: () => crypto.randomUUID(),
  $randomUUID: () => crypto.randomUUID(),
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

// Requests a script sends (pm.sendRequest, fetch): Ferry sends them, one at a time.
let turn = Promise.resolve();
const send = (r) => {
  const asked = {
    method: String(r.method || "GET").toUpperCase(),
    url: variables.replaceIn(r.url),
    headers: pairs(r.headers).map((p) => p.map((s) => variables.replaceIn(s))),
    body: r.body == null ? null : variables.replaceIn(r.body),
  };
  const mine = turn.then(async () => {
    tell({ send: asked });
    const got = JSON.parse(await line());
    if (got.error) throw new Error(got.error);
    return got;
  });
  turn = mine.catch(() => {});
  return mine;
};
const fetched = async (url, o = {}) => {
  if (url instanceof Request) throw new Error("fetch takes an address here, not a Request.");
  const { body } = o;
  if (body != null && typeof body !== "string" && !(body instanceof URLSearchParams))
    throw new Error("fetch takes text as its body here.");
  const r = await send({ url: String(url), method: o.method, headers: o.headers, body: body?.toString() });
  // 204, 205 and 304 can't be made with a body.
  const bare = [101, 204, 205, 304].includes(r.status);
  return new Response(bare ? null : r.body, { status: r.status, headers: r.headers });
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
  const cookies = () => valuesOf("set-cookie").map((c) => Bun.Cookie.parse(c));
  let body = r.body;
  if (/[/+]json$/i.test(type)) try { body = JSON.parse(r.body); } catch {}
  return {
    status: r.status, body,
    headers: { valueOf: (n) => valuesOf(n)[0] ?? null, valuesOf },
    contentType: { mimeType: type, charset: more.find((p) => /^charset=/i.test(p))?.slice(8).replace(/"/g, "") ?? "" },
    cookies, cookiesByName: (n) => cookies().filter((c) => c.name === n),
  };
};
const from64 = (s) => Buffer.from(s, "base64");
const hasher = (h) => {
  const more = (b) => (h.update(b), hash);
  const hash = {
    updateWithText: (s, encoding = "utf8") => more(Buffer.from(String(s), encoding)),
    updateWithHex: (s) => more(Buffer.from(s, "hex")),
    updateWithBase64: (s) => more(from64(s)),
    digest: () => {
      const d = h.digest();
      return { toHex: () => d.toString("hex"), toBase64: (urlSafe) => d.toString(urlSafe ? "base64url" : "base64") };
    },
  };
  return hash;
};
const { createHash, createHmac } = require("crypto");
const hashes = { hmac: {} };
for (const a of ["md5", "sha1", "sha224", "sha256", "sha384", "sha512", "sha3"]) {
  const name = (bits) => (a === "sha3" ? `sha3-${bits ?? 256}` : a);
  const keyed = (n) => (key) => hasher(createHmac(n, key));
  hashes[a] = (bits) => hasher(createHash(name(bits)));
  hashes.hmac[a] = (bits) => ({
    withTextSecret: (s, encoding = "utf8") => keyed(name(bits))(Buffer.from(String(s), encoding)),
    withHexSecret: (s) => keyed(name(bits))(Buffer.from(s, "hex")),
    withBase64Secret: (s) => keyed(name(bits))(from64(s)),
  });
}

// sandbox:kv is kept for the run; sandbox:sqlite's database, in memory, for this script.
const kept = new Map(Object.entries(given.vars.kv));
const kv = {
  get: async (k) => copy(kept.get(String(k))) ?? null,
  set: async (k, v) => void kept.set(String(k), JSON.parse(JSON.stringify(v ?? null))),
  delete: async (k) => void kept.delete(String(k)),
  list: async (prefix = "") => [...kept.keys()].filter((k) => k.startsWith(prefix)).sort(),
};
let opened;
const database = () => (opened ??= new (require("bun:sqlite").Database)(":memory:"));
const bound = (l = []) => l.map((v) => (v === undefined ? null : typeof v === "boolean" ? Number(v) : v !== null && typeof v === "object" ? JSON.stringify(v) : v));
const db = {
  query: async (sql, params) =>
    database().prepare(sql).values(...bound(params)).map((row) => row.map((v) => (v instanceof Uint8Array ? Buffer.from(v).toString("base64") : v))),
  execute: async (sql, params) => database().run(sql, bound(params)).changes,
};

const hex = (algorithm, data) => new Bun.CryptoHasher(algorithm).update(data).digest("hex");
const modules = {
  "sandbox:pm": { pm, test, expect: pm.expect, res, req, bru, results },
  "sandbox:test": { test, expect: (v) => new Assertion(v, false), wrapResponse, results },
  "sandbox:http": { fetch: fetched },
  "sandbox:kv": { kv },
  "sandbox:sqlite": { db },
  "sandbox:crypto": {
    crypto: {
      hash: async (a, data) => hex(a, data),
      randomBytes: (n) => crypto.getRandomValues(new Uint8Array(n)),
      randomUUID: () => crypto.randomUUID(),
    },
  },
};

// Files a script imports: Ferry reads them, and each is a module here, named by its place in the
// request file's folder. What they import is found the same way.
const files = new Map();
const FROM = /^([ \t]*(?:import\b(?!\s*[(.])[^;'"`]*?|export\b\s*(?:type\b\s*)?(?:\*|\{)[^;'"`]*?\bfrom\s*))(["'])(\.{1,2}\/[^"'\n]*)\2/gm;
const wired = async (code, from) => {
  const names = new Map();
  for (const [, , , path] of code.matchAll(FROM)) {
    if (names.has(path)) continue;
    tell({ read: { from, path } });
    const got = JSON.parse(await line());
    if (got.error) throw new Error(got.error);
    names.set(path, `ferry:file/${got.name}`);
    if (files.has(got.name)) continue;
    files.set(got.name, "");
    files.set(got.name, await wired(got.code.replace(/\r\n/g, "\n"), got.name));
  }
  return code.replace(FROM, (_, start, q, path) => start + q + names.get(path) + q);
};

// The script, its imports taken out of it so that the rest can `await` and `return`, on the lines
// it had.
const code = given.code.replace(/\r\n/g, "\n");
let imports = "";
const body = code.replace(/^[ \t]*import\b(?!\s*[(.])[^;'"`]*?(["'])([^"'\n]*)\1[ \t]*;?/gm, (all, _, from) => {
  if (from.startsWith("sandbox:") && !own(modules, from)) imports ||= "!" + from;
  if (!imports.startsWith("!")) imports += all.replace(/\/\/.*/g, "").replace(/\s+/g, " ").trim().replace(/;?$/, ";\n");
  return all.replace(/[^\n]/g, "");
});

const done = { logs, failures, request };
try {
  if (imports.startsWith("!")) throw new Error(`Ferry has no ${imports.slice(1)}.`);
  // On one line, for the script to keep its own.
  imports = (await wired(imports, "")).replace(/\n/g, " ");
  plugin({
    name: "ferry",
    setup(b) {
      for (const [name, exports] of Object.entries(modules)) b.module(name, () => ({ exports, loader: "object" }));
      for (const [name, contents] of files) b.module(`ferry:file/${name}`, () => ({ contents, loader: /ts$/.test(name) ? "ts" : "js" }));
      b.module("ferry:script", () => ({ contents: `${imports}export default async () => {${body}\n}`, loader: "ts" }));
    },
  });
  // As in hello_api, a script that names `pm` gets its expect, else the other.
  const { expect } = modules[/\bpm\./.test(code) ? "sandbox:pm" : "sandbox:test"];
  Object.assign(globalThis, { pm, res, req, bru, test, expect, results, wrapResponse, fetch: fetched, client, request: jbRequest });
  if (!before) globalThis.response = jbResponse(given.response);
  Object.assign(globalThis.crypto, hashes);
  globalThis._request = copy(request);
  globalThis._response = copy(given.response);
  globalThis.sandbox = {
    readInput: (k) => copy({ _request: request, _response: given.response, _env: variables.toObject() }[k]),
    tags: () => ({ _test: given.name }),
  };
  const thrown = new Promise((_, no) => {
    process.on("uncaughtException", no);
    process.on("unhandledRejection", no);
  });
  const left = (e) => {
    if (e !== EXIT) throw e;
  };
  const script = async () => (await import("ferry:script")).default();
  const got = await Promise.race([thrown, script()]).catch(left);
  for (const check of later) {
    try {
      check();
    } catch (e) {
      left(e);
    }
  }
  // What's waited for may add to it.
  for (let i = 0; i < waiting.length; i++) await Promise.race([thrown, waiting[i]]).catch(left);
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
  // Where it's written, the nearest first: an imported file or the script.
  const where = e?.position ? [, e.position.file, e.position.line] : /(ferry:(?:script|file\/[^\n]*?)):(\d+)/.exec(e?.stack ?? "");
  const file = /ferry:file\/(.*)/.exec(where?.[1] ?? "")?.[1] ?? null;
  done.error = { message: String(e?.message ?? inspect(e)), line: where ? Number(where[2]) : null, file };
}
done.set = [...set].map(([k, v]) => [k, words(v)]);
done.unset = [...unset];
const text = ({ all }) => Object.fromEntries([...all].map(([k, v]) => [k, words(v)]));
done.local = text(local);
done.vars = {
  globals: text(globals), file: text(collection), client: text(clientGlobals), environment: text(environment), runtime: text(runtime),
  kv: Object.fromEntries(kept), headers: headersKept, env_name: given.vars.env_name,
};
tell({ done });
process.exit(0);
