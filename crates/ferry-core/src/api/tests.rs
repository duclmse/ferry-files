use super::*;
use std::io::{BufRead, BufReader, Read, Write};

const HTTP: &str = "@host = http://example.test
@user = 7

### @name one
GET {{host}}/users/{{user}}
Accept: application/json

### Make one
POST {{host}}/users

{\"name\": \"a\"}

###
GRAPHQL {{host}}/graphql

query Me { me { id } }
";

/// `.http` files: their `@name = value` lines, names, bodies' kinds, GraphQL as JSON, and
/// where each is written.
#[test]
fn reads_a_http_file() {
    let r = read(Format::Http, HTTP, None).unwrap();
    assert_eq!(r.vars["host"], "http://example.test");
    let names: Vec<_> = r.list.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["one", "Make one", "POST {{host}}/graphql"]);
    let one = filled(&r.list[0], &r.vars);
    assert_eq!(
        (one.method.as_str(), one.url.as_str()),
        ("GET", "http://example.test/users/7")
    );
    let post = &r.list[1];
    assert!(
        post.headers
            .contains(&("Content-Type".into(), "application/json".into()))
    );
    assert_eq!(
        post.body.as_deref().map(str::trim),
        Some("{\"name\": \"a\"}")
    );
    let gql = &r.list[2];
    assert_eq!(
        (gql.protocol, gql.method.as_str()),
        (Protocol::GraphQl, "POST")
    );
    let body: serde_json::Value = serde_json::from_str(gql.body.as_deref().unwrap()).unwrap();
    assert_eq!(body["query"], "query Me { me { id } }");

    // The `###` line belongs to the request under it; the cursor anywhere in one picks it.
    let at = |s: &str| HTTP.find(s).unwrap();
    assert_eq!(picked(&r.list, at("@name one")..at("@name one")), [0]);
    assert_eq!(picked(&r.list, at("Make one")..at("Make one")), [1]);
    assert_eq!(picked(&r.list, at("\"a\"")..at("\"a\"")), [1]);
    assert_eq!(picked(&r.list, HTTP.len()..HTTP.len()), [2]);
    // A selection over two picks both.
    assert_eq!(picked(&r.list, at("Accept")..at("{\"name\"")), [0, 1]);
}

#[test]
fn a_requests_place_is_its_own_lines() {
    let text = "@host = a.test\n\n# first\nGET http://{{host}}/1\n\n\n### two\nPOST http://a.test/2\n\n{\"é\": 1}\n\n";
    let r = read(Format::Http, text, None).unwrap();
    let got: Vec<_> = places(&r.list, text)
        .into_iter()
        .map(|p| &text[p])
        .collect();
    assert_eq!(
        got,
        [
            "# first\nGET http://{{host}}/1",
            "### two\nPOST http://a.test/2\n\n{\"é\": 1}"
        ]
    );
}

/// Each request's button is by its request line, and picks it alone; files beside it that are
/// missing don't take it away.
#[test]
fn a_request_starts_at_its_request_line() {
    let text = "# About this file\n@host = a.test\n\n### one\n# note\nGET http://{{host}}/1\nAccept: */*\n\n### two\nPOST http://a.test/2\n\n< ./missing.json\n";
    let got = starts("a.http", text).unwrap();
    let lines: Vec<_> = got
        .iter()
        .map(|(at, _)| text[*at..].lines().next().unwrap())
        .collect();
    assert_eq!(lines, ["GET http://{{host}}/1", "POST http://a.test/2"]);
    let whole = text.replace("< ./missing.json", "{}");
    let list = read(Format::Http, &whole, None).unwrap().list;
    for (n, (_, at)) in got.iter().enumerate() {
        assert_eq!(picked(&list, at.clone()), [n]);
    }
    let curl = "# x\ncurl http://a.test/1 \\\n  -H 'A: b'\ncurl http://a.test/2\n";
    let at: Vec<_> = starts("a.curl", curl)
        .unwrap()
        .into_iter()
        .map(|s| s.0)
        .collect();
    assert_eq!(at, [4, curl.rfind("curl").unwrap()]);
    // A JSON file that isn't a collection has none, nor has a file of another kind.
    assert_eq!(starts("a.json", "{\"a\": 1}"), Ok(vec![]));
    assert_eq!(starts("a.txt", text), Ok(vec![]));
    assert!(may_have_requests("a.JSON") && !may_have_requests("a.txt"));
}

/// A body line that looks like a variable stays the body's.
#[test]
fn a_body_keeps_its_at_lines() {
    let text = "POST http://x.test/a\nContent-Type: text/plain\n\n@not = a variable\n";
    let r = read(Format::Http, text, None).unwrap();
    assert!(r.vars.is_empty());
    assert!(
        r.list[0]
            .body
            .as_deref()
            .unwrap()
            .contains("@not = a variable")
    );
}

#[test]
fn fills_in_variables() {
    let vars = HashMap::from([
        ("a".to_string(), "{{b}}/x".to_string()),
        ("b".to_string(), "http://h".to_string()),
        ("me".to_string(), "{{me}}".to_string()),
    ]);
    assert_eq!(
        fill("{{a}}?q={{ missing }}", &vars),
        "http://h/x?q={{ missing }}"
    );
    assert_eq!(fill("{{me}}", &vars), "{{me}}");
    let id = fill("{{$guid}}", &vars);
    assert_eq!((id.len(), id.as_bytes()[14]), (36, b'4'));
    assert!(fill("{{$timestamp}}", &vars).parse::<u64>().is_ok());
}

/// A variable with no value stops the request, and says which.
#[test]
fn a_missing_variable_is_named() {
    let r = read(Format::Http, "GET {{nowhere}}/a\n", None).unwrap();
    let e = send(&filled(&r.list[0], &r.vars)).unwrap_err();
    assert!(e.contains("{{nowhere}}"), "{e}");
}

#[test]
fn reads_curl_commands() {
    let text = "# two of them\ncurl https://a.test/x\n\ncurl -X POST https://b.test/y \\\n  -H 'Content-Type: application/json' \\\n  -d '{\"k\":1}'\necho done\n";
    assert_eq!(format("calls.curl", text), Some(Format::Curl));
    let r = read(Format::Curl, text, None).unwrap();
    assert_eq!(r.list.len(), 2);
    assert_eq!(
        (r.list[1].method.as_str(), r.list[1].url.as_str()),
        ("POST", "https://b.test/y")
    );
    assert_eq!(r.list[1].body.as_deref(), Some("{\"k\":1}"));
    let at = text.find("-d").unwrap();
    assert_eq!(picked(&r.list, at..at), [1]);
    assert!(picked(&r.list, 0..0).is_empty());
    assert!(is_curl("  curl x") && !is_curl("curly"));
}

#[test]
fn reads_a_postman_collection() {
    let text = r#"{
  "info": {"_postman_id": "1", "name": "C", "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"},
  "variable": [{"key": "base", "value": "http://p.test"}],
  "item": [
    {"name": "Folder", "item": [
      {"name": "List", "request": {"method": "GET", "url": "{{base}}/list"}}
    ]},
    {"name": "Add", "request": {"method": "POST", "url": "{{base}}/add",
      "body": {"mode": "raw", "raw": "{}"}}}
  ]
}"#;
    assert_eq!(format("c.json", text), Some(Format::Postman));
    let r = read(Format::Postman, text, None).unwrap();
    assert_eq!(r.list.len(), 2);
    assert_eq!(filled(&r.list[0], &r.vars).url, "http://p.test/list");
    let at = text.find("{{base}}/add").unwrap();
    assert_eq!(picked(&r.list, at..at), [1]);
    let at = text.find("{{base}}/list").unwrap();
    assert_eq!(picked(&r.list, at..at), [0]);
}

#[test]
fn reads_a_har_capture_and_openapi() {
    let har = r#"{"log": {"version": "1.2", "creator": {"name": "x", "version": "1"}, "entries": [
  {"startedDateTime": "2026-01-01T00:00:00Z", "time": 1,
   "request": {"method": "GET", "url": "https://h.test/one", "httpVersion": "HTTP/1.1", "headers": [], "queryString": [], "cookies": [], "headersSize": -1, "bodySize": 0},
   "response": {"status": 200, "statusText": "OK", "httpVersion": "HTTP/1.1", "headers": [], "cookies": [], "content": {"size": 0, "mimeType": "text/plain"}, "redirectURL": "", "headersSize": -1, "bodySize": 0},
   "cache": {}, "timings": {"send": 0, "wait": 0, "receive": 0}}
]}}"#;
    assert_eq!(format("x.har", har), Some(Format::Har));
    let r = read(Format::Har, har, None).unwrap();
    assert_eq!(r.list[0].url, "https://h.test/one");
    assert!(!r.list[0].at.is_empty());

    let api = "openapi: 3.0.0\ninfo:\n  title: T\n  version: '1'\nservers:\n  - url: https://o.test\npaths:\n  /pets:\n    get:\n      operationId: listPets\n    post:\n      operationId: addPet\n";
    assert_eq!(format("api.yaml", api), Some(Format::OpenApi));
    let r = read(Format::OpenApi, api, None).unwrap();
    let names: Vec<_> = r.list.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["listPets", "addPet"]);
    let at = api.find("addPet").unwrap();
    assert_eq!(picked(&r.list, at..at), [1]);
    assert_eq!(format("other.json", "{\"a\": 1}"), None);
}

#[test]
fn reads_a_bruno_file() {
    let text = "meta {\n  name: Get one\n  type: http\n}\n\nget {\n  url: https://b.test/one\n}\n";
    let r = read(Format::Bruno, text, None).unwrap();
    assert_eq!(
        (r.list[0].method.as_str(), r.list[0].url.as_str()),
        ("GET", "https://b.test/one")
    );
    assert_eq!(picked(&r.list, 3..3), [0]);
}

/// A server on 127.0.0.1 that answers one request with what it got: its first line and body.
pub(super) fn echo() -> (String, std::thread::JoinHandle<()>) {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    let t = std::thread::spawn(move || {
        let (s, _) = l.accept().unwrap();
        let mut r = BufReader::new(s.try_clone().unwrap());
        let mut first = String::new();
        r.read_line(&mut first).unwrap();
        let mut len = 0;
        loop {
            let mut h = String::new();
            r.read_line(&mut h).unwrap();
            if h.trim().is_empty() {
                break;
            }
            if let Some(v) = h.to_ascii_lowercase().strip_prefix("content-length:") {
                len = v.trim().parse().unwrap();
            }
        }
        let mut body = vec![0; len];
        r.read_exact(&mut body).unwrap();
        let out =
            serde_json::json!({"line": first.trim(), "body": String::from_utf8(body).unwrap()})
                .to_string();
        let mut s = s;
        write!(
            s,
            "HTTP/1.1 404 Not Found\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}",
            out.len()
        )
        .unwrap();
    });
    (url, t)
}

/// A request is sent as written, its variables filled in, and an error status is an answer.
#[test]
fn sends_a_request() {
    let (url, server) = echo();
    let text = format!("@base = {url}\nPUT {{{{base}}}}/x?y=1\n\nhello {{{{$timestamp}}}}\n");
    let r = read(Format::Http, &text, None).unwrap();
    let got = send(&filled(&r.list[0], &r.vars)).unwrap();
    server.join().unwrap();
    assert_eq!((got.status, got.reason.as_str()), (404, "Not Found"));
    let v: serde_json::Value = serde_json::from_str(&got.body).unwrap();
    assert_eq!(v["line"], "PUT /x?y=1 HTTP/1.1");
    assert!(v["body"].as_str().unwrap().starts_with("hello 1"));
    assert!(got.shown_body().contains("\n  \"body\""));
}

#[test]
fn grpc_reads_its_params() {
    let dir = std::path::Path::new("/some/dir");
    let r = read(
        Format::Http,
        "### @grpc-proto-file p/a.proto\n### @grpc-service pkg.Other\n### @grpc-metadata-x-id 7\nGRPC grpc://h.test:1/pkg.Svc/Call\nauthorization: t\n\n{}\n",
        Some(dir),
    )
    .unwrap();
    let g = &r.list[0];
    assert_eq!(g.protocol, Protocol::Grpc);
    assert_eq!(g.url, "grpc://h.test:1/pkg.Other/Call");
    // Beside the file, as the system writes a path (a backslash before it on Windows).
    let beside = dir.join("p/a.proto").to_string_lossy().into_owned();
    assert_eq!(g.proto.as_deref(), Some(beside.as_str()));
    assert_eq!(
        g.headers,
        [
            ("x-id".to_string(), "7".to_string()),
            ("authorization".into(), "t".into())
        ]
    );
    // Without the feature it can't go; with it, a .proto that isn't there says so.
    assert!(send(g).unwrap_err().contains("a.proto") || cfg!(not(feature = "grpc")));
    #[cfg(not(feature = "grpc"))]
    assert!(send(g).unwrap_err().contains("without gRPC"));
}

#[test]
fn lists_request_files_and_makes_new_ones() {
    let dir = std::env::temp_dir().join(format!("ferry-api-files-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("users")).unwrap();
    std::fs::write(dir.join("users/get.bru"), "get {\n url: x\n}\n").unwrap();
    std::fs::write(dir.join("notes.txt"), "no").unwrap();
    std::fs::write(dir.join("data.json"), "{\"a\": 1}").unwrap();
    std::fs::write(
        dir.join("api.json"),
        "{\"info\": {\"_postman_id\": \"1\"}, \"item\": []}",
    )
    .unwrap();
    let first = new_file(&dir).unwrap();
    let second = new_file(&dir).unwrap();
    assert!(first.ends_with("/requests.http") && second.ends_with("/requests 2.http"));
    // A new file's requests read, and each is found by the cursor.
    let text = std::fs::read_to_string(crate::platform::native(&first)).unwrap();
    let got = read(Format::Http, &text, None).unwrap();
    let names: Vec<&str> = got.list.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["Get something", "Send JSON"]);
    assert_eq!(got.vars["host"], "https://httpbin.org");
    let listed: Vec<(String, Format)> = files(&dir)
        .into_iter()
        .map(|f| (f.name, f.format))
        .collect();
    assert_eq!(
        listed,
        [
            ("api.json".to_string(), Format::Postman),
            ("requests 2.http".into(), Format::Http),
            ("requests.http".into(), Format::Http),
            ("users/get.bru".into(), Format::Bruno),
        ]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Lua scripts run before and after their request: a pre-script's variables and changes go into
/// the request, a post-script's assertions are reported, and what they set reaches the next one.
#[test]
fn runs_lua_scripts() {
    let (one, s1) = echo();
    let (two, s2) = echo();
    let text = format!(
        r#"@one = {one}
@two = {two}

### @name First
< {{
  env.set("token", "abc")
  print("pre", req.method, req.headers["x-from"])
  return {{ headers = {{ ["X-From"] = "pre" }}, body = json.encode({{ a = {{ 1, 2 }}, b = dofile }}) }}
}}
POST {{{{one}}}}/one?t={{{{token}}}}
X-From: file

hi

> {{
  local j = response.json()
  expect(response.status).toBe(404)
  expect(j.line).toContain("t=abc")
  env.set("seen", j.line:match("t=(%w+)"))
}}

### @name Second
GET {{{{two}}}}/two?s={{{{seen}}}}

> {{
  test("ok", function() expect(response.ok).toBe(true) end)
  expect(tostring(io) .. tostring(os) .. tostring(loadfile)).toBe("nilnilnil")
}}
"#
    );
    let r = read(Format::Http, &text, None).unwrap();
    assert!(matches!(r.list[0].pre, Some(Script::Lua(_))));
    let mut vars = Vars::new(r.vars.clone(), HashMap::new(), None);
    let first = run(&r.list[0], &mut vars);
    // A request that wasn't sent would leave its server waiting.
    assert!(first.got.is_ok(), "{:?}", first.got);
    s1.join().unwrap();
    assert_eq!(first.got.as_ref().unwrap().status, 404);
    assert!(first.request.url.ends_with("/one?t=abc"));
    assert_eq!(
        first.request.headers,
        [("X-From".to_string(), "pre".to_string())]
    );
    assert_eq!(first.request.body.as_deref(), Some(r#"{"a":[1,2]}"#));
    assert_eq!(first.pre.unwrap().unwrap().logs, ["pre\tPOST\tfile"]);
    assert_eq!(first.post.unwrap().unwrap().failures, Vec::<String>::new());
    assert_eq!(vars.all()["seen"], "abc");
    let second = run(&r.list[1], &mut vars);
    assert!(second.got.is_ok(), "{:?}", second.got);
    s2.join().unwrap();
    assert!(second.request.url.ends_with("/two?s=abc"));
    assert_eq!(
        second.post.unwrap().unwrap().failures,
        ["expected false to be true"]
    );
}

#[test]
fn a_failed_pre_script_stops_its_request() {
    let text = "< {\n  local x = 1\n  error(\"no token\")\n}\nGET http://127.0.0.1:9/\n";
    let r = read(Format::Http, text, None).unwrap();
    let got = run(
        &r.list[0],
        &mut Vars::new(r.vars.clone(), HashMap::new(), None),
    );
    assert_eq!(
        got.got.unwrap_err(),
        "The pre-script failed on line 3: no token"
    );
    // A script file is read beside the request file; a JavaScript one isn't run.
    let dir = std::env::temp_dir().join(format!("ferry-api-lua-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("check.lua"), "expect(1).toBe(1)\n").unwrap();
    let text =
        "GET http://h.test/\n\n> check.lua\n\n###\nGET http://h.test/\n\n> {% client.test(); %}\n";
    let r = read(Format::Http, text, Some(&dir)).unwrap();
    assert!(
        matches!(&r.list[0].post, Some(Script::Lua(c)) if c.name == "check.lua" && c.line == 1)
    );
    assert!(!r.list[0].js() && r.list[1].js());
    let r = read(Format::Http, text, None).unwrap();
    assert!(matches!(&r.list[0].post, Some(Script::Unread(_))));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A Lua script's `require`: files in the request file's folder, each run once for a script.
#[test]
fn lua_scripts_require_files_beside_the_request_file() {
    let top = std::env::temp_dir().join(format!("ferry-api-require-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&top);
    let dir = top.join("requests");
    std::fs::create_dir_all(dir.join("lib/deep")).unwrap();
    let put = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
    put(
        "lib/sign.lua",
        "local key = require('./key')\nruns = (runs or 0) + 1\n\
         return { sign = function(s) return s .. key.of() end, later = function() return require('./key') end }\n",
    );
    put(
        "lib/key.lua",
        "local M = {}\nfunction M.of() return env.get('k') .. require('../top').n end\nreturn M\n",
    );
    put("top.lua", "return { n = 7 }\n");
    put("nothing.lua", "print('ran')\n");
    put("lib/a.lua", "return require('lib.b')\n");
    put("lib/b.lua", "\nreturn require('./a')\n");
    put("lib/bad.lua", "local x\n\nreturn x.y\n");
    put("lib/odd.lua", "return 1\nlocal = 2\n");
    put("lib/uses_bad.lua", "return require './bad'\n");
    put("notes.txt", "secret");
    put("chunk.lua", "\u{1b}Lua");
    std::fs::write(top.join("outside.lua"), "return 'out'").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(top.join("outside.lua"), dir.join("link.lua")).unwrap();
    let long = format!("lib/deep/{}é{}.lua", "a".repeat(50), "b".repeat(38));
    put(&long, "local x\nreturn x.y\n");
    for n in 0..250 {
        put(
            &format!("lib/deep/n{n}.lua"),
            &format!("return require('./n{}')\n", n + 1),
        );
    }

    let run_in = |dir: Option<&Path>, code: &str| {
        let text = format!("@k = K\n\n< {{\n{code}\n}}\nGET http://127.0.0.1:9/\n");
        let r = read(Format::Http, &text, dir).unwrap();
        run(
            &r.list[0],
            &mut Vars::new(r.vars.clone(), HashMap::new(), None),
        )
        .pre
        .unwrap()
        .map(|ran| ran.logs)
    };
    let script = |code: &str| run_in(Some(&dir), code);
    let logs = script(
        "local s = require('lib.sign')\n\
         print(s.sign('x'), s == require('./lib/sign.lua'), s == require('lib/sign'), runs)\n\
         print(s.later() == require('lib.key'), require('nothing'), require('nothing'))\n\
         print(package, io, os, debug)\n\
         print(pcall(require, 'none'))\n\
         local ok, load_it = pcall(load, \"return require('./top').n\")\nprint(load_it())",
    )
    .unwrap();
    assert_eq!(logs[0], "xK7\ttrue\ttrue\t1");
    assert_eq!(logs[1], "ran");
    assert_eq!(logs[2], "true\ttrue\ttrue");
    assert_eq!(logs[3], "nil\tnil\tnil\tnil");
    assert!(logs[4].starts_with("false\t") && logs[4].contains("can't import none"));
    assert_eq!(logs[5], "7");

    let e = |code: &str| script(code).unwrap_err();
    assert!(
        e("require('lib.a')").starts_with(
            "The pre-script failed in lib/b.lua, line 2: lib/a.lua requires itself, or"
        ),
        "{}",
        e("require('lib.a')")
    );
    for code in ["require('lib.bad')", "require('lib.uses_bad')"] {
        assert!(
            e(code).starts_with("The pre-script failed in lib/bad.lua, line 3: attempt to index"),
            "{}",
            e(code)
        );
    }
    let odd = e("require('lib.odd')");
    assert!(
        odd.starts_with("The pre-script failed in lib/odd.lua, line 2: "),
        "{odd}"
    );
    let far = e(&format!("require('./{long}')"));
    assert!(
        far.starts_with(&format!("The pre-script failed in {long}, line 2: ")),
        "{far}"
    );
    // Its own errors still name the request file's line.
    let own = e("require('top')\nerror('no')");
    assert_eq!(own, "The pre-script failed on line 5: no");
    for path in ["../outside", "link", "missing", "/etc/hosts", "lib"] {
        assert_eq!(
            e(&format!("local x\nrequire('{path}')")),
            format!(
                "The pre-script failed on line 5: A script can't import {path}: there's no such file in the request file's folder."
            )
        );
    }
    assert!(e("require('./notes.txt')").ends_with("it isn't a .lua file."));
    assert!(
        e("require('chunk')").contains("binary"),
        "{}",
        e("require('chunk')")
    );
    // Too deep, or too many, is an error like another.
    assert!(script("require('lib.deep.n0')").is_err());
    let many = e("for n = 250, 0, -1 do pcall(require, 'lib.deep.n' .. n) end\nrequire('top')");
    assert!(
        many.ends_with("A script can require 200 files, no more."),
        "{many}"
    );
    assert!(
        run_in(None, "require('top')")
            .unwrap_err()
            .ends_with("only for .http files on this computer.")
    );
    // One in a file looks from its own folder with ./, from the request file's without.
    put(
        "lib/main.lua",
        "print(require('./key') == require('lib.key'))\n",
    );
    let r = read(
        Format::Http,
        "< lib/main.lua\nGET http://127.0.0.1:9/\n",
        Some(&dir),
    )
    .unwrap();
    let ran = run(&r.list[0], &mut Vars::default());
    assert_eq!(ran.pre.unwrap().unwrap().logs, ["true"]);
    let _ = std::fs::remove_dir_all(&top);
}

/// JetBrains' `client.global` gives way to the environment, as there, and hides the file's own.
#[test]
fn the_environment_beats_client_global() {
    let one = |v: &str| HashMap::from([("v".to_string(), v.to_string())]);
    let mut vars = Vars::new(one("file"), HashMap::new(), None);
    vars.client = one("client");
    assert_eq!(vars.all()["v"], "client");
    vars.environment = one("env");
    assert_eq!(vars.all()["v"], "env");
    vars.runtime = one("runtime");
    assert_eq!(vars.all()["v"], "runtime");
    vars.set("v", "lua");
    assert_eq!(vars.all()["v"], "lua");
}

#[test]
fn reads_environments_beside_a_file() {
    let dir = std::env::temp_dir().join(format!("ferry-api-env-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let put = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
    put(
        "dev.env",
        "# hello_api's\nparam.host = http://dev\nuser = 'ann'\n",
    );
    put(
        "dev.env.json",
        r#"{"param": {"host": "http://not", "port": 8080}}"#,
    );
    put(
        "prod.env.json",
        r#"{"base_url": "https://prod", "param": {"host": "https://prod"}}"#,
    );
    put(
        "http-client.env.json",
        r#"{"$shared": {}, "local": {"host": "http://localhost", "token": "public"}}"#,
    );
    put(
        "http-client.private.env.json",
        r#"{"local": {"token": "secret"}}"#,
    );
    assert_eq!(environments(&dir), ["dev", "local", "prod"]);
    let dev = environment(&dir, Some("dev"));
    assert_eq!(
        (
            dev["host"].as_str(),
            dev["user"].as_str(),
            dev["port"].as_str()
        ),
        ("http://dev", "ann", "8080")
    );
    let local = environment(&dir, Some("local"));
    assert_eq!(
        (local["host"].as_str(), local["token"].as_str()),
        ("http://localhost", "secret")
    );
    // None: hello_api's files together, the first by name winning; JetBrains' need a name.
    let all = environment(&dir, None);
    assert_eq!(all["host"], "http://dev");
    assert_eq!(all["base_url"], "https://prod");
    assert!(!all.contains_key("token"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A `.flow` runs its steps' requests after those they depend on, each setting variables from
/// its answer for the next; a selection picks steps, and a wrong flow says what's wrong where.
#[test]
fn runs_a_flow() {
    let dir = std::env::temp_dir().join(format!("ferry-api-flow-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("auth")).unwrap();
    std::fs::write(
        dir.join("auth/sign.http"),
        "@who = file\n\n### @name Other\nGET {{base}}/other\n\n### @name Register\nPOST {{base}}/register?who={{who}}\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("next.http"),
        "GET {{base}}/next?code={{code}}&x={{x}}\n",
    )
    .unwrap();
    let (one, s1) = echo();
    let (two, s2) = echo();
    let text = format!(
        "# Sign up\nflow {{ name: Sign up }}\n\nstep finish {{\n  file: next.http\n  depends_on: [notify]\n}}\n\nenv {{\n  base: {one}\n  who: flow\n}}\n\nparallel notify {{\n  depends_on: register\n  step mid {{ file: next.http }}\n}}\n\nstep register {{\n  file: auth/sign.http\n  entry: Register\n  capture {{\n    code: res.status\n    x: res.body.line\n    kind: res.headers.content-type\n    none: res.body.nothing\n  }}\n}}\n"
    );
    let r = read(Format::Flow, &text, Some(&dir)).unwrap();
    let names: Vec<&str> = r.list.iter().map(|r| r.name.as_str()).collect();
    assert!(
        names[0] == "register: Register"
            && names[1].starts_with("mid: ")
            && names[2].starts_with("finish: ")
    );
    // The flow's env beats the file's own.
    assert_eq!(r.vars["who"], "flow");
    // A cursor in a step picks it.
    let at = text.find("entry: Register").unwrap();
    assert_eq!(picked(&r.list, at..at), [0]);
    let mut vars = Vars::new(r.vars.clone(), HashMap::new(), None);
    let first = run(&r.list[0], &mut vars);
    assert!(first.got.is_ok(), "{:?}", first.got);
    s1.join().unwrap();
    assert!(first.request.url.ends_with("/register?who=flow"));
    assert_eq!(vars.all()["code"], "404");
    assert_eq!(vars.all()["x"], "POST /register?who=flow HTTP/1.1");
    assert_eq!(vars.all()["kind"], "application/json");
    assert_eq!(first.captured.last().unwrap(), &("none".to_string(), None));
    vars.set("base", &two);
    vars.set("x", "y");
    let second = run(&r.list[1], &mut vars);
    assert!(second.got.is_ok(), "{:?}", second.got);
    s2.join().unwrap();
    assert!(second.request.url.ends_with("/next?code=404&x=y"));

    let wrong = |t: &str| read(Format::Flow, t, Some(&dir)).unwrap_err();
    assert_eq!(
        wrong(
            "step a {\n  file: next.http\n  depends_on: b\n}\nstep b {\n  file: next.http\n  depends_on: a\n}\n"
        ),
        "Step a depends on itself, through the steps it depends on."
    );
    assert_eq!(
        wrong("step a { file: next.http\n depends_on: c }"),
        "Step a depends on c, which isn't a step here."
    );
    assert_eq!(
        wrong("\n\nstep a {\n  entry: x\n}\n"),
        "Step a (line 3) has no file: write file: some.http in it."
    );
    assert_eq!(
        wrong("step a {\n  file: next.http\n"),
        "The { on line 1 is never closed."
    );
    assert_eq!(
        wrong("step a {\n  file: next.http\n  capture {\n    x: body.id\n  }\n}"),
        "Step a, line 4: \"body.id\" isn't something an answer has: write res.status, res.body, res.body.NAME or res.headers.NAME"
    );
    assert_eq!(
        wrong("step a { file: gone.http }").split(':').next(),
        Some("Step a")
    );
    assert_eq!(
        wrong("step a { file: auth/sign.http\nentry: Nope }"),
        "Step a: auth/sign.http has no request named Nope."
    );
    assert!(
        read(Format::Flow, "step a { file: next.http }", None)
            .unwrap_err()
            .contains("this computer's files")
    );

    // The JSON form, each step placed at its id.
    let json = r#"{"name": "j", "env": {"base": "http://h", "n": 1}, "nodes": [
  {"type": "step", "id": "last", "file": "next.http", "depends_on": "grp"},
  {"type": "parallel", "id": "grp", "depends_on": ["first"], "steps": [{"id": "inner", "file": "next.http"}]},
  {"type": "step", "id": "first", "file": "auth/sign.http", "capture": {"code": "res.status"}}
]}"#;
    let r = read(Format::Flow, json, Some(&dir)).unwrap();
    let ids: Vec<&str> = r
        .list
        .iter()
        .map(|r| r.name.split(':').next().unwrap())
        .collect();
    assert_eq!(ids, ["first", "inner", "last"]);
    assert_eq!(r.list[0].name, "first: Other");
    assert_eq!(r.vars["n"], "1");
    let at = json.find("auth/sign").unwrap();
    assert_eq!(picked(&r.list, at..at), [0]);
    assert_eq!(format("a.flow", json), Some(Format::Flow));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_curl_command_goes_on_in_its_quotes() {
    let body = "{\n  \"a\": \"it\"\n}";
    let one = format!("curl https://a.test/1 -d '{body}'\n");
    let two = "curl https://a.test/2 \\ \n  -d $'it\\'s\nso' -H \"A: \\\"b\"\n";
    let text = format!("# two\n{one}{two}curl https://a.test/3\n");
    for text in [text.clone(), text.replace('\n', "\r\n")] {
        let r = read(Format::Curl, &text, None).unwrap();
        let urls: Vec<_> = r.list.iter().map(|r| r.url.as_str()).collect();
        assert_eq!(
            urls,
            ["https://a.test/1", "https://a.test/2", "https://a.test/3"]
        );
        let sent = |i: usize| r.list[i].body.as_deref().unwrap().replace('\r', "");
        assert_eq!(sent(0), body);
        assert_eq!(sent(1), "it's\nso");
        // The cursor in a body picks its request.
        let at = text.find("\"a\"").unwrap();
        assert_eq!(picked(&r.list, at..at), [0]);
    }
    // A quote never closed ends with its line.
    let r = read(
        Format::Curl,
        "curl https://a.test/1 -d 'x\ncurl https://a.test/2\n",
        None,
    )
    .unwrap();
    assert_eq!(r.list.len(), 2);
}
