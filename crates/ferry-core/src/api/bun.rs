//! A request's JavaScript and TypeScript scripts (feature `bun`): Postman's, Bruno's, `> {% … %}`
//! and `> x.ts`, run by the Bun installed on this computer, which Ferry neither carries nor links
//! in. `bun.js` is what it runs: hello_api's `pm`, `test`, `expect`, `res`, `req` and `bru`.
//!
//! Bun lets a script do all its user can, and request files come from anywhere, so it runs only
//! where the system can keep it from files, programs and the network (`platform::confined`), with
//! none of Ferry's environment. It has `bun:ffi`, so it can call the system itself: what keeps it
//! in is the system's confinement alone, never something taken out of its JavaScript. A script that
//! sends a request (`pm.sendRequest`, `fetch`) asks Ferry to, over the pipe; each is among its
//! logs. It's stopped after 10 seconds, those requests not counted, or when it holds 512 MB: Bun
//! has no limit on memory to set, so Ferry watches it.
//! Scripts it imports (`./sign.js`) are read by Ferry, from the request file's folder alone
//! (`imports.rs`).

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::json;

use super::lua::Code;
use super::{Local, Protocol, Ran, Request, Response, Vars, filled, imports, send};
use crate::{code::tools, platform};

const TIME: Duration = Duration::from_secs(10);
/// The most a script may write: a request's body, its logs and variables.
const OUT_MAX: u64 = 64 << 20;
/// The most requests a script may send.
const SENDS: usize = 20;
/// The most memory a script may hold, and how often that's looked at.
const MEMORY: u64 = 512 << 20;
const LOOK: Duration = Duration::from_millis(25);
/// The files a script may import.
const ENDINGS: [&str; 4] = [".js", ".ts", ".mjs", ".mts"];
const MARK: &str = "\u{1}ferry ";
const RUNNER: &str = include_str!("bun.js");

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
    line: Option<usize>,
    /// The imported file it was in, if it was in one.
    file: Option<String>,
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

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Told {
    Send(Asked),
    /// A script's `import … from "path"`; `from` is the file it's in, empty for the script.
    Read {
        from: String,
        path: String,
    },
    Done(Box<Done>),
}

fn program() -> Result<PathBuf, String> {
    let found = tools::find("bun")
        .ok_or("Install Bun (https://bun.sh) and run again: Ferry runs them with it.")?;
    // What's confined is the program itself, not a link to it.
    std::fs::canonicalize(&found).map_err(|e| format!("Can't open {}: {e}", found.display()))
}

/// What Bun has to manage confined before any script is run: TypeScript, a Worker, dates and
/// numbers in words.
const TRY: &str = r#"
const zone: string = Intl.DateTimeFormat().resolvedOptions().timeZone;
const w = new Worker(URL.createObjectURL(new Blob(["postMessage(1)"])));
w.onmessage = () => { if (zone && (1234.5).toLocaleString("en")) console.log("works"); w.terminate(); };
w.onerror = (e) => { console.error(e.message); process.exit(1); };
"#;

/// Why JavaScript scripts can't be run here, if they can't. Looks for programs on the disk, and
/// tries once whether the system lets Bun work confined (some Linuxes let no one but root, and
/// another macOS or Bun may need what it isn't let); where it doesn't, again a minute later.
pub fn refusal() -> Option<String> {
    type Tried = (PathBuf, Instant, Result<(), String>);
    static TRIED: Mutex<Option<Tried>> = Mutex::new(None);
    let tried = || {
        let bun = program()?;
        let run = platform::confined(&bun)?;
        // Held while it's tried, so several asking at once try it once.
        let mut last = TRIED.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((of, when, got)) = &*last
            && *of == bun
            && (got.is_ok() || when.elapsed() < Duration::from_secs(60))
        {
            return got.clone();
        }
        let got = works(run).map_err(|why| {
            format!("The system didn't let Bun work without your files and the network: {why}")
        });
        *last = Some((bun, Instant::now(), got.clone()));
        got
    };
    tried().err()
}

/// Whether Bun, as `run` starts it, runs `TRY`.
fn works(mut run: Command) -> Result<(), String> {
    let mut program = run
        .args(["--no-install", "--no-env-file", "-e", TRY])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let pipes = (program.stdout.take(), program.stderr.take());
    let child = Child::watched(program);
    let (Some(mut from), Some(mut errs)) = pipes else {
        return Err("it didn't start".into());
    };
    let (said, says) = mpsc::channel();
    std::thread::spawn(move || {
        let (mut out, mut err) = (String::new(), String::new());
        let _ = from.read_to_string(&mut out);
        let _ = errs.read_to_string(&mut err);
        let _ = said.send((out, err));
    });
    let got = says.recv_timeout(TIME);
    drop(child);
    match got {
        Ok((out, _)) if out.trim() == "works" => Ok(()),
        Ok((_, err)) => Err(err
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("it ended at once")
            .to_string()),
        Err(_) => Err(format!("it did nothing for {} seconds", TIME.as_secs())),
    }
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

fn asked(r: &Request) -> serde_json::Value {
    json!({"url": r.url, "method": r.method, "headers": r.headers, "body": r.body})
}

fn answer(r: &Response) -> serde_json::Value {
    json!({
        "status": r.status,
        "reason": r.reason,
        "ok": (200..300).contains(&r.status),
        "headers": r.headers,
        "body": r.body,
        "response_time_ms": r.took.as_millis() as u64,
    })
}

/// Bun, stopped when this goes, or when it holds too much memory.
struct Child {
    /// None once it has been stopped and waited for: its number may be another's then.
    program: Arc<Mutex<Option<std::process::Child>>>,
    full: Arc<AtomicBool>,
}

fn held(
    program: &Mutex<Option<std::process::Child>>,
) -> MutexGuard<'_, Option<std::process::Child>> {
    program.lock().unwrap_or_else(|e| e.into_inner())
}

impl Child {
    fn watched(program: std::process::Child) -> Child {
        let child = Child {
            program: Arc::new(Mutex::new(Some(program))),
            full: Arc::default(),
        };
        let (program, full) = (child.program.clone(), child.full.clone());
        std::thread::spawn(move || {
            loop {
                if let Some(p) = held(&program).as_mut() {
                    if platform::memory_of(p.id()) > MEMORY {
                        full.store(true, Ordering::Relaxed);
                        let _ = p.kill();
                        return;
                    }
                } else {
                    return;
                }
                std::thread::sleep(LOOK);
            }
        });
        child
    }
}

impl Drop for Child {
    fn drop(&mut self) {
        if let Some(mut p) = held(&self.program).take() {
            let _ = p.kill();
            let _ = p.wait();
        }
    }
}

fn run(
    js: &Code,
    raw: Option<&Request>,
    r: &Request,
    resp: Option<&Response>,
    vars: &Vars,
    local: &Local,
) -> Result<Done, String> {
    let name = &js.name;
    let not_run = |e: String| format!("The {name} wasn't run: {e}");
    let bun = program().map_err(not_run)?;
    let mut program = platform::confined(&bun)
        .map_err(not_run)?
        .args(["--no-install", "--no-env-file", "-e", RUNNER])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| not_run(format!("Bun didn't start: {e}")))?;
    let pipes = (
        program.stdin.take(),
        program.stdout.take(),
        program.stderr.take(),
    );
    let child = Child::watched(program);
    let (Some(mut to), Some(from), Some(mut errs)) = pipes else {
        return Err(not_run("Bun didn't start.".into()));
    };
    // Written on a thread of its own: a Bun that doesn't read mustn't hold Ferry up.
    let (say, says) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        for line in says {
            if to
                .write_all(line.as_bytes())
                .and_then(|_| to.write_all(b"\n"))
                .and_then(|_| to.flush())
                .is_err()
            {
                return;
            }
        }
    });
    let (heard, hear) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        let mut from = BufReader::new(from.take(OUT_MAX));
        let mut line = vec![];
        while matches!(from.read_until(b'\n', &mut line), Ok(n) if n > 0) {
            let text = String::from_utf8_lossy(&line);
            if heard.send(text.trim_end().to_string()).is_err() {
                return;
            }
            line.clear();
        }
    });
    let err = std::thread::spawn(move || {
        let mut start = vec![];
        let _ = errs.by_ref().take(64 << 10).read_to_end(&mut start);
        let _ = std::io::copy(&mut errs, &mut std::io::sink());
        String::from_utf8_lossy(&start).into_owned()
    });
    let given = json!({
        "code": js.code,
        "name": r.name,
        "request": asked(r),
        "raw": raw.map(asked),
        "response": resp.map(answer),
        "vars": vars,
        "local": local,
    });
    let _ = say.send(given.to_string());

    let mut end = Instant::now() + TIME;
    // What it wrote itself (process.stdout), and the requests it sent.
    let mut wrote = vec![];
    let mut sends = 0;
    let mut files = 0;
    let mut done = loop {
        let line = match hear.recv_timeout(end.saturating_duration_since(Instant::now())) {
            Ok(line) => line,
            Err(RecvTimeoutError::Timeout) => {
                return Err(format!(
                    "The {name} ran for {} seconds and was stopped.",
                    TIME.as_secs()
                ));
            }
            Err(RecvTimeoutError::Disconnected) => {
                // It ended, or wrote more than is read: then it's still going.
                let full = child.full.load(Ordering::Relaxed);
                drop(child);
                if full {
                    return Err(format!(
                        "The {name} held over {} MB of memory and was stopped.",
                        MEMORY >> 20
                    ));
                }
                let err = err.join().unwrap_or_default();
                let why = err
                    .lines()
                    .map(str::trim)
                    .find(|l| !l.is_empty())
                    .unwrap_or("it ended early, or wrote over 64 MB.");
                return Err(format!("The {name} failed: {why}"));
            }
        };
        let Some(told) = line.strip_prefix(MARK) else {
            if !line.is_empty() {
                wrote.push(line);
            }
            continue;
        };
        match serde_json::from_str(told) {
            Ok(Told::Done(done)) => break *done,
            Ok(Told::Read { from, path }) => {
                files += 1;
                let got = if files > imports::FILES {
                    Err(format!(
                        "A script can import {} files, no more.",
                        imports::FILES
                    ))
                } else {
                    let from = if from.is_empty() { &js.name } else { &from };
                    imports::read(js.dir.as_deref(), imports::folder(from), &path, &ENDINGS)
                };
                let got = match got {
                    Ok((name, code)) => json!({ "name": name, "code": code }),
                    Err(e) => json!({ "error": e }),
                };
                let _ = say.send(got.to_string());
            }
            Ok(Told::Send(asked)) => {
                let began = Instant::now();
                sends += 1;
                let what = format!("{} {}", asked.method, asked.url);
                let got = if sends > SENDS {
                    Err(format!("A script can send {SENDS} requests, no more."))
                } else {
                    send_for(asked, &vars.all())
                };
                wrote.push(match &got {
                    Ok(r) => format!("sent {what}: {}", r.status),
                    Err(e) => format!("sent {what}: {e}"),
                });
                let got = got.map_or_else(|e| json!({ "error": e }), |r| answer(&r));
                let _ = say.send(got.to_string());
                end += began.elapsed();
            }
            Err(e) => {
                return Err(format!(
                    "The {name} failed: Bun's answer can't be read: {e}"
                ));
            }
        }
    };
    if let Some(e) = done.error {
        let words = e.message.lines().next().unwrap_or_default().trim();
        return Err(match e.line {
            Some(n) if e.file.is_some() => {
                let file = e.file.unwrap_or_default();
                format!("The {name} failed in {file}, line {n}: {words}")
            }
            Some(n) if js.line > 0 => {
                format!("The {name} failed on line {}: {words}", js.line + n - 1)
            }
            _ => format!("The {name} failed: {words}"),
        });
    }
    wrote.append(&mut done.logs);
    done.logs = wrote;
    Ok(done)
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
