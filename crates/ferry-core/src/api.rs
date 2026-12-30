//! Request files run from the editor: `.http`/`.rest` collections, Postman, Bruno, OpenCollection,
//! OpenAPI/Swagger and HAR files, and curl commands, read with `ferry-request`'s
//! parsers. `read` lists a file's requests with where each is written, `picked` the ones a
//! selection covers, `send` sends one (blocking: off the UI thread), and `run` sends one with its
//! Lua scripts (`lua.rs`) or, with the `bun` feature, its JavaScript ones (Postman's, Bruno's,
//! `> {% … %}`) in the Bun installed here (`bun.rs`). gRPC requests are sent with the `grpc`
//! feature (`grpc.rs`). hello_api's `.flow` files (`flow.rs`) run requests of other files in order,
//! passing values of one's answer to the next.

#[cfg(feature = "bun")]
mod bun;
pub mod flow;
#[cfg(feature = "grpc")]
mod grpc;
mod imports;
mod lua;
pub use lua::{Code, Ran, Script};

use ferry_request::client_parser::{RequestSpans, request_collection_with_spans};
use ferry_request::{
    BrunoAdapter, CurlAdapter, HarAdapter, OpenApiAdapter, OpenCollectionAdapter, PostmanAdapter,
    ProtocolRequest, RequestEntry, TestCase,
};
use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The most of an answer's body kept.
const BODY_MAX: u64 = 16 << 20;
/// How long a request may take, answer included.
const TIMEOUT: Duration = Duration::from_secs(60);

/// The kinds of request file, by what `read` reads them with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// `.http` or `.rest`: requests one after another, `###` between them.
    Http,
    Bruno,
    Postman,
    OpenCollection,
    OpenApi,
    Har,
    /// One or more `curl` commands.
    Curl,
    /// hello_api's `.flow`: requests of other files, run in order.
    Flow,
}

impl Format {
    pub fn name(self) -> &'static str {
        match self {
            Format::Http => "HTTP requests",
            Format::Bruno => "Bruno request",
            Format::Postman => "Postman collection",
            Format::OpenCollection => "OpenCollection",
            Format::OpenApi => "OpenAPI description",
            Format::Har => "HAR capture",
            Format::Curl => "curl commands",
            Format::Flow => "request flow",
        }
    }
}

/// What file `name` with text `text` is read as, if it's a request file. A JSON or YAML file is
/// one only when its text says so (`info._postman_id`, `log.entries`, `openapi:`...).
pub fn format(name: &str, text: &str) -> Option<Format> {
    let ext = name
        .rsplit_once('.')
        .map(|(_, x)| x.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "http" | "rest" => Some(Format::Http),
        "bru" => Some(Format::Bruno),
        "har" => Some(Format::Har),
        "curl" => Some(Format::Curl),
        "flow" => Some(Format::Flow),
        "json" | "yaml" | "yml" => sniff(text),
        _ => None,
    }
}

/// A JSON or YAML file's format, from its top-level keys.
fn sniff(text: &str) -> Option<Format> {
    let head: String = text.chars().take(64 << 10).collect();
    let has = |k: &str| head.contains(&format!("\"{k}\"")) || head.contains(&format!("\n{k}:"));
    let starts = |k: &str| head.trim_start().starts_with(&format!("{k}:"));
    if has("_postman_id") || head.contains("schema.getpostman.com") {
        Some(Format::Postman)
    } else if has("log") && head.contains("\"entries\"") {
        Some(Format::Har)
    } else if has("openapi") || has("swagger") || starts("openapi") || starts("swagger") {
        Some(Format::OpenApi)
    } else if has("opencollection") || starts("opencollection") {
        Some(Format::OpenCollection)
    } else {
        None
    }
}

/// Whether `text` is a curl command, as a selection anywhere may be.
pub fn is_curl(text: &str) -> bool {
    let t = text.trim_start();
    t.strip_prefix("curl")
        .is_some_and(|r| r.starts_with(char::is_whitespace))
}

/// A request file the Developer view lists.
#[derive(Debug, Clone, PartialEq)]
pub struct RequestFile {
    /// Its app path.
    pub path: String,
    /// Its path in the folder listed: "users/make.http".
    pub name: String,
    pub format: Format,
}

/// Most request files listed, and how deep in the folder they're looked for.
const FILES_MAX: usize = 500;
const FILES_DEPTH: usize = 4;

/// The request files in `dir` and the folders in it, by name. A JSON or YAML file is one when its
/// start says it's a collection; hidden files and folders are left out.
pub fn files(dir: &Path) -> Vec<RequestFile> {
    let mut out = vec![];
    let mut todo = vec![(dir.to_path_buf(), String::new(), 0)];
    while let Some((d, rel, depth)) = todo.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with('.') || out.len() >= FILES_MAX {
                continue;
            }
            let shown = if rel.is_empty() {
                name.clone()
            } else {
                format!("{rel}/{name}")
            };
            let Ok(kind) = e.file_type() else {
                continue;
            };
            if kind.is_dir() {
                if depth + 1 < FILES_DEPTH {
                    todo.push((e.path(), shown, depth + 1));
                }
                continue;
            }
            let lower = name.to_ascii_lowercase();
            let sniffed = [".json", ".yaml", ".yml"]
                .iter()
                .any(|x| lower.ends_with(x));
            let head = if sniffed {
                head_of(&e.path())
            } else {
                String::new()
            };
            if let Some(format) = format(&name, &head) {
                out.push(RequestFile {
                    path: crate::platform::app_path(&e.path()),
                    name: shown,
                    format,
                });
            }
        }
    }
    out.sort_by_key(|f| f.name.to_lowercase());
    out
}

/// The first 64 KB of a file, as text: enough to tell a collection by.
fn head_of(path: &Path) -> String {
    use std::io::Read;
    let mut buf = vec![];
    if let Ok(f) = std::fs::File::open(path) {
        let _ = f.take(64 << 10).read_to_end(&mut buf);
    }
    String::from_utf8_lossy(&buf).into_owned()
}

/// What a new request file starts with: a variable, and a request to run with ⌘↵.
const NEW_FILE: &str = "\
# Requests: put the cursor in one (or select several) and press ⌘↵ (Ctrl+Enter) to send it.
# {{name}} is filled in from @name = value lines; ### starts the next request.

@host = https://httpbin.org

### @name Get something
GET {{host}}/get?id={{$randomInt}}
Accept: application/json

### @name Send JSON
POST {{host}}/post
Content-Type: application/json

{
  \"id\": \"{{$guid}}\",
  \"at\": \"{{$isoTimestamp}}\"
}
";

/// Makes a new request file in `dir` ("requests.http", else "requests 2.http"...), made if it
/// isn't there, and gives its app path. It never replaces a file.
pub fn new_file(dir: &Path) -> Result<String, String> {
    use std::io::Write;
    std::fs::create_dir_all(dir).map_err(|e| format!("Can't make {}: {e}", dir.display()))?;
    for n in 1..1000 {
        let name = match n {
            1 => "requests.http".to_string(),
            n => format!("requests {n}.http"),
        };
        let path = dir.join(name);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut f) => {
                f.write_all(NEW_FILE.as_bytes())
                    .map_err(|e| format!("Can't write {}: {e}", path.display()))?;
                return Ok(crate::platform::app_path(&path));
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("Can't make {}: {e}", path.display())),
        }
    }
    Err(format!(
        "{} has too many request files named requests.",
        dir.display()
    ))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protocol {
    Http,
    GraphQl,
    /// gRPC, sent by `grpc.rs` (feature `grpc`).
    Grpc,
}

/// One request of a file, its `{{variables}}` not yet filled in.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub name: String,
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
    pub protocol: Protocol,
    /// Where in the file it's written: picked when a selection touches it.
    pub at: Range<usize>,
    /// Its script before it is sent, and after it's answered.
    pub pre: Option<Script>,
    pub post: Option<Script>,
    /// A flow's step: the variables its answer sets.
    pub capture: Vec<(String, flow::Capture)>,
    /// A gRPC request's `.proto` file, on the computer.
    pub proto: Option<String>,
}

impl Request {
    /// It has a JavaScript script, which isn't run everywhere (`js_refusal`).
    pub fn js(&self) -> bool {
        [&self.pre, &self.post]
            .iter()
            .any(|s| matches!(s, Some(Script::Js(_))))
    }
}

/// A file's requests and the variables it sets for them.
#[derive(Debug, Clone, Default)]
pub struct Requests {
    pub list: Vec<Request>,
    pub vars: HashMap<String, String>,
}

/// The requests in `text`, read as `format`. `dir` is the file's folder on the computer, where
/// a `.http` file's `< body.json` is read from; None for a phone's or server's file.
pub fn read(format: Format, text: &str, dir: Option<&Path>) -> Result<Requests, String> {
    let cases = |tests: Vec<TestCase>,
                 vars: HashMap<String, String>,
                 how: &dyn Fn(&TestCase) -> Vec<String>| {
        let mut list: Vec<Request> = tests.iter().map(from_case).collect();
        place(&mut list, &tests, text, how);
        Requests { list, vars }
    };
    let leaf = |t: &TestCase| vec![quoted(t.name.rsplit('/').next().unwrap_or(&t.name))];
    match format {
        Format::Http => read_http(text, dir),
        Format::Curl => Ok(read_curl(text)),
        Format::Flow => read_flow(text, dir),
        Format::Bruno => {
            let t = BrunoAdapter::import(text)
                .map_err(|e| format!("This Bruno file can't be read: {e}"))?;
            let mut r = from_case(&t);
            r.at = 0..text.len();
            Ok(Requests {
                list: vec![r],
                vars: HashMap::new(),
            })
        }
        Format::Postman => {
            let c = PostmanAdapter::import(text)
                .map_err(|e| format!("This Postman collection can't be read: {e}"))?;
            Ok(cases(c.tests, c.variables, &leaf))
        }
        Format::OpenCollection => {
            let c = OpenCollectionAdapter::import(text)
                .map_err(|e| format!("This OpenCollection can't be read: {e}"))?;
            let names = |t: &TestCase| {
                let n = t.name.rsplit('/').next().unwrap_or(&t.name);
                vec![quoted(n), format!("name: {n}")]
            };
            Ok(cases(c.tests, c.env, &names))
        }
        Format::OpenApi => {
            let c = OpenApiAdapter::import(text)
                .map_err(|e| format!("This OpenAPI description can't be read: {e}"))?;
            let names = |t: &TestCase| {
                let mut n = vec![quoted(&t.name), format!("operationId: {}", t.name)];
                n.push(format!("summary: {}", t.name));
                n
            };
            Ok(cases(c.tests, HashMap::new(), &names))
        }
        Format::Har => {
            let c = HarAdapter::import(text)
                .map_err(|e| format!("This HAR capture can't be read: {e}"))?;
            let url = |t: &TestCase| vec![quoted(t.request.endpoint())];
            Ok(cases(c.tests, HashMap::new(), &url))
        }
    }
}

/// A flow's steps, each the request its file names, placed at the step; the flow's `env` and the
/// step files' variables are the variables, the flow's winning.
fn read_flow(text: &str, dir: Option<&Path>) -> Result<Requests, String> {
    let f = flow::read(text)?;
    let dir = dir.ok_or(
        "A flow's steps are files beside it, so a flow runs only from this computer's files.",
    )?;
    let mut vars: HashMap<String, String> = f.env.iter().cloned().collect();
    let mut list = vec![];
    // A file named by several steps is read once.
    let mut files: HashMap<&str, Requests> = HashMap::new();
    for step in &f.steps {
        if !files.contains_key(step.file.as_str()) {
            let path = dir.join(&step.file);
            let words = std::fs::read_to_string(&path)
                .map_err(|e| format!("Step {}: {} can't be read: {e}", step.id, step.file))?;
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let format = match format(&name, &words) {
                Some(Format::Flow) | None => {
                    return Err(format!(
                        "Step {}: {} isn't a request file Ferry reads.",
                        step.id, step.file
                    ));
                }
                Some(f) => f,
            };
            let got = read(format, &words, path.parent())
                .map_err(|e| format!("Step {}: {e}", step.id))?;
            files.insert(&step.file, got);
        }
        let got = &files[step.file.as_str()];
        for (k, v) in &got.vars {
            vars.entry(k.clone()).or_insert_with(|| v.clone());
        }
        let leaf = |n: &str| n.rsplit('/').next().unwrap_or(n).to_string();
        let r = match &step.entry {
            Some(e) => got
                .list
                .iter()
                .find(|r| &r.name == e)
                .or_else(|| got.list.iter().find(|r| leaf(&r.name) == *e)),
            None => got.list.first(),
        };
        let mut r = r
            .ok_or_else(|| match &step.entry {
                Some(e) => format!("Step {}: {} has no request named {e}.", step.id, step.file),
                None => format!("Step {}: {} has no requests.", step.id, step.file),
            })?
            .clone();
        r.name = format!("{}: {}", step.id, r.name);
        r.at = step.at.clone();
        r.capture = step.capture.clone();
        list.push(r);
    }
    Ok(Requests { list, vars })
}

/// `s` as a JSON string, as it's found in a JSON file.
fn quoted(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_default()
}

/// Puts each request where its text is found (`needles` of it, the first found, in the order
/// the requests are listed), up to the next one's: a collection written by hand lists them in
/// file order. One whose text isn't found isn't picked by a selection.
fn place(
    list: &mut [Request],
    tests: &[TestCase],
    text: &str,
    needles: &dyn Fn(&TestCase) -> Vec<String>,
) {
    let mut from = 0;
    let mut starts = vec![];
    for t in tests {
        let found = needles(t)
            .iter()
            .filter(|n| n.len() > 2)
            .find_map(|n| text[from..].find(n.as_str()).map(|i| from + i));
        if let Some(i) = found {
            from = i + 1;
        }
        starts.push(found);
    }
    for (n, r) in list.iter_mut().enumerate() {
        let Some(start) = starts[n] else {
            r.at = 0..0;
            continue;
        };
        let end = starts[n + 1..]
            .iter()
            .flatten()
            .next()
            .copied()
            .unwrap_or(text.len());
        r.at = start..end;
    }
}

fn from_case(t: &TestCase) -> Request {
    let js = |s: &Option<String>, name: &str| {
        s.as_ref().map(|code| {
            Script::Js(Code {
                name: name.into(),
                code: code.clone(),
                line: 0,
                dir: None,
            })
        })
    };
    let (method, url, headers, body, protocol) = match &t.request {
        ProtocolRequest::Http(h) => (
            h.method.clone(),
            h.url.clone(),
            h.headers.clone(),
            h.body.clone(),
            Protocol::Http,
        ),
        ProtocolRequest::GraphQl(g) => {
            let (headers, body) = graphql(&g.query, g.operation_name.as_deref(), &g.variables_json);
            (
                "POST".into(),
                g.endpoint.clone(),
                headers,
                Some(body),
                Protocol::GraphQl,
            )
        }
        ProtocolRequest::Grpc(g) => (
            "GRPC".into(),
            format!("{}/{}/{}", g.endpoint, g.service, g.method),
            g.metadata.clone(),
            Some(g.message_json.clone()),
            Protocol::Grpc,
        ),
    };
    Request {
        name: t.name.clone(),
        method,
        url,
        headers,
        body,
        protocol,
        at: 0..0,
        // Postman's, Bruno's and OpenCollection's scripts are JavaScript.
        pre: js(&t.pre_script, "pre-script"),
        post: js(&t.post_script, "post-script"),
        capture: vec![],
        proto: match &t.request {
            ProtocolRequest::Grpc(g) => g.proto_file.clone(),
            _ => None,
        },
    }
}

/// A GraphQL operation as it's posted: JSON with its query, name and variables.
fn graphql(query: &str, name: Option<&str>, vars: &str) -> (Vec<(String, String)>, String) {
    let vars: serde_json::Value = serde_json::from_str(vars).unwrap_or(serde_json::json!({}));
    let mut body = serde_json::json!({ "query": query, "variables": vars });
    if let Some(n) = name {
        body["operationName"] = n.into();
    }
    (
        vec![("Content-Type".into(), "application/json".into())],
        body.to_string(),
    )
}

/// The curl commands in `text`: each starts on a line of its own with `curl` and goes on over
/// lines that end in `\`, or in quotes that aren't closed yet.
fn read_curl(text: &str) -> Requests {
    let mut list = vec![];
    let mut pos = 0;
    while pos < text.len() {
        let line = text[pos..].split_inclusive('\n').next().unwrap_or("");
        let end = if is_curl(line) {
            let end = pos + curl_end(&text[pos..]);
            if let Ok(t) = CurlAdapter::import(text[pos..end].trim(), None) {
                let mut r = from_case(&t);
                r.at = pos..end;
                list.push(r);
            }
            end
        } else {
            pos + line.len()
        };
        pos = end;
    }
    Requests {
        list,
        vars: HashMap::new(),
    }
}

/// Where the command `text` starts with ends, its last line's break included. Quotes are a
/// shell's, as `CurlAdapter` reads them.
fn curl_end(text: &str) -> usize {
    let b = text.as_bytes();
    let line_end = |at: usize| text[at..].find('\n').map_or(text.len(), |i| at + i + 1);
    // The end of the first line that ends in quotes: the command's too when they're never closed,
    // so that a stray quote doesn't take in all the commands below.
    let mut unclosed = None;
    // The quote it's in, and whether `\` escapes there.
    let mut quote: Option<(u8, bool)> = None;
    let mut at = 0;
    while at < b.len() {
        match (b[at], quote) {
            (b'\\', None | Some((_, true))) => {
                let end = line_end(at);
                // Spaces after the last `\` are easily left there, so they're let pass.
                if quote.is_none() && text[at + 1..end].trim().is_empty() {
                    at = end;
                    continue;
                }
                at += 1;
            }
            (c, Some((q, _))) if c == q => quote = None,
            (b'\n', None) => return at + 1,
            (b'\n', Some(_)) => {
                unclosed.get_or_insert(at + 1);
            }
            (b'"', None) => quote = Some((b'"', true)),
            (b'\'', None) => quote = Some((b'\'', at > 0 && b[at - 1] == b'$')),
            _ => {}
        }
        at += 1;
    }
    match unclosed {
        Some(end) if quote.is_some() => end,
        _ => text.len(),
    }
}

/// Whether line `l` sets a variable, as `@host = example.com` does (as VS Code's REST Client and
/// JetBrains' HTTP client write them), and its name and value.
fn variable(l: &str) -> Option<(&str, &str)> {
    let (name, value) = l.trim().strip_prefix('@')?.split_once('=')?;
    let name = name.trim();
    let ok = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'));
    ok.then(|| (name, value.trim()))
}

/// A line's place in the text, and the variable it sets, if it does.
type Line = (Range<usize>, Option<(String, String)>);

/// A `.http` file's text without its `@name = value` lines, which ferry_request doesn't read
/// (blanked, so places stay the same; those in a body stay), and the variables they set.
fn without_variables(text: &str) -> Result<(String, HashMap<String, String>), String> {
    let lines: Vec<Line> = {
        let mut pos = 0;
        text.split_inclusive('\n')
            .map(|l| {
                let at = pos..pos + l.len();
                pos += l.len();
                (at, variable(l).map(|(k, v)| (k.to_string(), v.to_string())))
            })
            .collect()
    };
    let blank = |keep: &dyn Fn(&Range<usize>) -> bool| {
        let mut out = String::with_capacity(text.len());
        for (at, var) in &lines {
            let l = &text[at.clone()];
            if var.is_some() && !keep(at) {
                out.extend(
                    l.chars()
                        .map(|c| if c == '\n' || c == '\r' { c } else { ' ' }),
                );
            } else {
                out.push_str(l);
            }
        }
        out
    };
    let parse = |t: &str| -> Result<Vec<Range<usize>>, String> {
        let got = request_collection_with_spans(t)
            .map_err(|e| format!("This file's requests can't be read: {e}"))?;
        Ok(got.into_iter().map(|(_, s)| s.body).collect())
    };
    let all = blank(&|_| false);
    let bodies = parse(&all)?;
    let in_body = |at: &Range<usize>| {
        bodies
            .iter()
            .any(|b| b.start <= at.start && at.start < b.end)
    };
    let shown = blank(&in_body);
    let mut vars = HashMap::new();
    for (at, var) in &lines {
        if let (Some((k, v)), false) = (var, in_body(at)) {
            vars.insert(k.clone(), v.clone());
        }
    }
    Ok((shown, vars))
}

/// A `.http` file's requests.
fn read_http(text: &str, dir: Option<&Path>) -> Result<Requests, String> {
    let (shown, vars) = without_variables(text)?;
    let got = request_collection_with_spans(&shown)
        .map_err(|e| format!("This file's requests can't be read: {e}"))?;
    let mut list = vec![];
    let mut prev_end = 0;
    for (entry, spans) in got {
        let end = end_of(&spans);
        let mut r = http_entry(entry, &shown, dir)?;
        // From the end of the one before: its `###` lines and scripts are this one's.
        r.at = prev_end..end;
        prev_end = end;
        list.push(r);
    }
    Ok(Requests { list, vars })
}

fn end_of(s: &RequestSpans) -> usize {
    s.line.end.max(s.headers.end).max(s.body.end)
}

/// One `.http` request as it's sent, as hello_api's runner makes it (`entry_to_test_case`).
/// `src` is the text parsed, which keeps the file's offsets: a Lua block's errors name its line.
fn http_entry(entry: RequestEntry<'_>, src: &str, dir: Option<&Path>) -> Result<Request, String> {
    use ferry_request::{Body, Url, UrlSegment};
    let url = match &entry.request.request_line.url {
        Url::Raw(raw) => raw
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect(),
        Url::Segments {
            host,
            path,
            query_params,
        } => {
            let mut out = String::new();
            for seg in host.iter().chain(path).chain(query_params) {
                match seg {
                    UrlSegment::Text(t) => out.push_str(t),
                    UrlSegment::Variable(v) => {
                        out.push_str("{{");
                        out.push_str(v);
                        out.push_str("}}");
                    }
                }
            }
            out
        }
    };
    let method = entry.request.request_line.method.to_uppercase();
    let params = &entry.metadata.params;
    let desc = entry.metadata.description.join(" ");
    let file = |p: &str| -> Result<String, String> {
        let Some(dir) = dir else {
            return Err(format!(
                "{p} can be read only beside a file on the computer."
            ));
        };
        let at: PathBuf = dir.join(p.trim());
        std::fs::read_to_string(&at).map_err(|e| format!("Can't read {}: {e}", at.display()))
    };
    let made = |name: &str, code: &str, line: usize| Code {
        name: name.into(),
        code: code.into(),
        line,
        dir: dir.map(Path::to_path_buf),
    };
    let script = |s: &Option<ferry_request::Script>, name: &str| -> Option<Script> {
        let line = |code: &str| {
            let at = (code.as_ptr() as usize).wrapping_sub(src.as_ptr() as usize);
            src.get(..at).map_or(1, |b| b.matches('\n').count() + 1)
        };
        Some(match *s.as_ref()? {
            ferry_request::Script::LuaInline(code) => Script::Lua(made(name, code, line(code))),
            ferry_request::Script::Inline(code) => Script::Js(made(name, code, line(code))),
            ferry_request::Script::File(p) => match file(p) {
                Ok(code) if p.trim().to_ascii_lowercase().ends_with(".lua") => {
                    Script::Lua(made(p.trim(), &code, 1))
                }
                Ok(code) => Script::Js(made(p.trim(), &code, 1)),
                Err(e) => Script::Unread(e),
            },
        })
    };
    let (pre, post) = (
        script(&entry.pre_script, "pre-script"),
        script(&entry.post_script, "post-script"),
    );
    // `### @grpc-service` names the service instead of the address; the .proto is beside the file.
    let url = match params.get("grpc-service") {
        Some(svc) if method == "GRPC" => with_service(&url, svc.trim()),
        _ => url,
    };
    let proto = params.get("grpc-proto-file").map(|p| match dir {
        Some(d) => d.join(p.trim()).to_string_lossy().into_owned(),
        None => p.trim().to_string(),
    });
    let (protocol, method, headers, body) = match method.as_str() {
        "GRAPHQL" | "GQL" => {
            let query = match params.get("graphql-file") {
                Some(f) => file(f)?,
                None => match &entry.request.body {
                    Some(Body::Raw(s)) => s.trim().to_string(),
                    None => String::new(),
                    _ => return Err("A GraphQL request's body must be its query.".into()),
                },
            };
            let vars = params.get("graphql-variables").copied().unwrap_or("{}");
            let (mut headers, body) =
                graphql(&query, params.get("graphql-operation").copied(), vars);
            for (k, v) in entry.request.headers.iter() {
                headers.retain(|(h, _)| !h.eq_ignore_ascii_case(k));
                headers.push((k.to_string(), v.to_string()));
            }
            (Protocol::GraphQl, "POST".to_string(), headers, Some(body))
        }
        "GRPC" => {
            let body = match &entry.request.body {
                Some(Body::Raw(s)) => Some(s.clone()),
                _ => None,
            };
            // Metadata from `### @grpc-metadata-NAME value` lines and from header lines.
            let mut headers: Vec<(String, String)> = params
                .iter()
                .filter_map(|(k, v)| {
                    Some((k.strip_prefix("grpc-metadata-")?.to_string(), v.to_string()))
                })
                .collect();
            headers.extend(
                entry
                    .request
                    .headers
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.to_string())),
            );
            (Protocol::Grpc, method, headers, body)
        }
        _ => {
            let mut headers: Vec<(String, String)> = entry
                .request
                .headers
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect();
            let boundary = format!("----FerryBoundary{:016x}", rand_u64());
            let has_type = headers
                .iter()
                .any(|(k, _)| k.eq_ignore_ascii_case("content-type"));
            let body = entry.request.body;
            let kind = match &body {
                Some(Body::Form { .. }) => {
                    headers.retain(|(k, _)| !k.eq_ignore_ascii_case("content-type"));
                    Some(format!("multipart/form-data; boundary={boundary}"))
                }
                _ if has_type => None,
                Some(Body::Multipart { boundary, .. }) => {
                    Some(format!("multipart/form-data; boundary={boundary}"))
                }
                Some(Body::FormUrlEncoded { .. }) => {
                    Some("application/x-www-form-urlencoded".into())
                }
                Some(Body::Raw(s)) => kind_of_text(s),
                Some(Body::File(p)) => kind_of_file(p),
                None => None,
            };
            if let Some(k) = kind {
                headers.push(("Content-Type".into(), k));
            }
            let body = match body {
                None => None,
                Some(Body::Raw(s)) => Some(s),
                Some(Body::File(p)) => Some(file(&p)?),
                Some(Body::Multipart { boundary, parts }) => {
                    let parts: Vec<_> = parts
                        .into_iter()
                        .map(|p| (p.headers, part(p.content)))
                        .collect();
                    Some(multipart(&boundary, parts, &file)?)
                }
                Some(Body::Form { fields }) => {
                    let parts = fields
                        .into_iter()
                        .map(|f| {
                            let mut cd = format!("form-data; name=\"{}\"", f.name);
                            let mut headers = vec![];
                            for (k, v) in &f.attrs {
                                if k.eq_ignore_ascii_case("filename") {
                                    cd.push_str(&format!("; filename=\"{v}\""));
                                } else if k.eq_ignore_ascii_case("content-type")
                                    || k.eq_ignore_ascii_case("type")
                                {
                                    headers.push(("Content-Type".to_string(), v.clone()));
                                } else {
                                    cd.push_str(&format!("; {k}=\"{v}\""));
                                }
                            }
                            headers.insert(0, ("Content-Disposition".to_string(), cd));
                            let content = match f.value {
                                ferry_request::http_request::FormFieldValue::Text(t) => {
                                    Part::Text(t)
                                }
                                ferry_request::http_request::FormFieldValue::File(p) => {
                                    Part::File(p)
                                }
                            };
                            (headers, content)
                        })
                        .collect();
                    Some(multipart(&boundary, parts, &file)?)
                }
                Some(Body::FormUrlEncoded { fields }) => Some(
                    fields
                        .iter()
                        .map(|(k, v)| format!("{}={}", form_encode(k), form_encode(v)))
                        .collect::<Vec<_>>()
                        .join("&"),
                ),
            };
            (Protocol::Http, method, headers, body)
        }
    };
    let name = match params.get("name").map(|n| n.trim()) {
        Some(n) if !n.is_empty() => n.to_string(),
        _ if !desc.trim().is_empty() => desc.trim().to_string(),
        _ => format!("{method} {url}"),
    };
    Ok(Request {
        name,
        method,
        url,
        headers,
        body,
        protocol,
        at: 0..0,
        pre,
        post,
        capture: vec![],
        proto,
    })
}

/// gRPC address `url` (`grpc://host/package.Service/Method`) with service `svc` in place of its
/// own, as `### @grpc-service` asks.
fn with_service(url: &str, svc: &str) -> String {
    let host_at = url.find("://").map_or(0, |i| i + 3);
    let Some(path_at) = url[host_at..].find('/').map(|i| host_at + i) else {
        return url.to_string();
    };
    match url[path_at..].rsplit_once('/') {
        Some((_, call)) if path_at + 1 < url.len() => format!("{}/{svc}/{call}", &url[..path_at]),
        _ => url.to_string(),
    }
}

enum Part {
    Text(String),
    File(String),
}

fn part(c: ferry_request::PartContent) -> Part {
    match c {
        ferry_request::PartContent::Text(t) => Part::Text(t),
        ferry_request::PartContent::File(p) => Part::File(p),
    }
}

/// A multipart body, with CRLF line ends.
fn multipart(
    boundary: &str,
    parts: Vec<(Vec<(String, String)>, Part)>,
    file: &dyn Fn(&str) -> Result<String, String>,
) -> Result<String, String> {
    let mut out = String::new();
    for (headers, content) in parts {
        out.push_str(&format!("--{boundary}\r\n"));
        for (k, v) in headers {
            out.push_str(&format!("{k}: {v}\r\n"));
        }
        out.push_str("\r\n");
        match content {
            Part::Text(t) => out.push_str(&t),
            Part::File(p) => out.push_str(file(&p)?.trim_end_matches(['\r', '\n'])),
        }
        out.push_str("\r\n");
    }
    out.push_str(&format!("--{boundary}--\r\n"));
    Ok(out)
}

fn form_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b' ' => out.push('+'),
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'*' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn kind_of_text(s: &str) -> Option<String> {
    let t = s.trim_start();
    if t.starts_with('{') || t.starts_with('[') {
        Some("application/json".into())
    } else if t.starts_with('<') {
        Some("application/xml".into())
    } else {
        None
    }
}

fn kind_of_file(p: &str) -> Option<String> {
    let ext = p.rsplit_once('.').map(|(_, x)| x.to_ascii_lowercase())?;
    Some(
        match ext.as_str() {
            "json" | "graphql" | "gql" => "application/json",
            "xml" => "application/xml",
            "html" | "htm" => "text/html",
            "txt" => "text/plain",
            "csv" => "text/csv",
            _ => return None,
        }
        .into(),
    )
}

fn rand_u64() -> u64 {
    let mut b = [0u8; 8];
    let _ = getrandom::fill(&mut b);
    u64::from_le_bytes(b)
}

/// The requests a selection `sel` (byte offsets in the file's text) touches, by their place in
/// `list`; with nothing selected (`sel` empty), the one the cursor is in.
pub fn picked(list: &[Request], sel: Range<usize>) -> Vec<usize> {
    let last = list.iter().map(|r| r.at.end).max().unwrap_or(0);
    let touched = |at: &Range<usize>| {
        if sel.is_empty() {
            // The cursor at the very end is in the last one.
            at.contains(&sel.start) || sel.start == last && at.end == last
        } else {
            at.start < sel.end && sel.start < at.end
        }
    };
    (0..list.len())
        .filter(|&n| !list[n].at.is_empty() && touched(&list[n].at))
        .collect()
}

/// Where each request of `text` is, to show which one runs: without the blank lines around it, and
/// the variables set above it.
pub fn places(list: &[Request], text: &str) -> Vec<Range<usize>> {
    let mut out: Vec<Range<usize>> = list
        .iter()
        .filter(|r| !r.at.is_empty())
        .map(|r| {
            let (mut start, end) = (r.at.start, r.at.end);
            for l in text[r.at.clone()].split_inclusive('\n') {
                if !l.trim().is_empty() && variable(l).is_none() {
                    start += l.len() - l.trim_start().len();
                    break;
                }
                start += l.len();
            }
            start..start + text[start..end].trim_end().len()
        })
        .filter(|r| !r.is_empty())
        .collect();
    out.sort_by_key(|r| (r.start, r.end));
    out.dedup();
    out
}

/// Whether file `name` may have requests, before its text is read (`format` says).
pub fn may_have_requests(name: &str) -> bool {
    let ext = name.rsplit_once('.').map(|(_, x)| x.to_ascii_lowercase());
    ext.is_some_and(|x| {
        matches!(
            x.as_str(),
            "http" | "rest" | "bru" | "har" | "curl" | "flow" | "json" | "yaml" | "yml"
        )
    })
}

/// Where the requests of file `name` start, for a button beside each, and the bytes that pick
/// it alone (`picked`). No other file is read, so one whose body or step is missing has its
/// place too. A `.http` request starts at its request line, not the comments above it.
pub fn starts(name: &str, text: &str) -> Result<Vec<(usize, Range<usize>)>, String> {
    let line = |at: Range<usize>| (at.start, at);
    match format(name, text) {
        None => Ok(vec![]),
        Some(Format::Http) => {
            let (shown, _) = without_variables(text)?;
            let got = request_collection_with_spans(&shown)
                .map_err(|e| format!("This file's requests can't be read: {e}"))?;
            Ok(got.into_iter().map(|(_, s)| line(s.line)).collect())
        }
        Some(Format::Flow) => {
            let mut at: Vec<_> = flow::read(text)?.steps.into_iter().map(|s| s.at).collect();
            at.sort_by_key(|r| r.start);
            Ok(at.into_iter().map(line).collect())
        }
        Some(f) => {
            let got = read(f, text, None)?;
            Ok(places(&got.list, text).into_iter().map(line).collect())
        }
    }
}

/// `s` with its `{{name}}`s filled in from `vars` (whose values may use others) and hello_api's
/// own: `{{$guid}}`, `{{$randomUUID}}`, `{{$timestamp}}`, `{{$isoTimestamp}}`, `{{$randomInt}}`,
/// `{{$randomFloat}}` and `{{$randomBoolean}}`. A name with no value is left as it is.
pub fn fill(s: &str, vars: &HashMap<String, String>) -> String {
    let mut s = s.to_string();
    // A few rounds, for values written with others; a value that names itself stops there.
    for _ in 0..4 {
        let next = fill_once(&s, vars);
        if next == s {
            break;
        }
        s = next;
    }
    s
}

fn fill_once(s: &str, vars: &HashMap<String, String>) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(open) = rest.find("{{") {
        out.push_str(&rest[..open]);
        let after = &rest[open + 2..];
        let Some(close) = after.find("}}") else {
            out.push_str(&rest[open..]);
            return out;
        };
        let key = after[..close].trim();
        match vars.get(key).cloned().or_else(|| dynamic(key)) {
            Some(v) => out.push_str(&v),
            None => out.push_str(&rest[open..open + 2 + close + 2]),
        }
        rest = &after[close + 2..];
    }
    out.push_str(rest);
    out
}

fn dynamic(key: &str) -> Option<String> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    Some(match key {
        "$guid" | "$randomUUID" | "$uuid" => {
            let mut b = [0u8; 16];
            let _ = getrandom::fill(&mut b);
            b[6] = (b[6] & 0x0f) | 0x40;
            b[8] = (b[8] & 0x3f) | 0x80;
            let h = hex::encode(b);
            format!(
                "{}-{}-{}-{}-{}",
                &h[..8],
                &h[8..12],
                &h[12..16],
                &h[16..20],
                &h[20..]
            )
        }
        "$timestamp" => now.as_secs().to_string(),
        "$isoTimestamp" => chrono::Utc::now()
            .format("%Y-%m-%dT%H:%M:%S%.3fZ")
            .to_string(),
        "$randomInt" => (rand_u64() % 1001).to_string(),
        "$randomFloat" => format!("{:.6}", (rand_u64() >> 11) as f64 / (1u64 << 53) as f64),
        "$randomBoolean" => (rand_u64() & 1 == 1).to_string(),
        _ => return None,
    })
}

/// The first `{{name}}` in `s` that has no value.
fn unfilled(s: &str) -> Option<&str> {
    let open = s.find("{{")?;
    let rest = &s[open + 2..];
    let close = rest.find("}}")?;
    Some(rest[..close].trim())
}

/// An answer.
#[derive(Debug, Clone)]
pub struct Response {
    pub status: u16,
    pub reason: String,
    pub headers: Vec<(String, String)>,
    /// Its body as text (bytes that aren't UTF-8 as �), up to 16 MB.
    pub body: String,
    /// The body's size in bytes, as read.
    pub size: usize,
    /// It was longer than what was kept.
    pub cut: bool,
    pub took: Duration,
}

impl Response {
    /// The body to show: JSON laid out, anything else as it came.
    pub fn shown_body(&self) -> String {
        let json = self.headers.iter().any(|(k, v)| {
            k.eq_ignore_ascii_case("content-type") && v.to_ascii_lowercase().contains("json")
        });
        if json
            && !self.cut
            && let Ok(v) = serde_json::from_str::<serde_json::Value>(&self.body)
            && let Ok(s) = serde_json::to_string_pretty(&v)
        {
            return s;
        }
        self.body.clone()
    }
}

/// The request `r` as it goes, its variables filled in from `vars`: method, URL, headers, body.
pub fn filled(r: &Request, vars: &HashMap<String, String>) -> Request {
    let mut r = r.clone();
    r.url = fill(&r.url, vars);
    r.headers = r
        .headers
        .iter()
        .map(|(k, v)| (fill(k, vars), fill(v, vars)))
        .collect();
    r.body = r.body.as_ref().map(|b| fill(b, vars));
    r
}

/// `r`, a script's version of `was`, with the parts the script left alone as `written`, which
/// `was` was filled in from.
fn as_written(r: &Request, was: &Request, written: &Request) -> Request {
    let mut r = r.clone();
    if r.url == was.url {
        r.url = written.url.clone();
    }
    if r.body == was.body {
        r.body = written.body.clone();
    }
    for h in &mut r.headers {
        if let Some(n) = was.headers.iter().position(|w| w == h) {
            *h = written.headers[n].clone();
        }
    }
    r
}

/// JetBrains' environment files: each holds environments by name, the private one's values
/// winning.
const JETBRAINS_ENV: [&str; 2] = ["http-client.private.env.json", "http-client.env.json"];

/// The environments beside a request file, by name: hello_api's (`NAME.env`, `NAME.env.json`)
/// and those in JetBrains' `http-client.env.json` (and its `.private` one).
pub fn environments(dir: &Path) -> Vec<String> {
    let mut names = vec![];
    let Ok(rd) = std::fs::read_dir(dir) else {
        return names;
    };
    for e in rd.flatten() {
        let file = e.file_name().to_string_lossy().to_string();
        if JETBRAINS_ENV.contains(&file.as_str()) {
            if let Some(o) = json_file(&e.path()).as_ref().and_then(|j| j.as_object()) {
                names.extend(o.keys().filter(|k| !k.starts_with('$')).cloned());
            }
        } else if let Some(stem) = file
            .strip_suffix(".env.json")
            .or_else(|| file.strip_suffix(".env"))
            && !stem.is_empty()
        {
            names.push(stem.to_string());
        }
    }
    names.sort();
    names.dedup();
    names
}

/// The variables of environment `name` beside a request file. With None, those of every
/// hello_api environment there, the first file by name having each (as hello_api does without
/// `-e`).
pub fn environment(dir: &Path, name: Option<&str>) -> HashMap<String, String> {
    let mut vars = HashMap::new();
    let Some(name) = name else {
        let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                let n = p.file_name().unwrap_or_default().to_string_lossy();
                (n.ends_with(".env") || n.ends_with(".env.json")) && !n.starts_with("http-client.")
            })
            .collect();
        files.sort();
        for f in files {
            env_file(&f, &mut vars);
        }
        return vars;
    };
    // `NAME.env` before `NAME.env.json`, as hello_api reads them; the first to have one wins.
    env_file(&dir.join(format!("{name}.env")), &mut vars);
    env_file(&dir.join(format!("{name}.env.json")), &mut vars);
    for file in JETBRAINS_ENV {
        if let Some(o) = json_file(&dir.join(file))
            .as_ref()
            .and_then(|j| j.get(name))
            .and_then(|j| j.as_object())
        {
            for (k, v) in o {
                vars.entry(k.clone()).or_insert_with(|| text_of(v));
            }
        }
    }
    vars
}

fn json_file(path: &Path) -> Option<serde_json::Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

fn text_of(v: &serde_json::Value) -> String {
    v.as_str().map_or_else(|| v.to_string(), str::to_string)
}

/// One of hello_api's environment files into `vars`, which keep the values they have: JSON with
/// `base_url` and a `param` object, or `param.NAME = value` lines (`NAME = value` too).
fn env_file(path: &Path, vars: &mut HashMap<String, String>) {
    let Ok(text) = std::fs::read_to_string(path) else {
        return;
    };
    if text.trim_start().starts_with('{') {
        let Ok(serde_json::Value::Object(o)) = serde_json::from_str(&text) else {
            return;
        };
        if let Some(v) = o.get("base_url").and_then(|v| v.as_str()) {
            vars.entry("base_url".into())
                .or_insert_with(|| v.to_string());
        }
        for (k, v) in o
            .get("param")
            .and_then(|p| p.as_object())
            .into_iter()
            .flatten()
        {
            vars.entry(k.clone()).or_insert_with(|| text_of(v));
        }
        return;
    }
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') || line.starts_with("//") {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            let k = k.trim();
            let k = k.strip_prefix("param.").unwrap_or(k);
            let v = v.trim().trim_matches('"').trim_matches('\'');
            if !k.is_empty() {
                vars.entry(k.to_string()).or_insert_with(|| v.to_string());
            }
        }
    }
}

/// One request run with its scripts.
#[derive(Debug, Clone)]
pub struct Sent {
    /// The request as it was sent: filled in, and as its pre-script changed it.
    pub request: Request,
    pub got: Result<Response, String>,
    /// What its scripts did, or why one failed (a pre-script failing, the request wasn't sent);
    /// None without one, or with one that isn't run here (`js_refusal`).
    pub pre: Option<Result<Ran, String>>,
    pub post: Option<Result<Ran, String>>,
    /// A flow step's variables taken from its answer, and those its answer hasn't.
    pub captured: Vec<(String, Option<String>)>,
}

/// Why JavaScript scripts (Postman's, Bruno's, `> {% … %}`) aren't run here, if they aren't:
/// requests are then sent without them. Looks for programs on the disk.
pub fn js_refusal() -> Option<String> {
    #[cfg(feature = "bun")]
    return bun::refusal();
    #[cfg(not(feature = "bun"))]
    Some("this Ferry was built without what runs them.".into())
}

/// Variables for one request only, set by its pre-script (`pm.variables`).
type Local = HashMap<String, String>;

/// What a run's requests are filled in from, and what their scripts keep for those after them.
/// Where a name is in several, the later here wins, as in Postman, Bruno and
/// JetBrains.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Vars {
    /// `pm.globals`.
    globals: HashMap<String, String>,
    /// The file's own (`@name = value`, a collection's variables): `pm.collectionVariables`.
    file: HashMap<String, String>,
    /// JetBrains' `client.global`, which its environment beats too.
    client: HashMap<String, String>,
    /// The environment's, and Lua's `env`: `pm.environment`.
    environment: HashMap<String, String>,
    /// Bruno's `bru.setVar`.
    runtime: HashMap<String, String>,
    /// `sandbox:kv`.
    kv: serde_json::Map<String, serde_json::Value>,
    /// Headers for every request after (`client.global.headers`).
    headers: Vec<(String, String)>,
    /// The environment's name; empty without one.
    env_name: String,
}

impl Vars {
    /// A file's variables, and those of the environment picked for it (`environment`).
    pub fn new(
        file: HashMap<String, String>,
        environment: HashMap<String, String>,
        env_name: Option<&str>,
    ) -> Vars {
        Vars {
            file,
            environment,
            env_name: env_name.unwrap_or_default().into(),
            ..Vars::default()
        }
    }

    /// Every variable, with the value that wins.
    pub fn all(&self) -> HashMap<String, String> {
        let mut all = self.globals.clone();
        for more in [&self.file, &self.client, &self.environment, &self.runtime] {
            all.extend(more.iter().map(|(k, v)| (k.clone(), v.clone())));
        }
        all
    }

    /// Sets a variable so that this value wins.
    fn set(&mut self, name: &str, value: &str) {
        self.runtime.remove(name);
        self.environment.insert(name.into(), value.into());
    }
}

/// Runs a pre-script on `r`, filled in (`raw` as it's written): what it did, the request as it
/// changed it, and its request's own variables; what it keeps goes into `vars`. None when it
/// can't be run here.
#[cfg_attr(not(feature = "bun"), allow(unused_variables))]
fn before(
    script: &Script,
    raw: &Request,
    r: &Request,
    vars: &mut Vars,
) -> Option<Result<(Ran, Request, Local), String>> {
    Some(match script {
        Script::Lua(code) => {
            let got = lua::pre(code, r, &vars.all());
            got.map(|(ran, r)| {
                keep(&ran, vars);
                (ran, r, Local::new())
            })
        }
        #[cfg(feature = "bun")]
        Script::Js(js) if js_refusal().is_none() => bun::pre(js, raw, r, vars),
        Script::Js(_) => return None,
        Script::Unread(e) => Err(format!("Its pre-script wasn't run: {e}")),
    })
}

/// Runs a post-script on `r`'s answer; what it keeps goes into `vars`. None when it can't be run
/// here.
#[cfg_attr(not(feature = "bun"), allow(unused_variables))]
fn after(
    script: &Script,
    r: &Request,
    resp: &Response,
    vars: &mut Vars,
    local: &Local,
) -> Option<Result<Ran, String>> {
    Some(match script {
        Script::Lua(code) => {
            let got = lua::post(code, r, resp, &vars.all());
            got.inspect(|ran| keep(ran, vars))
        }
        #[cfg(feature = "bun")]
        Script::Js(js) if js_refusal().is_none() => bun::post(js, r, resp, vars, local),
        Script::Js(_) => return None,
        Script::Unread(e) => Err(format!("Its post-script wasn't run: {e}")),
    })
}

/// Keeps what a Lua script set.
fn keep(ran: &Ran, vars: &mut Vars) {
    for (name, value) in &ran.set {
        vars.set(name, value);
    }
}

/// Runs request `r`: fills it in from `vars`, runs its pre-script, sends it and runs its
/// post-script on the answer, blocking. The variables the scripts set go into `vars`, for the
/// requests after it. A pre-script that fails stops the request.
pub fn run(r: &Request, vars: &mut Vars) -> Sent {
    let mut written = r.clone();
    for (name, value) in &vars.headers {
        if !r.headers.iter().any(|(n, _)| n.eq_ignore_ascii_case(name)) {
            written.headers.push((name.clone(), value.clone()));
        }
    }
    let mut request = filled(&written, &vars.all());
    let mut local = Local::new();
    let mut pre = None;
    match r.pre.as_ref().and_then(|s| before(s, r, &request, vars)) {
        Some(Ok((ran, changed, own))) => {
            local = own;
            // What it set fills in the parts it left alone, a value it replaced too.
            let mut all = vars.all();
            all.extend(local.clone());
            request = filled(&as_written(&changed, &request, &written), &all);
            pre = Some(Ok(ran));
        }
        Some(Err(e)) => {
            return Sent {
                request,
                got: Err(e.clone()),
                pre: Some(Err(e)),
                post: None,
                captured: vec![],
            };
        }
        None => {}
    }
    let got = send(&request);
    let post = match (&r.post, &got) {
        (Some(s), Ok(resp)) => after(s, &request, resp, vars, &local),
        _ => None,
    };
    let mut captured = vec![];
    if let Ok(resp) = &got {
        for (var, c) in &r.capture {
            let v = c.of(resp);
            if let Some(v) = &v {
                vars.set(var, v);
            }
            captured.push((var.clone(), v));
        }
    }
    Sent {
        request,
        got,
        pre,
        post,
        captured,
    }
}

/// Sends request `r` (after `filled`), blocking until it's answered. Redirects are followed.
pub fn send(r: &Request) -> Result<Response, String> {
    if let Some(name) = [r.url.as_str()]
        .into_iter()
        .chain(r.headers.iter().map(|(_, v)| v.as_str()))
        .chain(r.body.as_deref())
        .find_map(unfilled)
    {
        return Err(format!(
            "{{{{{name}}}}} has no value. Set it in the file (@{name} = …) and run again."
        ));
    }
    if r.protocol == Protocol::Grpc {
        #[cfg(feature = "grpc")]
        return grpc::send(r, TIMEOUT);
        #[cfg(not(feature = "grpc"))]
        return Err("This Ferry was built without gRPC, so it can't send gRPC requests.".into());
    }
    let url = if r.url.contains("://") {
        r.url.clone()
    } else {
        format!("http://{}", r.url)
    };
    let agent: ureq::Agent = crate::servers::web::config()
        .timeout_global(Some(TIMEOUT))
        .timeout_connect(Some(Duration::from_secs(10)))
        .build()
        .into();
    let mut req = ureq::http::Request::builder()
        .method(r.method.as_str())
        .uri(&url);
    for (k, v) in &r.headers {
        req = req.header(k.as_str(), v.as_str());
    }
    let req = req
        .body(r.body.clone().unwrap_or_default().into_bytes())
        .map_err(|e| format!("This request can't be sent: {e}"))?;
    let host = url
        .split("://")
        .nth(1)
        .unwrap_or(&url)
        .split('/')
        .next()
        .unwrap_or("");
    let began = Instant::now();
    let res = agent.run(req).map_err(|e| {
        crate::servers::web::insecure(&e, host).unwrap_or_else(|| match &e {
            ureq::Error::Timeout(_) => format!("{host} didn't answer in {} s.", TIMEOUT.as_secs()),
            ureq::Error::HostNotFound => {
                format!("There's no computer called {host}. Check the address.")
            }
            ureq::Error::ConnectionFailed | ureq::Error::Io(_) => {
                format!("Can't reach {host}: {e}")
            }
            _ => format!("The request failed: {e}"),
        })
    })?;
    let status = res.status();
    let headers = res
        .headers()
        .iter()
        .map(|(k, v)| {
            (
                k.to_string(),
                String::from_utf8_lossy(v.as_bytes()).into_owned(),
            )
        })
        .collect();
    let mut bytes = vec![];
    std::io::Read::read_to_end(
        &mut std::io::Read::take(res.into_body().into_reader(), BODY_MAX + 1),
        &mut bytes,
    )
    .map_err(|e| format!("The answer stopped coming: {e}"))?;
    let cut = bytes.len() as u64 > BODY_MAX;
    let kept = &bytes[..bytes.len().min(BODY_MAX as usize)];
    Ok(Response {
        status: status.as_u16(),
        reason: status.canonical_reason().unwrap_or("").to_string(),
        headers,
        body: String::from_utf8_lossy(kept).into_owned(),
        size: kept.len(),
        cut,
        took: began.elapsed(),
    })
}

#[cfg(all(test, feature = "bun"))]
mod bun_tests;
#[cfg(test)]
mod tests;
