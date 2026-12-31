//! A request's JavaScript and TypeScript scripts (feature `js`): Postman's, Bruno's, `> {% … %}`
//! and `> x.ts`, run in this program by QuickJS (rquickjs), TypeScript's types taken out by oxc
//! (`typescript.rs`). `js.js` is what runs them: hello_api's `pm`, `test`, `expect`, `res`, `req`
//! and `bru`, and JetBrains' `client`.
//!
//! `js/web.js` runs first: what a script has of a browser (fetch, URL, crypto.subtle, Intl…),
//! of Node (Buffer, `node:crypto`, `node:zlib`…) and of Bun (`Bun.CryptoHasher`, `bun:sqlite`…).
//!
//! Request files come from anywhere. QuickJS has no files, programs, network or environment of
//! its own; a script gets only the functions here: its requests are sent by Ferry (`send_for`),
//! each among its logs, the files it imports are read by Ferry from the request file's folder
//! alone (`imports.rs`), and its SQLite databases are in memory, refused other files. It's
//! stopped after 10 seconds, its requests not counted, or when it holds 512 MB. Each runs on a
//! thread of its own, with a runtime of its own that goes with it.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rquickjs::context::EvalOptions;
use rquickjs::loader::{ImportAttributes, Loader, Resolver};
use rquickjs::module::Declared;
use rquickjs::{CatchResultExt, Context, Ctx, Error, Exception, Function, Module, Object, Runtime};
use serde::Deserialize;
use serde_json::{Value, json};

mod intl;
mod subtle;

use super::lua::Code;
use super::typescript;
use super::{Local, Protocol, Ran, Request, Response, Vars, filled, imports, send};

const TIME: Duration = Duration::from_secs(10);
/// The most memory a script may hold, in QuickJS and in its database.
const MEMORY: usize = 512 << 20;
/// Its first database's pages (`sandbox:sqlite`), the longest text or blob in one, and how many
/// more it may open (`bun:sqlite`), each a quarter of the first's size.
const PAGES: u32 = (256 << 20) / 4096;
const DATABASES: usize = 4;
const LENGTH: i32 = 32 << 20;
/// The most requests a script may send, and random bytes it may ask for at once.
const SENDS: usize = 20;
const RANDOM: usize = 1 << 16;
/// The files a script may import, and those that are TypeScript.
const ENDINGS: [&str; 7] = [".js", ".ts", ".mjs", ".mts", ".cjs", ".cts", ".json"];
const TYPED: [&str; 3] = [".ts", ".mts", ".cts"];
/// The most a script may unzip at once.
const UNZIPPED: u64 = 64 << 20;
/// The stack of a script's thread, and how much of it QuickJS may take.
const STACK: usize = 32 << 20;
const JS_STACK: usize = 8 << 20;
const RUNNER: &str = include_str!("js.js");
const WEB: &str = include_str!("js/web.js");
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
    /// Its databases, by the number the script knows them by: 0 is `sandbox:sqlite`'s.
    dbs: HashMap<u32, rusqlite::Connection>,
    collators: intl::Collators,
    began: Instant,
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
                dbs: HashMap::new(),
                collators: intl::Collators::new(),
                began: Instant::now(),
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
        let mut o = EvalOptions::default();
        o.filename = Some("ferry:web".into());
        o.global = true;
        ctx.eval_with_options::<(), _>(WEB, o).map_err(failed)?;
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
                move |id: u32, text: String, params: String, rows: bool| {
                    let mut s = state.borrow_mut();
                    let got = database(&mut s.dbs, id, &end)
                        .map_err(|e| e.to_string())
                        .and_then(|db| sql(db, &text, &params, rows));
                    got.unwrap_or_else(|e| json!({ "error": e })).to_string()
                },
            )?,
        )?;
        let state = self.state.clone();
        f.set(
            "clock",
            Function::new(ctx.clone(), move || {
                state.borrow().began.elapsed().as_secs_f64()
            })?,
        )?;
        let state = self.state.clone();
        f.set(
            "intl",
            Function::new(ctx.clone(), move |op: String, a: String| {
                let a: Value = serde_json::from_str(&a).unwrap_or_default();
                let mut s = state.borrow_mut();
                answered(intl::ask(&op, &a, &mut s.collators))
            })?,
        )?;
        f.set(
            "subtle",
            Function::new(ctx.clone(), |op: String, a: String| {
                let a: Value = serde_json::from_str(&a).unwrap_or_default();
                answered(subtle::ask(&op, &a))
            })?,
        )?;
        f.set(
            "url",
            Function::new(ctx.clone(), |op: String, a: String| {
                let a: Value = serde_json::from_str(&a).unwrap_or_default();
                answered(url(&op, &a))
            })?,
        )?;
        f.set(
            "zlib",
            Function::new(ctx.clone(), |op: String, a: String| {
                let a: Value = serde_json::from_str(&a).unwrap_or_default();
                answered(zipped(&op, &a))
            })?,
        )?;
        let state = self.state.clone();
        f.set(
            "file",
            Function::new(ctx.clone(), move |from: String, name: String| {
                let mut s = state.borrow_mut();
                match required(&mut s, &from, &name) {
                    Ok((module, code, json)) => {
                        json!({"module": module, "code": code, "json": json})
                    }
                    Err(e) => json!({ "error": e }),
                }
                .to_string()
            })?,
        )?;
        f.set("script", Function::new(ctx.clone(), evaluated)?)?;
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
        let known: Object = ctx.globals().get("__modules")?;
        if known.contains_key(name)? {
            return Ok(name.into());
        }
        if name.starts_with("sandbox:") {
            return Err(Exception::throw_message(
                ctx,
                &format!("Ferry has no {name}."),
            ));
        }
        let bare = name.strip_prefix("node:").unwrap_or(name);
        if name.starts_with("node:") || name.starts_with("bun:") || NO_MODULES.contains(&bare) {
            return Err(Exception::throw_message(
                ctx,
                &format!("Ferry has no {name}: a script gets no files, programs or network."),
            ));
        }
        if !(name.starts_with("./") || name.starts_with("../")) {
            return Err(Exception::throw_message(
                ctx,
                &format!(
                    "A script can't import {name}: only files in the request file's folder \
                     (./name), Ferry's sandbox: modules, and Node's and Bun's that Ferry has."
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
        let all: Object = ctx.globals().get("__modules")?;
        if all.contains_key(name)? {
            let keys: Vec<String> = ctx.eval(format!(
                "Object.getOwnPropertyNames(globalThis.__modules[{}])",
                json!(name)
            ))?;
            let mut source = format!(
                "const m = globalThis.__modules[{0}];\n\
                 export default Object.prototype.hasOwnProperty.call(m, \"default\") ? m.default : m;\n",
                json!(name)
            );
            for key in keys.iter().filter(|k| exported(k)) {
                source += &format!("export const {key} = m[{}];\n", json!(key));
            }
            return Module::declare(ctx.clone(), name, source);
        }
        let mut s = self.0.borrow_mut();
        let Some(code) = s.sources.get(name).cloned() else {
            return Err(Error::new_loading(name));
        };
        if name.ends_with(".json") {
            // Read here first, as JSON is all it may be.
            let line = match serde_json::from_str::<Value>(&code) {
                Ok(_) => None,
                Err(e) => Some(e.line()),
            };
            if let Some(line) = line {
                s.wrong = Some((name.strip_prefix(FILE).map(String::from), line));
                return Err(Exception::throw_syntax(ctx, "it isn't JSON."));
            }
            drop(s);
            return Module::declare(ctx.clone(), name, format!("export default {code};"));
        }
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

/// A script's database `id`, made the first time it's asked for: in memory, refused other
/// files, held to its size and stopped with the script.
fn database<'a>(
    dbs: &'a mut HashMap<u32, rusqlite::Connection>,
    id: u32,
    end: &Arc<Mutex<Instant>>,
) -> Result<&'a mut rusqlite::Connection, String> {
    use rusqlite::hooks::{AuthAction, Authorization};
    use rusqlite::limits::Limit;
    if !dbs.contains_key(&id) {
        if dbs.len() >= DATABASES {
            return Err(format!("A script can open {DATABASES} databases, no more."));
        }
        let made = || -> rusqlite::Result<rusqlite::Connection> {
            let mut c = rusqlite::Connection::open_in_memory()?;
            c.set_limit(Limit::SQLITE_LIMIT_ATTACHED, 0)?;
            c.set_limit(Limit::SQLITE_LIMIT_LENGTH, LENGTH)?;
            c.pragma_update(
                None,
                "max_page_count",
                if id == 0 { PAGES } else { PAGES / 4 },
            )?;
            // ATTACH and VACUUM INTO would open or write a file.
            c.authorizer(Some(|a: rusqlite::hooks::AuthContext<'_>| match a.action {
                AuthAction::Attach { .. } | AuthAction::Detach { .. } => Authorization::Deny,
                _ => Authorization::Allow,
            }))?;
            let end = end.clone();
            c.progress_handler(10_000, Some(move || Instant::now() >= *held(&end)))?;
            Ok(c)
        };
        dbs.insert(id, made().map_err(|e| e.to_string())?);
    }
    Ok(dbs.get_mut(&id).expect("made above"))
}

/// Runs `text` with `params` (JSON: a list, or an object by name): its rows and their columns,
/// or how many it changed.
fn sql(db: &rusqlite::Connection, text: &str, params: &str, rows: bool) -> Result<Value, String> {
    use base64::Engine;
    use rusqlite::types::{Value as Sql, ValueRef};
    let b64 = base64::engine::general_purpose::STANDARD;
    let value = |v: Value| match v {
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
    };
    let params: Value = serde_json::from_str(params).map_err(|e| e.to_string())?;
    let mut st = db.prepare(text).map_err(|e| e.to_string())?;
    match params {
        Value::Object(named) => {
            for (k, v) in named {
                if let Some(i) = st.parameter_index(&k).map_err(|e| e.to_string())? {
                    st.raw_bind_parameter(i, value(v)?)
                        .map_err(|e| e.to_string())?;
                }
            }
        }
        Value::Array(list) => {
            for (i, v) in list.into_iter().enumerate() {
                st.raw_bind_parameter(i + 1, value(v)?)
                    .map_err(|e| e.to_string())?;
            }
        }
        _ => {}
    }
    let width = st.column_count();
    let columns: Vec<String> = st.column_names().map(String::from).collect();
    let mut got = st.raw_query();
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
    Ok(json!({
        "value": all,
        "columns": columns,
        "changes": db.changes(),
        "lastInsertRowid": db.last_insert_rowid(),
    }))
}

/// Runs `code` as a classic script named `name`: its value (`require`'s CommonJS wrapper).
fn evaluated<'js>(
    ctx: Ctx<'js>,
    code: String,
    name: String,
) -> rquickjs::Result<rquickjs::Value<'js>> {
    let mut o = EvalOptions::default();
    o.filename = Some(name);
    o.global = true;
    ctx.eval_with_options(code, o)
}

/// Node's modules a script gets none of: they're files, programs, the network or the computer.
const NO_MODULES: [&str; 26] = [
    "fs",
    "fs/promises",
    "child_process",
    "net",
    "http",
    "https",
    "http2",
    "dgram",
    "dns",
    "os",
    "tls",
    "cluster",
    "worker_threads",
    "vm",
    "v8",
    "inspector",
    "module",
    "repl",
    "readline",
    "tty",
    "perf_hooks",
    "async_hooks",
    "stream",
    "wasi",
    "constants",
    "trace_events",
];

/// Whether `key` can be a module's export by its name.
fn exported(key: &str) -> bool {
    const RESERVED: [&str; 40] = [
        "await",
        "break",
        "case",
        "catch",
        "class",
        "const",
        "continue",
        "debugger",
        "default",
        "delete",
        "do",
        "else",
        "enum",
        "export",
        "extends",
        "false",
        "finally",
        "for",
        "function",
        "if",
        "import",
        "in",
        "instanceof",
        "new",
        "null",
        "return",
        "super",
        "switch",
        "this",
        "throw",
        "true",
        "try",
        "typeof",
        "var",
        "void",
        "while",
        "with",
        "yield",
        "let",
        "static",
    ];
    let mut chars = key.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_' || c == '$')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
        && !RESERVED.contains(&key)
        && !["prototype", "length", "name", "caller", "arguments"].contains(&key)
}

/// What one of Ferry's answers is to the script: {value} or {error}.
fn answered(got: Result<Value, String>) -> String {
    match got {
        Ok(v) => json!({ "value": v }),
        Err(e) => json!({ "error": e }),
    }
    .to_string()
}

/// A URL read, or one of its parts set, as browsers do: its parts.
fn url(op: &str, a: &Value) -> Result<Value, String> {
    use url::{Url, quirks};
    let text = |k: &str| a.get(k).and_then(Value::as_str);
    let invalid = |s: &str| format!("Invalid URL: {s}");
    let input = text("input").or(text("href")).unwrap_or("");
    let mut u = match text("base") {
        Some(base) => {
            let base = Url::parse(base).map_err(|_| invalid(base))?;
            base.join(input).map_err(|_| invalid(input))?
        }
        None => Url::parse(input).map_err(|_| invalid(input))?,
    };
    if op == "set" {
        let v = text("value").unwrap_or("");
        // A part that can't be set is left as it was, as browsers do.
        match text("part").unwrap_or("") {
            "href" => quirks::set_href(&mut u, v).map_err(|_| invalid(v))?,
            "protocol" => {
                let _ = quirks::set_protocol(&mut u, v);
            }
            "username" => {
                let _ = quirks::set_username(&mut u, v);
            }
            "password" => {
                let _ = quirks::set_password(&mut u, v);
            }
            "host" => {
                let _ = quirks::set_host(&mut u, v);
            }
            "hostname" => {
                let _ = quirks::set_hostname(&mut u, v);
            }
            "port" => {
                let _ = quirks::set_port(&mut u, v);
            }
            "pathname" => quirks::set_pathname(&mut u, v),
            "search" => quirks::set_search(&mut u, v),
            "hash" => quirks::set_hash(&mut u, v),
            p => return Err(format!("A URL has no {p}.")),
        }
    }
    Ok(json!({
        "href": quirks::href(&u), "origin": quirks::origin(&u), "protocol": quirks::protocol(&u),
        "username": quirks::username(&u), "password": quirks::password(&u), "host": quirks::host(&u),
        "hostname": quirks::hostname(&u), "port": quirks::port(&u), "pathname": quirks::pathname(&u),
        "search": quirks::search(&u), "hash": quirks::hash(&u),
    }))
}

/// Bytes (hex) gzipped, deflated, or back: no more than `UNZIPPED` comes out.
fn zipped(op: &str, a: &Value) -> Result<Value, String> {
    use flate2::Compression;
    use std::io::{Read, Write};
    let data = hex::decode(a.get("data").and_then(Value::as_str).unwrap_or(""))
        .map_err(|e| e.to_string())?;
    let level = a
        .get("level")
        .and_then(Value::as_i64)
        .filter(|l| (0..=9).contains(l))
        .map_or(Compression::default(), |l| Compression::new(l as u32));
    let mut out = vec![];
    let read = |r: &mut dyn Read, out: &mut Vec<u8>| -> Result<(), String> {
        r.take(UNZIPPED + 1)
            .read_to_end(out)
            .map_err(|e| format!("incorrect header check: {e}"))?;
        if out.len() as u64 > UNZIPPED {
            return Err(format!("It unzips to over {} MB.", UNZIPPED >> 20));
        }
        Ok(())
    };
    match op {
        "gzip" => {
            let mut e = flate2::write::GzEncoder::new(vec![], level);
            e.write_all(&data).map_err(|e| e.to_string())?;
            out = e.finish().map_err(|e| e.to_string())?;
        }
        "deflate" => {
            let mut e = flate2::write::ZlibEncoder::new(vec![], level);
            e.write_all(&data).map_err(|e| e.to_string())?;
            out = e.finish().map_err(|e| e.to_string())?;
        }
        "deflateRaw" => {
            let mut e = flate2::write::DeflateEncoder::new(vec![], level);
            e.write_all(&data).map_err(|e| e.to_string())?;
            out = e.finish().map_err(|e| e.to_string())?;
        }
        "gunzip" => read(&mut flate2::read::MultiGzDecoder::new(&data[..]), &mut out)?,
        "inflate" => read(&mut flate2::read::ZlibDecoder::new(&data[..]), &mut out)?,
        "inflateRaw" => read(&mut flate2::read::DeflateDecoder::new(&data[..]), &mut out)?,
        "unzip" if data.starts_with(&[0x1f, 0x8b]) => {
            read(&mut flate2::read::MultiGzDecoder::new(&data[..]), &mut out)?
        }
        "unzip" => read(&mut flate2::read::ZlibDecoder::new(&data[..]), &mut out)?,
        _ => return Err(format!("zlib has no {op}.")),
    }
    Ok(json!(hex::encode(out)))
}

/// What `require(name)` in module `from` ("" for the script) reads: its module's name, its
/// JavaScript, and whether it's JSON.
fn required(s: &mut State, from: &str, name: &str) -> Result<(String, String, bool), String> {
    s.files += 1;
    if s.files > imports::FILES {
        return Err(format!(
            "A script can import {} files, no more.",
            imports::FILES
        ));
    }
    let from = from.strip_prefix(FILE).unwrap_or(&s.js.name).to_string();
    let (file, code) = imports::read(s.js.dir.as_deref(), imports::folder(&from), name, &ENDINGS)?;
    let module = format!("{FILE}{file}");
    if file.ends_with(".json") {
        serde_json::from_str::<Value>(&code).map_err(|e| format!("{file} isn't JSON: {e}"))?;
        return Ok((module, code, true));
    }
    let code = if TYPED.iter().any(|e| file.ends_with(e)) {
        match typescript::made(&code) {
            Ok(m) => {
                let code = m.code.clone();
                s.made.insert(module.clone(), m);
                code
            }
            Err(e) => {
                if let Some(line) = e.line {
                    s.wrong = Some((Some(file.clone()), line));
                }
                return Err(e.message);
            }
        }
    } else {
        code
    };
    Ok((module, code, false))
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
