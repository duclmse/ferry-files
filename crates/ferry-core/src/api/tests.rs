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
    assert!(post
        .headers
        .contains(&("Content-Type".into(), "application/json".into())));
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

/// A body line that looks like a variable stays the body's.
#[test]
fn a_body_keeps_its_at_lines() {
    let text = "POST http://x.test/a\nContent-Type: text/plain\n\n@not = a variable\n";
    let r = read(Format::Http, text, None).unwrap();
    assert!(r.vars.is_empty());
    assert!(r.list[0]
        .body
        .as_deref()
        .unwrap()
        .contains("@not = a variable"));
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
fn echo() -> (String, std::thread::JoinHandle<()>) {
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
fn grpc_is_listed_not_sent() {
    let r = read(
        Format::Http,
        "GRPC grpc://h.test:1/pkg.Svc/Call\n\n{}\n",
        None,
    )
    .unwrap();
    assert_eq!(r.list[0].protocol, Protocol::Grpc);
    assert!(send(&r.list[0]).unwrap_err().contains("gRPC"));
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
