//! A request's JavaScript and TypeScript scripts (feature `js`): Postman's, Bruno's, `> {% … %}`
//! and `> x.ts`, run in this program by QuickJS (rquickjs), TypeScript's types taken out by oxc
//! (`typescript.rs`). `js.js` is what runs them: hello_api's `pm`, `test`, `expect`, `res`, `req`
//! and `bru`, and JetBrains' `client`.
//!
//! Request files come from anywhere. QuickJS has no files, programs, network or environment of
//! its own; a script gets only the functions here: its requests are sent by Ferry (`send_for`),
//! each among its logs, the files it imports are read by Ferry from the request file's folder
//! alone (`imports.rs`), and its SQLite database is in memory, refused other files. It's stopped
//! after 10 seconds, its requests not counted, or when it holds 512 MB. Each runs on a thread of
//! its own, with a runtime of its own that goes with it.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rquickjs::loader::{ImportAttributes, Loader, Resolver};
use rquickjs::module::Declared;
use rquickjs::{CatchResultExt, Context, Ctx, Error, Exception, Function, Module, Object, Runtime};
use serde::Deserialize;
use serde_json::{Value, json};

use super::lua::Code;
use super::typescript;
use super::{Local, Protocol, Ran, Request, Response, Vars, filled, imports, send};

const TIME: Duration = Duration::from_secs(10);
/// The most memory a script may hold, in QuickJS and in its database.
const MEMORY: usize = 512 << 20;
/// Its database's pages, and the longest text or blob in it.
const PAGES: u32 = (256 << 20) / 4096;
const LENGTH: i32 = 32 << 20;
/// The most requests a script may send, and random bytes it may ask for at once.
const SENDS: usize = 20;
const RANDOM: usize = 1 << 16;
/// The files a script may import, and those that are TypeScript.
const ENDINGS: [&str; 4] = [".js", ".ts", ".mjs", ".mts"];
const TYPED: [&str; 2] = [".ts", ".mts"];
/// The stack of a script's thread, and how much of it QuickJS may take.
const STACK: usize = 32 << 20;
const JS_STACK: usize = 8 << 20;
const RUNNER: &str = include_str!("js.js");
const SCRIPT: &str = "ferry:script";
const FILE: &str = "ferry:file/";

type Pairs = Vec<(String, String)>;

#[derive(Deserialize)]
struct Asked {
    method: String,
    url: String,
    headers: Pairs,
    body: Option<String>,
}

#[derive(Deserialize)]
struct Failed {
    message: String,
    name: String,
    stack: String,
}

#[derive(Deserialize)]
struct Done {
    logs: Vec<String>,
    failures: Vec<String>,
    request: Asked,
    set: Pairs,
    unset: Vec<String>,
    local: Local,
    vars: Vars,
    error: Option<Failed>,
}

/// Why JavaScript scripts can't be run here: never, as Ferry runs them itself.
pub fn refusal() -> Option<String> {
    None
}

/// Runs a script before request `r` (filled in, `raw` as it's written): what it did, `r` as it
/// changed it, and its variables for this request only.
pub fn pre(
    js: &Code,
    raw: &Request,
    r: &Request,
    vars: &mut Vars,
) -> Result<(Ran, Request, Local), String> {
    let done = run(js, Some(raw), r, None, vars, &Local::new())?;
    *vars = done.vars;
    let mut r = r.clone();
    r.url = done.request.url;
    r.method = done.request.method.to_uppercase();
    r.headers = done.request.headers;
    r.body = done.request.body;
    let ran = Ran {
        logs: done.logs,
        set: done.set,
        unset: done.unset,
        failures: done.failures,
    };
    Ok((ran, r, done.local))
}

/// Runs a script after request `r` got answer `resp`.
pub fn post(
    js: &Code,
    r: &Request,
    resp: &Response,
    vars: &mut Vars,
    local: &Local,
) -> Result<Ran, String> {
    let done = run(js, None, r, Some(resp), vars, local)?;
    *vars = done.vars;
    Ok(Ran {
        logs: done.logs,
        set: done.set,
        unset: done.unset,
        failures: done.failures,
    })
}

fn asked(r: &Request) -> Value {
    json!({"url": r.url, "method": r.method, "headers": r.headers, "body": r.body})
}

fn answer(r: &Response) -> Value {
    json!({
        "status": r.status,
        "reason": r.reason,
        "ok": (200..300).contains(&r.status),
        "headers": r.headers,
        "body": r.body,
        "response_time_ms": r.took.as_millis() as u64,
    })
}

fn run(
    js: &Code,
    raw: Option<&Request>,
    r: &Request,
    resp: Option<&Response>,
    vars: &Vars,
    local: &Local,
) -> Result<Done, String> {
    let given = json!({
        "code": js.code,
        "name": r.name,
        "request": asked(r),
        "raw": raw.map(asked),
        "response": resp.map(answer),
        "vars": vars,
        "local": local,
    })
    .to_string();
    let (js, all) = (js.clone(), vars.all());
    let name = js.name.clone();
    // A thread of its own, for a stack that QuickJS and oxc have room on.
    std::thread::Builder::new()
        .name("ferry-script".into())
        .stack_size(STACK)
        .spawn(move || Job::new(js, all).run(given))
        .map_err(|e| format!("The {name} wasn't run: {e}"))?
        .join()
        .unwrap_or_else(|_| Err(format!("The {name} failed: Ferry's runner stopped.")))
}

/// Where a script failed: the file it imported ("lib/a.ts"), None for the script itself, and the
/// line as it's written.
type Place = (Option<String>, usize);

/// What a script's runtime and its functions share.
struct State {
    js: Code,
    vars: HashMap<String, String>,
    /// The script, once the runner has it; the files it imports, read, by their module's name.
    sources: HashMap<String, String>,
    /// Files made from TypeScript, by module name, for their lines as written.
    made: HashMap<String, typescript::Made>,
    files: usize,
    sends: usize,
    /// A file that couldn't be made into JavaScript: where.
    wrong: Option<Place>,
    db: Option<rusqlite::Connection>,
}

struct Job {
    state: Rc<RefCell<State>>,
    /// When the script is stopped; later by the time its requests take.
    end: Arc<Mutex<Instant>>,
    stopped: Arc<AtomicBool>,
}

fn held<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Job {
    fn new(js: Code, vars: HashMap<String, String>) -> Job {
        Job {
            state: Rc::new(RefCell::new(State {
                js,
                vars,
                sources: HashMap::new(),
                made: HashMap::new(),
                files: 0,
                sends: 0,
                wrong: None,
                db: None,
            })),
            end: Arc::new(Mutex::new(Instant::now() + TIME)),
            stopped: Arc::default(),
        }
    }

    fn name(&self) -> String {
        self.state.borrow().js.name.clone()
    }

    fn run(self, given: String) -> Result<Done, String> {
        let name = self.name();
        let not_run = |e: Error| format!("The {name} wasn't run: {e}");
        let rt = Runtime::new().map_err(not_run)?;
        rt.set_memory_limit(MEMORY);
        rt.set_max_stack_size(JS_STACK);
        let (end, stopped) = (self.end.clone(), self.stopped.clone());
        rt.set_interrupt_handler(Some(Box::new(move || {
            let over = Instant::now() >= *held(&end);
            if over {
                stopped.store(true, Ordering::Relaxed);
            }
            over
        })));
        rt.set_loader(Resolve(self.state.clone()), Load(self.state.clone()));
        let ctx = Context::full(&rt).map_err(not_run)?;
        let ran = ctx.with(|ctx| self.drive(&ctx, given));
        let out = match ran {
            Ok(out) => out,
            Err(e) => return Err(self.said(&e, "")),
        };
        let mut done: Done = serde_json::from_str(&out)
            .map_err(|e| format!("The {name} failed: its answer can't be read: {e}"))?;
        if let Some(e) = done.error.take() {
            return Err(self.said(&format!("{}: {}", e.name, e.message), &e.stack));
        }
        Ok(done)
    }

    /// Runs the runner and what it waits for, timers too: its `__done`, or why it failed and
    /// where (its stack).
    fn drive(&self, ctx: &Ctx<'_>, given: String) -> Result<String, String> {
        let failed = |e: Error| -> String {
            match rquickjs::CaughtError::from_error(ctx, e) {
                rquickjs::CaughtError::Exception(x) => {
                    format!(
                        "{}\n{}",
                        x.message().unwrap_or_default(),
                        x.stack().unwrap_or_default()
                    )
                }
                other => other.to_string(),
            }
        };
        self.install(ctx).map_err(failed)?;
        ctx.globals().set("__given", given).map_err(failed)?;
        let done = Module::evaluate(ctx.clone(), "ferry:runner", RUNNER).map_err(failed)?;
        loop {
            match done.finish::<()>() {
                Ok(()) => break,
                Err(Error::WouldBlock) => {
                    let timers: Object = ctx.globals().get("__timers").map_err(failed)?;
                    let next: f64 = timers
                        .get::<_, Function>("next")
                        .and_then(|f| f.call(()))
                        .map_err(failed)?;
                    if next < 0. {
                        return Err("it waited for something that never came.".into());
                    }
                    let wait = Duration::from_secs_f64(next / 1000.);
                    let left = held(&self.end).saturating_duration_since(Instant::now());
                    if wait >= left {
                        std::thread::sleep(left);
                        self.stopped.store(true, Ordering::Relaxed);
                        return Err("interrupted".into());
                    }
                    std::thread::sleep(wait);
                    timers
                        .get::<_, Function>("fire")
                        .and_then(|f| f.call::<_, ()>(()))
                        .catch(ctx)
                        .map_err(|e| e.to_string())?;
                }
                Err(e) => return Err(failed(e)),
            }
        }
        ctx.globals().get("__done").map_err(failed)
    }

    /// The words of a script's failure: `what` it said, and where, from `stack`.
    fn said(&self, what: &str, stack: &str) -> String {
        let name = self.name();
        if self.stopped.load(Ordering::Relaxed) {
            return format!(
                "The {name} ran for {} seconds and was stopped.",
                TIME.as_secs()
            );
        }
        let (first, rest) = what.split_once('\n').unwrap_or((what, ""));
        let stack = if stack.is_empty() { rest } else { stack };
        if first.contains("out of memory") {
            return format!(
                "The {name} held over {} MB of memory and was stopped.",
                MEMORY >> 20
            );
        }
        let words = first.trim().trim_start_matches(": ");
        // A plain Error's name says nothing the message doesn't.
        let words = words.strip_prefix("Error: ").unwrap_or(words);
        let s = self.state.borrow();
        let at = s.wrong.clone().or_else(|| where_in(stack, &s.made));
        match at {
            Some((Some(file), n)) => format!("The {name} failed in {file}, line {n}: {words}"),
            Some((None, n)) if s.js.line > 0 => {
                format!("The {name} failed on line {}: {words}", s.js.line + n - 1)
            }
            _ => format!("The {name} failed: {words}"),
        }
    }

    /// `__ferry`: all the runner, and so a script, can ask of Ferry.
    fn install(&self, ctx: &Ctx<'_>) -> rquickjs::Result<()> {
        let f = Object::new(ctx.clone())?;
        let state = self.state.clone();
        f.set(
            "define",
            Function::new(ctx.clone(), move |code: String| {
                state.borrow_mut().sources.insert(SCRIPT.into(), code);
            })?,
        )?;
        let (state, end) = (self.state.clone(), self.end.clone());
        f.set(
            "send",
            Function::new(ctx.clone(), move |asked: String| {
                let began = Instant::now();
                let got = {
                    let mut s = state.borrow_mut();
                    s.sends += 1;
                    match serde_json::from_str::<Asked>(&asked) {
                        _ if s.sends > SENDS => {
                            Err(format!("A script can send {SENDS} requests, no more."))
                        }
                        Ok(asked) => Ok((asked, s.vars.clone())),
                        Err(e) => Err(e.to_string()),
                    }
                };
                let got = got.and_then(|(asked, vars)| send_for(asked, &vars));
                *held(&end) += began.elapsed();
                got.map_or_else(|e| json!({ "error": e }), |r| answer(&r))
                    .to_string()
            })?,
        )?;
        f.set(
            "digest",
            Function::new(
                ctx.clone(),
                |ctx: Ctx<'_>, alg: String, key: Option<String>, data: String| {
                    let hex = |s: &str| hex::decode(s).map_err(|e| e.to_string());
                    let got = hex(&data).and_then(|data| {
                        let key = key.as_deref().map(hex).transpose()?;
                        digest(&alg, key.as_deref(), &data)
                    });
                    got.map(hex::encode)
                        .map_err(|e| Exception::throw_message(&ctx, &e))
                },
            )?,
        )?;
        f.set(
            "random",
            Function::new(ctx.clone(), |n: usize| {
                let mut b = vec![0; n.min(RANDOM)];
                let _ = getrandom::fill(&mut b);
                hex::encode(b)
            })?,
        )?;
        let (state, end) = (self.state.clone(), self.end.clone());
        f.set(
            "sql",
            Function::new(
                ctx.clone(),
                move |text: String, params: String, rows: bool| {
                    let mut s = state.borrow_mut();
                    let got = database(&mut s.db, &end)
                        .map_err(|e| e.to_string())
                        .and_then(|db| sql(db, &text, &params, rows));
                    match got {
                        Ok(v) => json!({ "value": v }),
                        Err(e) => json!({ "error": e }),
                    }
                    .to_string()
                },
            )?,
        )?;
        ctx.globals().set("__ferry", f)
    }
}

/// Where in a script, or a file it imports, `stack` says it failed: its first place of theirs.
fn where_in(stack: &str, made: &HashMap<String, typescript::Made>) -> Option<Place> {
    stack.lines().find_map(|frame| {
        let at = frame.find(SCRIPT).or_else(|| frame.find(FILE))?;
        let place = frame[at..].trim_end_matches(')');
        let mut parts = place.rsplitn(3, ':');
        let (_col, line, module) = (parts.next()?, parts.next()?, parts.next()?);
        let line: usize = line.parse().ok()?;
        let line = match made.get(module) {
            Some(m) => m.line(line)?,
            None => line,
        };
        Some((module.strip_prefix(FILE).map(String::from), line))
    })
}

struct Resolve(Rc<RefCell<State>>);

impl Resolver for Resolve {
    fn resolve<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        base: &str,
        name: &str,
        _: Option<ImportAttributes<'js>>,
    ) -> rquickjs::Result<String> {
        if name == SCRIPT {
            return Ok(name.into());
        }
        if name.starts_with("sandbox:") {
            let known: Object = ctx.globals().get("__modules")?;
            if !known.contains_key(name)? {
                return Err(Exception::throw_message(
                    ctx,
                    &format!("Ferry has no {name}."),
                ));
            }
            return Ok(name.into());
        }
        if !(name.starts_with("./") || name.starts_with("../")) {
            return Err(Exception::throw_message(
                ctx,
                &format!(
                    "A script can't import {name}: only files in the request file's folder \
                     (./name), and Ferry's sandbox: modules."
                ),
            ));
        }
        let mut s = self.0.borrow_mut();
        s.files += 1;
        if s.files > imports::FILES {
            let e = format!("A script can import {} files, no more.", imports::FILES);
            return Err(Exception::throw_message(ctx, &e));
        }
        let from = base.strip_prefix(FILE).unwrap_or(&s.js.name).to_string();
        let got = imports::read(s.js.dir.as_deref(), imports::folder(&from), name, &ENDINGS);
        match got {
            Ok((file, code)) => {
                let module = format!("{FILE}{file}");
                s.sources.insert(module.clone(), code);
                Ok(module)
            }
            Err(e) => Err(Exception::throw_message(ctx, &e)),
        }
    }
}

struct Load(Rc<RefCell<State>>);

impl Loader for Load {
    fn load<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        name: &str,
        _: Option<ImportAttributes<'js>>,
    ) -> rquickjs::Result<Module<'js, Declared>> {
        if name.starts_with("sandbox:") {
            let all: Object = ctx.globals().get("__modules")?;
            let it: Object = all.get(name)?;
            let mut source = format!("const m = globalThis.__modules[{name:?}];\n");
            for key in it.keys::<String>() {
                let key = key?;
                source += &format!("export const {key} = m[{key:?}];\n");
            }
            return Module::declare(ctx.clone(), name, source);
        }
        let mut s = self.0.borrow_mut();
        let Some(code) = s.sources.get(name).cloned() else {
            return Err(Error::new_loading(name));
        };
        // The script is TypeScript, and so are the .ts files it imports.
        let code = if name == SCRIPT || TYPED.iter().any(|e| name.ends_with(e)) {
            match typescript::made(&code) {
                Ok(m) => {
                    let code = m.code.clone();
                    s.made.insert(name.into(), m);
                    code
                }
                Err(e) => {
                    if let Some(line) = e.line {
                        s.wrong = Some((name.strip_prefix(FILE).map(String::from), line));
                    }
                    return Err(Exception::throw_syntax(ctx, &e.message));
                }
            }
        } else {
            code
        };
        drop(s);
        Module::declare(ctx.clone(), name, code)
    }
}

/// Sends a script's own request, as Ferry sends the file's.
fn send_for(asked: Asked, vars: &HashMap<String, String>) -> Result<Response, String> {
    let r = Request {
        name: String::new(),
        method: asked.method,
        url: asked.url,
        headers: asked.headers,
        body: asked.body,
        protocol: Protocol::Http,
        at: 0..0,
        pre: None,
        post: None,
        capture: vec![],
        proto: None,
    };
    send(&filled(&r, vars))
}

/// A hash of some bytes.
type Hash = fn(&[u8]) -> Vec<u8>;

/// `data`'s digest by `alg` ("sha256", "sha3-512"), keyed with `key` as an HMAC.
fn digest(alg: &str, key: Option<&[u8]>, data: &[u8]) -> Result<Vec<u8>, String> {
    use sha2::Digest;
    fn of<D: Digest>(data: &[u8]) -> Vec<u8> {
        D::digest(data).to_vec()
    }
    // Each hash, and its block's size, for HMAC.
    let (hash, block): (Hash, usize) = match alg {
        "md5" => (|d| md5::compute(d).0.to_vec(), 64),
        "sha1" => (of::<sha1::Sha1>, 64),
        "sha224" => (of::<sha2::Sha224>, 64),
        "sha256" => (of::<sha2::Sha256>, 64),
        "sha384" => (of::<sha2::Sha384>, 128),
        "sha512" => (of::<sha2::Sha512>, 128),
        "sha3-224" => (of::<sha3::Sha3_224>, 144),
        "sha3-256" => (of::<sha3::Sha3_256>, 136),
        "sha3-384" => (of::<sha3::Sha3_384>, 104),
        "sha3-512" => (of::<sha3::Sha3_512>, 72),
        _ => return Err(format!("Ferry has no {alg} hash.")),
    };
    let Some(key) = key else {
        return Ok(hash(data));
    };
    // RFC 2104.
    let mut k = if key.len() > block {
        hash(key)
    } else {
        key.to_vec()
    };
    k.resize(block, 0);
    let pad = |p: u8| k.iter().map(|b| b ^ p).collect::<Vec<_>>();
    let inner = hash(&[pad(0x36), data.to_vec()].concat());
    Ok(hash(&[pad(0x5c), inner].concat()))
}

/// The script's database, made the first time it's asked for: in memory, refused other files,
/// held to its size and stopped with the script.
fn database<'a>(
    db: &'a mut Option<rusqlite::Connection>,
    end: &Arc<Mutex<Instant>>,
) -> rusqlite::Result<&'a mut rusqlite::Connection> {
    use rusqlite::hooks::{AuthAction, Authorization};
    use rusqlite::limits::Limit;
    if db.is_none() {
        let mut c = rusqlite::Connection::open_in_memory()?;
        c.set_limit(Limit::SQLITE_LIMIT_ATTACHED, 0)?;
        c.set_limit(Limit::SQLITE_LIMIT_LENGTH, LENGTH)?;
        c.pragma_update(None, "max_page_count", PAGES)?;
        // ATTACH and VACUUM INTO would open or write a file.
        c.authorizer(Some(|a: rusqlite::hooks::AuthContext<'_>| match a.action {
            AuthAction::Attach { .. } | AuthAction::Detach { .. } => Authorization::Deny,
            _ => Authorization::Allow,
        }))?;
        let end = end.clone();
        c.progress_handler(10_000, Some(move || Instant::now() >= *held(&end)))?;
        *db = Some(c);
    }
    Ok(db.as_mut().expect("made above"))
}

/// Runs `text` with `params` (JSON): its rows, or how many it changed.
fn sql(db: &rusqlite::Connection, text: &str, params: &str, rows: bool) -> Result<Value, String> {
    use base64::Engine;
    use rusqlite::types::{Value as Sql, ValueRef};
    let b64 = base64::engine::general_purpose::STANDARD;
    let params: Vec<Value> = serde_json::from_str(params).map_err(|e| e.to_string())?;
    let params = params
        .into_iter()
        .map(|v| match v {
            Value::Null => Ok(Sql::Null),
            Value::Bool(b) => Ok(Sql::Integer(b as i64)),
            Value::Number(n) => Ok(n
                .as_i64()
                .map_or_else(|| Sql::Real(n.as_f64().unwrap_or(0.)), Sql::Integer)),
            Value::String(s) => Ok(Sql::Text(s)),
            Value::Object(o) => match o.get("blob").and_then(Value::as_str) {
                Some(b) => b64.decode(b).map(Sql::Blob).map_err(|e| e.to_string()),
                None => Ok(Sql::Text(Value::Object(o).to_string())),
            },
            other => Ok(Sql::Text(other.to_string())),
        })
        .collect::<Result<Vec<_>, String>>()?;
    let mut st = db.prepare(text).map_err(|e| e.to_string())?;
    let width = st.column_count();
    let mut got = st
        .query(rusqlite::params_from_iter(params))
        .map_err(|e| e.to_string())?;
    let mut all = vec![];
    while let Some(row) = got.next().map_err(|e| e.to_string())? {
        if !rows {
            continue;
        }
        let mut one = Vec::with_capacity(width);
        for i in 0..width {
            one.push(match row.get_ref(i).map_err(|e| e.to_string())? {
                ValueRef::Null => Value::Null,
                ValueRef::Integer(n) => json!(n),
                ValueRef::Real(f) => json!(f),
                ValueRef::Text(t) => json!(String::from_utf8_lossy(t)),
                ValueRef::Blob(b) => json!(b64.encode(b)),
            });
        }
        all.push(Value::Array(one));
    }
    drop(got);
    drop(st);
    Ok(if rows {
        Value::Array(all)
    } else {
        json!(db.changes())
    })
}

#[cfg(test)]
mod tests {
    use super::digest;

    #[test]
    fn digests_as_described() {
        let hex = |alg: &str, key: Option<&str>, data: &str| {
            hex::encode(digest(alg, key.map(str::as_bytes), data.as_bytes()).unwrap())
        };
        let fox = "The quick brown fox jumps over the lazy dog";
        // RFC 4231's and Wikipedia's known answers.
        assert_eq!(
            hex("sha256", Some("key"), fox),
            "f7bc83f430538424b13298e6aa6fb143ef4d59a14946175997479dbc2d1a3cd8"
        );
        assert_eq!(
            hex("md5", Some("key"), fox),
            "80070713463e7749b90c2dc24911e275"
        );
        assert_eq!(
            hex("sha1", Some("key"), fox),
            "de7c9b85b8b78aa6bc8a7a36f70a90701c9db4d9"
        );
        assert_eq!(hex("md5", None, ""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(
            hex("sha3-256", None, ""),
            "a7ffc6f8bf1ed76651c14756a061d662f580ff4de43b49fa82d80a4b80f8434a"
        );
        let long = "k".repeat(200);
        assert_eq!(hex("sha512", Some(&long), fox).len(), 128);
        assert!(digest("sha0", None, b"").is_err());
    }
}
