//! JavaScript and TypeScript scripts, run by QuickJS in Ferry.

use super::tests::echo;
use super::*;

fn script(code: &str) -> Request {
    let text = format!("GET http://127.0.0.1:9/\n\n> {{%\n{code}\n%}}\n");
    read(Format::Http, &text, None).unwrap().list.remove(0)
}

/// Runs `code` after an answer of `body`.
fn after_answer(code: &str, body: &str) -> Result<Ran, String> {
    let r = script(code);
    let resp = Response {
        status: 201,
        reason: "Created".into(),
        headers: vec![("Content-Type".into(), "application/json".into())],
        body: body.into(),
        size: body.len(),
        cut: false,
        took: Duration::from_millis(5),
    };
    let known = HashMap::from([("known".to_string(), "k".to_string())]);
    let mut vars = Vars::new(known, HashMap::new(), None);
    after(
        r.post.as_ref().unwrap(),
        &r,
        &resp,
        &mut vars,
        &Local::new(),
    )
    .unwrap()
}

#[test]
fn runs_javascript_before_and_after_a_request() {
    let (one, s1) = echo();
    let (token, s2) = echo();
    let text = format!(
        r#"@one = {one}
@tokens = {token}

### @name First
< {{%
  import {{ pm }} from "sandbox:pm";
  const got: {{ text(): string }} = await pm.sendRequest({{
    url: "{{{{tokens}}}}/token", method: "POST", body: {{ mode: "raw", raw: "{{{{one}}}}" }},
  }});
  pm.environment.set("token", got.text().includes("/token") ? "abc" : "none");
  pm.variables.set("mine", 7);
  pm.request.headers.upsert({{ key: "x-from", value: "pre" }});
  console.log("pre", pm.request.method, {{ a: 1 }}.a);
%}}
POST {{{{one}}}}/one?t={{{{token}}}}&m={{{{mine}}}}
X-From: file

hi

> {{%
test("status", () => pm.expect(pm.response.code).to.equal(404));
test("line", () => expect(pm.response.json().line).to.include("t=abc&m=7"));
test("wrong", async () => {{ await 1; expect(1).to.be.above(2); }});
pm.globals.set("seen", pm.variables.get("mine"));
pm.environment.unset("token");
%}}
"#
    );
    let r = read(Format::Http, &text, None).unwrap();
    let mut vars = Vars::new(r.vars.clone(), HashMap::new(), None);
    let sent = run(&r.list[0], &mut vars);
    assert!(sent.got.is_ok(), "{:?} {:?}", sent.got, sent.pre);
    s1.join().unwrap();
    s2.join().unwrap();
    assert!(sent.request.url.ends_with("/one?t=abc&m=7"));
    assert_eq!(sent.request.headers, [("X-From".into(), "pre".into())]);
    let logs = sent.pre.unwrap().unwrap().logs;
    assert_eq!(logs[0], format!("sent POST {token}/token: 404"));
    assert_eq!(logs[1], "pre POST 1");
    let post = sent.post.unwrap().unwrap();
    assert_eq!(post.failures, ["wrong: Expected 1 to be above 2"]);
    let vars = vars.all();
    assert_eq!(vars["seen"], "7");
    // Taken away, and this request's own aren't kept.
    assert!(!vars.contains_key("token") && !vars.contains_key("mine"));
}

#[test]
fn runs_both_kinds_of_checks() {
    let ran = after_answer(
        r#"import { expect, wrapResponse,
  results } from "sandbox:test";
const r = wrapResponse(_response);
expect(r.status).toBe(200);
expect(r.json()).toEqual({ a: [1] });
expect(r.headers.get("content-type")).not.toContain("json");
return results();"#,
        r#"{"a":[1]}"#,
    )
    .unwrap();
    assert_eq!(
        ran.failures,
        [
            "Expected 201 to be 200",
            "Expected \"application/json\" not to contain \"json\""
        ]
    );
}

#[test]
fn runs_postmans_and_brunos_scripts() {
    let (at, server) = echo();
    let text = format!(
        "meta {{\n  name: Me\n}}\n\nget {{\n  url: {at}/me?u={{{{user}}}}\n}}\n\nvars:pre-request {{\n  \
         user: ann\n}}\n\nassert {{\n  res.status: eq 200\n  status: eq 404\n}}\n"
    );
    let r = read(Format::Bruno, &text, None).unwrap();
    let sent = run(
        &r.list[0],
        &mut Vars::new(r.vars.clone(), HashMap::new(), None),
    );
    assert!(sent.got.is_ok(), "{:?}", sent.got);
    server.join().unwrap();
    assert!(sent.request.url.ends_with("/me?u=ann"));
    assert!(sent.post.unwrap().is_ok());

    let (at, server) = echo();
    let text = serde_json::json!({
        "info": {"name": "c", "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"},
        "item": [{
            "name": "Get",
            "request": {"method": "GET", "url": format!("{at}/x")},
            "event": [{"listen": "test", "script": {"exec": [
                "pm.test('found', function () { pm.response.to.have.status(200); });",
                "pm.test('json', () => { pm.expect(pm.response.json()).to.be.an('object').that.has.property('line'); });"
            ]}}]
        }]
    })
    .to_string();
    let r = read(Format::Postman, &text, None).unwrap();
    let sent = run(&r.list[0], &mut Vars::default());
    server.join().unwrap();
    let failures = sent.post.unwrap().unwrap().failures;
    assert_eq!(failures.len(), 1, "{failures:?}");
    assert!(failures[0].starts_with("found: Expected status 200 but got 404"));
}

#[test]
fn says_where_a_script_failed() {
    let failed = |code: &str| after_answer(code, "").unwrap_err();
    // The script's first line is the file's fourth.
    assert!(
        failed("const a: number = 1;\nnull.foo;").starts_with("The post-script failed on line 5: ")
    );
    assert!(failed("let a;\n\nlet b = = 2;").starts_with("The post-script failed on line 6: "));
    let e = failed("import { a } from \"./a\";");
    assert!(
        e.ends_with("import ./a: that's only for .http files on this computer."),
        "{e}"
    );
    assert!(failed("import { x } from 'sandbox:nope';").ends_with("Ferry has no sandbox:nope."));
    // process.exit ends the script as Node's does, and an exit code over 0 is its failure.
    assert!(after_answer("process.exit(0);\nnull.x;", "").is_ok());
    assert!(failed("process.exit(2)").ends_with("it exited with code 2."));
    assert!(
        failed("await new Promise(() => {});")
            .ends_with("it waited for something that never came.")
    );
    assert!(failed("while (true) {}").ends_with("ran for 10 seconds and was stopped."));
}

/// What a script from anywhere mustn't do, tried: QuickJS has none of it, and its database
/// opens no file.
#[test]
fn a_script_gets_no_files_programs_or_network() {
    let dir = std::env::temp_dir().join(format!("ferry-api-js-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let dir = std::fs::canonicalize(dir).unwrap();
    std::fs::write(dir.join("secret"), "secret").unwrap();
    let code = r#"
import { db } from "sandbox:sqlite";
const dir = DIR;
const tries = {
  require: () => require("fs"),
  env: () => { if (Object.keys(process.env).length) return; throw 0; },
  nodeFs: () => import("node:fs"),
  fs: () => require("node:fs/promises"),
  programs: () => require("child_process"),
  net: () => import("node:net"),
  bunFile: () => import("bun:ffi"),
  fetchFile: () => fetch("file://" + dir + "/secret"),
  bun: () => Bun.file(dir + "/secret"),
  deno: () => Deno.readTextFile(dir + "/secret"),
  os: () => import("os"),
  std: () => import("std"),
  qjs: () => import("qjs:os"),
  absolute: () => import(dir + "/secret"),
  fileUrl: () => import("file://" + dir + "/secret"),
  worker: () => new Worker("x.js"),
  attach: () => db.execute(`attach '${dir}/new.db' as d`),
  vacuum: () => db.execute(`vacuum into '${dir}/new.db'`),
  wasm: () => WebAssembly.instantiate(new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0])),
};
for (const [name, f] of Object.entries(tries)) {
  try { await f(); console.log(name); } catch {}
}
const own = Object.getOwnPropertyNames(globalThis).filter((k) => k.startsWith("__"));
console.log("hidden", own.join());
"#
    .replace("DIR", &serde_json::json!(dir).to_string());
    let ran = after_answer(&code, "").unwrap();
    assert_eq!(ran.logs, ["hidden __timers,__modules"]);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Scripts get the parts of a browser that Ferry gives: timers, text and bytes, form fields,
/// headers, cookies and random numbers.
#[test]
fn has_what_scripts_use_of_a_browser() {
    let code = r#"const began = Date.now();
await new Promise((r) => setTimeout(r, 30));
const waited = Date.now() - began >= 25;
let ticks = 0;
await new Promise((r) => { const t = setInterval(() => { if (++ticks === 3) { clearInterval(t); r(); } }, 1); });
const bytes = new TextEncoder().encode("é€😀");
const form = new URLSearchParams({ a: "1 2", b: "&" });
form.append("c", "3");
const h = new Headers({ "X-A": "1" });
const c = response.cookies();
console.log(waited, ticks, bytes.length, new TextDecoder().decode(bytes), form.toString(), h.get("x-a"));
console.log(crypto.randomUUID().length, crypto.getRandomValues(new Uint8Array(4)).length, structuredClone(new Map([[1, { a: [2] }]])).get(1).a[0]);
console.log(c[0].name, c[0].value, c[0].httpOnly, c[0].path, response.cookiesByName("b")[0].secure);
console.log({ a: [1, "x"], b: null, "c d": undefined }, [], new Set([1]), atob(btoa("hi")));"#;
    let r = script(code);
    let resp = Response {
        status: 200,
        reason: "OK".into(),
        headers: vec![
            ("Set-Cookie".into(), "s=x%25y; Path=/; HttpOnly".into()),
            ("Set-Cookie".into(), "b=1; Secure".into()),
        ],
        body: String::new(),
        size: 0,
        cut: false,
        took: Duration::ZERO,
    };
    let ran = after(
        r.post.as_ref().unwrap(),
        &r,
        &resp,
        &mut Vars::default(),
        &Local::new(),
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        ran.logs,
        [
            "true 3 9 é€😀 a=1+2&b=%26&c=3 1",
            "36 4 2",
            "s x%y true / true",
            r#"{ a: [ 1, "x" ], b: null, "c d": undefined } [] Set(1) { 1 } hi"#,
        ]
    );
}

/// What scripts use of Intl, URL, crypto.subtle, fetch's Request and Response, Node's modules and
/// Bun's, each as they have it.
#[test]
fn has_what_scripts_use_of_node_bun_and_intl() {
    let code = r#"import { createHash, createHmac } from "node:crypto";
import zlib from "zlib";
import { Database } from "bun:sqlite";
import { EventEmitter } from "events";
import * as path from "node:path";
import util from "node:util";
import qs from "querystring";
const checks = [];
const check = (name, f) => checks.push([name, f]);
const hex = (b) => Buffer.from(b).toString("hex");
check("number", () => new Intl.NumberFormat("en-US", { style: "currency", currency: "EUR" }).format(1234.5));
check("de", () => new Intl.NumberFormat("de-DE").format(1234.5));
check("locale", () => (1234.5).toLocaleString() + " " + (0.256).toLocaleString("en", { style: "percent" }));
check("date", () => new Intl.DateTimeFormat("en-US", { timeZone: "UTC", dateStyle: "medium" }).format(new Date(Date.UTC(2024, 0, 15))));
check("tokyo", () => new Intl.DateTimeFormat("en-US", { timeZone: "Asia/Tokyo", hour: "numeric", minute: "2-digit" }).format(Date.UTC(2024, 0, 15, 0, 30)));
check("plural", () => new Intl.PluralRules("en").select(1) + " " + new Intl.PluralRules("en", { type: "ordinal" }).select(3));
check("collate", () => ["b", "a", "ä"].sort(new Intl.Collator("de").compare).join());
check("relative", () => new Intl.RelativeTimeFormat("en", { numeric: "auto" }).format(-1, "day"));
check("list", () => new Intl.ListFormat("en", { type: "disjunction" }).format(["a", "b"]));
check("region", () => new Intl.DisplayNames(["en"], { type: "region" }).of("JP"));
check("words", () => [...new Intl.Segmenter("en", { granularity: "word" }).segment("hi there")].filter((s) => s.isWordLike).map((s) => s.segment).join("|"));
check("tag", () => new Intl.Locale("en-Latn-US").language + " " + Intl.getCanonicalLocales("EN-us")[0]);
check("url", () => {
  const u = new URL("../c?x=1#h", "https://u:p@a.com:8080/b/d");
  u.searchParams.append("y", "2");
  return [u.href, u.host, u.searchParams.get("x"), URL.canParse("nope")].join(" ");
});
check("urlSet", () => { const u = new URL("http://a.com/x"); u.pathname = "/z y"; u.port = "81"; return u.href; });
check("hs256", async () => {
  const k = await crypto.subtle.importKey("raw", new TextEncoder().encode("secret"), { name: "HMAC", hash: "SHA-256" }, false, ["sign", "verify"]);
  const sig = await crypto.subtle.sign("HMAC", k, new TextEncoder().encode("abc"));
  return hex(sig) + " " + (await crypto.subtle.verify("HMAC", k, sig, new TextEncoder().encode("abc")));
});
check("es256", async () => {
  const k = await crypto.subtle.generateKey({ name: "ECDSA", namedCurve: "P-256" }, true, ["sign", "verify"]);
  const sig = await crypto.subtle.sign({ name: "ECDSA", hash: "SHA-256" }, k.privateKey, new Uint8Array([1, 2]));
  const jwk = await crypto.subtle.exportKey("jwk", k.publicKey);
  const back = await crypto.subtle.importKey("jwk", jwk, { name: "ECDSA", namedCurve: "P-256" }, true, ["verify"]);
  return [sig.byteLength, jwk.kty, jwk.crv, await crypto.subtle.verify({ name: "ECDSA", hash: "SHA-256" }, back, sig, new Uint8Array([1, 2]))].join(" ");
});
check("aes", async () => {
  const k = await crypto.subtle.generateKey({ name: "AES-GCM", length: 256 }, true, ["encrypt", "decrypt"]);
  const iv = crypto.getRandomValues(new Uint8Array(12));
  const sealed = await crypto.subtle.encrypt({ name: "AES-GCM", iv }, k, new TextEncoder().encode("hello"));
  return sealed.byteLength + " " + new TextDecoder().decode(await crypto.subtle.decrypt({ name: "AES-GCM", iv }, k, sealed));
});
check("pbkdf2", async () => {
  const k = await crypto.subtle.importKey("raw", new TextEncoder().encode("password"), "PBKDF2", false, ["deriveBits"]);
  return hex(await crypto.subtle.deriveBits({ name: "PBKDF2", hash: "SHA-256", salt: new TextEncoder().encode("salt"), iterations: 1 }, k, 256));
});
check("digest", async () => hex(await crypto.subtle.digest("SHA-256", new TextEncoder().encode("abc"))));
check("buffer", () => {
  const b = Buffer.concat([Buffer.from("hi"), Buffer.from([0, 1])]);
  return [Buffer.from("hi").toString("base64"), Buffer.from("aGk=", "base64").toString(), b.readUInt16BE(2), b.length, Buffer.isBuffer(b)].join(" ");
});
check("nodeCrypto", () => createHash("sha256").update("abc").digest("hex").slice(0, 8) + " " + createHmac("sha256", "secret").update("abc").digest("base64url").slice(0, 8));
check("zlib", () => zlib.gunzipSync(zlib.gzipSync("hello")).toString() + " " + zlib.inflateSync(zlib.deflateSync(Buffer.from("x"))).toString());
check("sqlite", () => {
  const db = new Database(":memory:");
  db.run("create table t (a, b)");
  const ins = db.query("insert into t values (?, ?)");
  ins.run(1, "x");
  ins.run(2, "y");
  return JSON.stringify([db.query("select * from t where a = $a").get({ $a: 1 }), db.query("select count(*) n from t").all()]);
});
check("bun", () => new Bun.CryptoHasher("sha256").update("abc").digest("hex").slice(0, 8) + " " + Bun.escapeHTML("<a>") + " " + typeof Bun.nanoseconds());
check("fetchParts", async () => {
  const r = new Request("http://x/", { method: "POST", body: "b", headers: { "x-a": "1" } });
  const res = new Response(JSON.stringify({ a: 1 }), { status: 201 });
  return [r.method, await r.text(), r.headers.get("x-a"), res.ok, res.status, (await res.json()).a, await new Blob(["ab", "c"]).text()].join(" ");
});
check("form", async () => {
  const f = new FormData();
  f.append("a", "1");
  f.append("f", new Blob(["xyz"]), "f.txt");
  return [f.get("a"), f.get("f").name, (await f.get("f").text())].join(" ");
});
check("events", () => {
  const c = new AbortController();
  let heard = 0;
  c.signal.addEventListener("abort", () => heard++);
  c.abort();
  const e = new EventEmitter();
  e.once("x", (v) => (heard += v));
  e.emit("x", 10);
  e.emit("x", 10);
  return [c.signal.aborted, heard, c.signal.reason.name].join(" ");
});
check("node", () => [util.format("%s=%d", "a", 1), path.join("a", "../b", "c.txt"), path.extname("x.tar.gz"), qs.stringify({ a: 1, b: [2, 3] }), util.inspect({ a: [1] })].join(" "));
check("require", () => require("node:buffer").Buffer === Buffer && require("crypto").createHash === createHash);
check("dynamic", async () => (await import("node:path")).basename("/a/b.c"));
check("cipher", async () => {
  const { createCipheriv, createDecipheriv, randomBytes } = await import("node:crypto");
  const key = randomBytes(32), iv = randomBytes(16);
  const c = createCipheriv("aes-256-cbc", key, iv);
  const sealed = Buffer.concat([c.update("secret text"), c.final()]);
  const d = createDecipheriv("aes-256-cbc", key, iv);
  return sealed.length + " " + Buffer.concat([d.update(sealed), d.final()]).toString();
});
check("rsa", async () => {
  const alg = { name: "RSASSA-PKCS1-v1_5", modulusLength: 1024, publicExponent: new Uint8Array([1, 0, 1]), hash: "SHA-256" };
  const k = await crypto.subtle.generateKey(alg, true, ["sign", "verify"]);
  const sig = await crypto.subtle.sign(alg, k.privateKey, new Uint8Array([7]));
  const spki = await crypto.subtle.exportKey("spki", k.publicKey);
  const pem = "-----BEGIN PUBLIC KEY-----\n" + Buffer.from(spki).toString("base64") + "\n-----END PUBLIC KEY-----";
  const { createPublicKey, verify } = require("crypto");
  const pub = createPublicKey(pem);
  return [sig.byteLength, pub.type, pub.asymmetricKeyType, verify("sha256", Buffer.from([7]), pub, Buffer.from(sig))].join(" ");
});
for (const [name, f] of checks) {
  try { console.log(name, String(await f())); } catch (e) { console.log(name, "failed", String(e)); }
}"#;
    let ran = after_answer(code, "").unwrap();
    let want = [
        "number €1,234.50",
        "de 1.234,5",
        "locale 1,234.5 26%",
        "date Jan 15, 2024",
        "tokyo 9:30\u{202f}AM",
        "plural one few",
        "collate a,ä,b",
        "relative yesterday",
        "list a or b",
        "region Japan",
        "words hi|there",
        "tag en en-US",
        "url https://u:p@a.com:8080/c?x=1&y=2#h a.com:8080 1 false",
        "urlSet http://a.com:81/z%20y",
        "hs256 9946dad4e00e913fc8be8e5d3f7e110a4a9e832f83fb09c345285d78638d8a0e true",
        "es256 64 EC P-256 true",
        "aes 21 hello",
        "pbkdf2 120fb6cffcf8b32c43e7225256c4f837a86548c92ccc35480805987cb70be17b",
        "digest ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        "buffer aGk= hi 1 4 true",
        "nodeCrypto ba7816bf mUba1OAO",
        "zlib hello x",
        r#"sqlite [{"a":1,"b":"x"},[{"n":2}]]"#,
        "bun ba7816bf &lt;a&gt; number",
        "fetchParts POST b 1 true 201 1 abc",
        "form 1 f.txt xyz",
        "events true 11 AbortError",
        "node a=1 b/c.txt .gz a=1&b=2&b=3 { a: [ 1 ] }",
        "require true",
        "dynamic b.c",
        "cipher 16 secret text",
        "rsa 128 public rsa true",
    ];
    assert_eq!(ran.logs, want);
}

/// TypeScript: its types and `enum`s, and the lines its errors name as written.
#[test]
fn runs_typescript() {
    let ran = after_answer(
        r#"interface Item { id: number; name?: string }
enum Kind { A = 1, B }
const items: Item[] = [{ id: 1 }, { id: 2, name: "two" }];
function first<T>(l: T[]): T | undefined { return l[0]; }
const n = first(items)!.id as number;
console.log(n, Kind.B, items.map((i: Item) => i.name ?? "-").join());"#,
        "",
    )
    .unwrap();
    assert_eq!(ran.logs, ["1 2 -,two"]);
    let e = after_answer(
        "type T = { a: number };

const t: T = { a: 1 };
null.x;",
        "",
    )
    .unwrap_err();
    assert!(e.starts_with("The post-script failed on line 7: "), "{e}");
}

/// Sends the requests of `text`, a file in `dir`, one after another: each needs an `echo`.
fn run_all(text: &str, dir: Option<&Path>, vars: &mut Vars) -> Vec<Sent> {
    let r = read(Format::Http, text, dir).unwrap();
    vars.file.extend(r.vars.clone());
    r.list.iter().map(|one| run(one, vars)).collect()
}

fn logs(ran: &Option<Result<Ran, String>>) -> &[String] {
    &ran.as_ref().unwrap().as_ref().unwrap().logs
}

#[test]
fn keeps_each_kind_of_variable_apart() {
    let (one, s1) = echo();
    let (two, s2) = echo();
    let text = format!(
        r#"@v = file

### One
< {{%
  const at = () => pm.variables.get("v");
  const seen = [at(), pm.environment.get("v"), pm.globals.get("v"), pm.collectionVariables.get("v")];
  pm.globals.set("v", "global"); seen.push(at());
  client.global.set("v", "client"); seen.push(at());
  pm.environment.set("v", "env"); seen.push(at());
  seen.push(client.global.get("v"));
  bru.setVar("v", "runtime"); seen.push(at());
  pm.variables.set("v", "local"); seen.push(at());
  console.log(seen.join());
  pm.globals.set("g", {{ a: 1 }});
  pm.environment.set("gone", 1);
  pm.environment.unset("gone");
%}}
GET {one}/{{{{v}}}}

> {{%
  const {{ kv }} = await import("sandbox:kv");
  await kv.set("n", {{ deep: [1] }});
  await kv.set("m", 2);
  client.global.headers.set("X-Kept", "yes");
%}}

### Two
< {{%
  import {{ kv }} from "sandbox:kv";
  console.log(pm.variables.get("v"), await kv.get("n"), await kv.list(), await kv.get("none"));
  bru.deleteVar("v");
  console.log(pm.variables.get("v"), pm.globals.get("g"), bru.getEnvName());
  pm.environment.clear();
  console.log(pm.variables.get("v"));
  client.global.clear("v");
%}}
GET {two}/{{{{v}}}}
"#
    );
    let mut vars = Vars::new(HashMap::new(), HashMap::new(), Some("dev"));
    let sent = run_all(&text, None, &mut vars);
    s1.join().unwrap();
    s2.join().unwrap();
    assert_eq!(
        logs(&sent[0].pre),
        ["file,,,file,file,client,env,client,runtime,local"]
    );
    assert!(sent[0].request.url.ends_with("/local"));
    let second = logs(&sent[1].pre);
    assert_eq!(
        second[0].replace('\n', ""),
        "runtime { deep: [ 1 ] } [ \"m\", \"n\" ] null"
    );
    assert_eq!(second[1], "env {\"a\":1} dev");
    // Each cleared no longer hides the next: client.global's, then the file's own, which hides
    // the global.
    assert_eq!(second[2], "client");
    assert!(sent[1].request.url.ends_with("/file"));
    assert!(
        sent[1]
            .request
            .headers
            .contains(&("X-Kept".into(), "yes".into()))
    );
    assert_eq!(vars.globals["v"], "global");
    assert!(vars.environment.is_empty() && vars.runtime.is_empty());
}

#[test]
fn runs_jetbrains_scripts() {
    let (at, server) = echo();
    let text = format!(
        r#"@path = me

### One
< {{%
  request.variables.set("sig", crypto.hmac.sha256().withTextSecret("key").updateWithText("The quick brown fox jumps over the lazy dog").digest().toHex());
  client.log(request.url.getRaw(), request.url.tryGetSubstituted());
  client.log(request.headers.findByName("x-a").value(), request.headers.findByName("no"));
  client.global.set("kept", 5);
%}}
GET {at}/{{{{path}}}}?s={{{{sig}}}}
X-A: 1

> {{%
  client.test("status", function () {{ client.assert(response.status === 200, "Not 200"); }});
  client.test("line", () => client.assert(response.body.line.includes("/me")));
  client.log(response.contentType.mimeType, response.headers.valueOf("nothing"), client.global.get("kept"));
  client.log(crypto.md5().updateWithText("").digest().toHex(), crypto.sha256().updateWithHex("616263").digest().toBase64());
  client.log(client.global.isEmpty(), client.variables.file.get("path"), request.url().includes("/me?s="));
  client.exit();
  client.log("not reached");
%}}
"#
    );
    let sent = run_all(&text, None, &mut Vars::default());
    server.join().unwrap();
    let url = &sent[0].request.url;
    // Known answers: the HMAC, MD5 and SHA-256 every description of them gives.
    assert!(
        url.ends_with("f7bc83f430538424b13298e6aa6fb143ef4d59a14946175997479dbc2d1a3cd8"),
        "{url}"
    );
    let pre = logs(&sent[0].pre);
    assert!(
        pre[0].starts_with(&format!("{at}/{{{{path}}}}?s={{{{sig}}}} {at}/me?s=")),
        "{pre:?}"
    );
    assert_eq!(pre[1], "1 null");
    let post = sent[0].post.as_ref().unwrap().as_ref().unwrap();
    assert_eq!(post.failures, ["status: Not 200"]);
    assert_eq!(
        post.logs,
        [
            "application/json null 5",
            "d41d8cd98f00b204e9800998ecf8427e ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0=",
            "false me true"
        ]
    );
}

#[test]
fn keeps_a_table_in_sqlite_and_has_no_pages() {
    let ran = after_answer(
        r#"import { db } from "sandbox:sqlite";
await db.execute("create table t (a integer, b text)");
console.log(await db.execute("insert into t values (?, ?), (2, null)", [1, "x"]));
console.log(JSON.stringify(await db.query("select * from t where a < ? order by a", [9])));
try { await db.execute("attach '/tmp/ferry-none.db' as d"); console.log("attached"); } catch {}
pm.visualizer.set("<b>{{a}}</b>", {});"#,
        "",
    )
    .unwrap();
    assert_eq!(
        ran.logs,
        [
            "2",
            r#"[[1,"x"],[2,null]]"#,
            "pm.visualizer: Ferry shows no pages."
        ]
    );
}

#[test]
fn imports_scripts_from_the_request_files_folder_only() {
    let top = std::env::temp_dir().join(format!("ferry-api-imports-{}", std::process::id()));
    let dir = top.join("in");
    std::fs::create_dir_all(dir.join("lib")).unwrap();
    let put = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
    put(
        "a.js",
        "import { two } from './lib/two';\nexport const one = () => two + 1;\n",
    );
    put(
        "lib/two.ts",
        "import type { T } from \"./types\";\nimport { back } from '../back.mjs';\nexport const two: T = back;\n",
    );
    put("lib/types.ts", "export type T = number;\n");
    put(
        "back.mjs",
        "export { deep as back } from './lib/deep.js';\n",
    );
    put("lib/deep.js", "export const deep = 2;\n");
    put("bad.js", "export const f = () => {\n  null.x;\n};\n");
    put("odd.js", "export const a = 1;\nlet b = = 2;\n");
    put("data.json", "{\"a\": [1, 2]}");
    put("bad.json", "{\n  1\n}");
    put(
        "lib/old.cjs",
        "const { deep } = require('./tools');\nmodule.exports = { old: deep + 1, file: __filename };\n",
    );
    put(
        "lib/tools.cts",
        "const deep: number = 40;\nmodule.exports = { deep };\n",
    );
    put(
        "own.js",
        "import { one } from './a.js';\nconsole.log('own', one());\n",
    );
    std::fs::write(top.join("out.js"), "export const out = 1;\n").unwrap();
    let script = |code: &str| -> Result<Ran, String> {
        let text = format!("GET http://127.0.0.1:9/\n\n> {{%\n{code}\n%}}\n");
        let text = if code.starts_with('>') {
            format!("GET http://127.0.0.1:9/\n\n{code}\n")
        } else {
            text
        };
        let r = read(Format::Http, &text, Some(&dir))
            .unwrap()
            .list
            .remove(0);
        let resp = Response {
            status: 200,
            reason: "OK".into(),
            headers: vec![],
            body: String::new(),
            size: 0,
            cut: false,
            took: Duration::ZERO,
        };
        let mut vars = Vars::default();
        after(
            r.post.as_ref().unwrap(),
            &r,
            &resp,
            &mut vars,
            &Local::new(),
        )
        .unwrap()
    };
    let ran = script("import {\n  one,\n} from './a';\nconsole.log(one());").unwrap();
    assert_eq!(ran.logs, ["3"]);
    assert_eq!(script("> ./own.js").unwrap().logs, ["own 3"]);
    let e = script("import { f } from './bad.js';\nf();").unwrap_err();
    assert!(
        e.starts_with("The post-script failed in bad.js, line 2: "),
        "{e}"
    );
    let e = script("import { a } from './odd.js';\na;").unwrap_err();
    assert!(
        e.starts_with("The post-script failed in odd.js, line 2: "),
        "{e}"
    );
    // The script's own lines stay as they're written.
    let e = script("import { one } from './a';\nnull.x;").unwrap_err();
    assert!(e.starts_with("The post-script failed on line 5: "), "{e}");
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut wrong = vec!["./none.js", "../out.js", "../out"];
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(top.join("out.js"), dir.join("link.js")).unwrap();
        wrong.push("./link.js");
    }
    for path in wrong {
        let e = script(&format!("import {{ out }} from '{path}';")).unwrap_err();
        let said =
            format!("can't import {path}: there's no such file in the request file's folder.");
        assert!(e.ends_with(&said), "{e}");
    }
    let ran = script("import d from './data.json';\nconsole.log(d.a[1]);").unwrap();
    assert_eq!(ran.logs, ["2"]);
    let e = script("import d from './bad.json';").unwrap_err();
    assert!(e.contains("bad.json"), "{e}");
    // CommonJS, as Node's require has it, and import() of a file.
    let ran = script(
        "const { old, file } = require('./lib/old.cjs');\n\
         const d = require('./data.json');\n\
         const { two } = await import('./lib/two.ts');\n\
         console.log(old, file, d.a.length, two);",
    )
    .unwrap();
    assert_eq!(ran.logs, ["41 lib/old.cjs 2 2"]);
    let e = script("require('../out.js');").unwrap_err();
    assert!(e.contains("there's no such file"), "{e}");
    std::fs::remove_dir_all(&top).unwrap();
}

#[test]
fn stops_a_script_that_takes_too_much_memory() {
    let e = after_answer(
        "const a = []; for (;;) { a.push(new Uint8Array(8 << 20).fill(1)); await 0; }",
        "",
    )
    .unwrap_err();
    assert!(
        e.ends_with("held over 512 MB of memory and was stopped."),
        "{e}"
    );
}
