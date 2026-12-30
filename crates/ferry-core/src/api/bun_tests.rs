//! JavaScript scripts run by the Bun installed here. Without Bun, or where it can't be confined,
//! they pass without checking anything, and say so; with FERRY_TEST_BUN set (CI) they fail.

use super::tests::echo;
use super::*;

fn can() -> bool {
    match js_refusal() {
        None => true,
        Some(why) => {
            assert!(
                std::env::var("FERRY_TEST_BUN")
                    .unwrap_or_default()
                    .is_empty(),
                "{why}"
            );
            eprintln!("not checked: {why}");
            false
        }
    }
}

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
    if !can() {
        return;
    }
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
    if !can() {
        return;
    }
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
    if !can() {
        return;
    }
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
    if !can() {
        return;
    }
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
    assert!(failed("process.exit(0)").contains("ended early"));
    assert!(failed("while (true) {}").ends_with("ran for 10 seconds and was stopped."));
}

/// What a script from anywhere mustn't do, tried.
#[test]
fn a_script_gets_no_files_programs_or_network() {
    if !can() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("ferry-api-bun-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let dir = std::fs::canonicalize(dir).unwrap();
    std::fs::write(dir.join("secret"), "secret").unwrap();
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port();
    let code = r#"
const fs = require("fs"), dir = DIR;
const tries = {
  read: () => fs.readFileSync(dir + "/secret"),
  bun: () => Bun.file(dir + "/secret").text(),
  list: () => fs.readdirSync(dir),
  see: () => fs.statSync(dir + "/secret"),
  write: () => fs.writeFileSync(dir + "/new", "x"),
  remove: () => fs.unlinkSync(dir + "/secret"),
  home: () => fs.readdirSync(HOME),
  users: () => fs.readFileSync("/etc/passwd"),
  program: () => Bun.spawnSync(["/bin/echo"]),
  itself: () => Bun.spawnSync([process.execPath, "--version"]),
  shell: async () => { if ((await Bun.$`/bin/cat ${dir}/secret`.quiet().nothrow()).exitCode) throw 1; },
  connect: () => new Promise((yes, no) => {
    const s = require("net").connect(PORT, "127.0.0.1", yes);
    s.on("error", no);
  }),
  fetched: () => Bun.fetch("http://127.0.0.1:PORT/"),
  parent: () => process.kill(process.ppid, 0),
};
for (const [name, f] of Object.entries(tries)) {
  try { await f(); console.log(name); } catch {}
}
console.log("env", Object.keys(process.env).filter((k) => !["PWD", "SHLVL", "_"].includes(k)).length);
"#
    .replace("DIR", &serde_json::json!(dir).to_string())
    .replace(
        "HOME",
        &serde_json::json!(dirs::home_dir().unwrap()).to_string(),
    )
    .replace("PORT", &port.to_string());
    let ran = after_answer(&code, "").unwrap();
    // In bubblewrap the program is alone among the processes, so its parent is bubblewrap's own,
    // and it may start itself, as confined.
    let logs: Vec<_> = ran
        .logs
        .into_iter()
        .filter(|l| {
            !cfg!(target_os = "linux") || !["parent", "itself", "program"].contains(&l.as_str())
        })
        .collect();
    assert_eq!(logs, ["env 0"]);
    assert!(dir.join("secret").exists() && !dir.join("new").exists());
    std::fs::remove_dir_all(&dir).unwrap();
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
    if !can() {
        return;
    }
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
        "runtime {  deep: [ 1 ],} [ \"m\", \"n\" ] null"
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
    if !can() {
        return;
    }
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
    if !can() {
        return;
    }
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
    if !can() {
        return;
    }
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
    put("data.json", "{}");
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
    let e = script("import d from './data.json';").unwrap_err();
    assert!(e.ends_with("it isn't a .js or .ts file."), "{e}");
    std::fs::remove_dir_all(&top).unwrap();
}

#[test]
fn stops_a_script_that_takes_too_much_memory() {
    if !can() {
        return;
    }
    let e = after_answer(
        "const a = []; for (;;) { a.push(Buffer.alloc(8 << 20, 1)); await Bun.sleep(1); }",
        "",
    )
    .unwrap_err();
    assert!(
        e.ends_with("held over 512 MB of memory and was stopped."),
        "{e}"
    );
}
