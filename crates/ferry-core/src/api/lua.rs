//! A `.http` file's Lua scripts, run as hello_api runs them: `< { … }` before its request and
//! `> { … }` after it (or `< x.lua`, `> x.lua` beside the file). Each runs in a Lua of its own,
//! with Lua's string, table, math and utf8 libraries and these:
//!
//! - `req`: the request as filled in, `{url, method, headers, body}` (header names in small
//!   letters). A pre-script that returns a table with any of those changes the request.
//! - `env.get(name)`, `env.set(name, value)`: the file's variables, those set kept for the
//!   requests after it in the run.
//! - `json.encode(v)`, `json.decode(text)`; `print(…)`, its lines shown with the answer.
//! - After the request: `response` `{status, ok, body, headers, response_time_ms, json()}`, and
//!   hello_api's assertions (`expect(x).toBe(y)`, `test(name, fn)`, `results()`), its
//!   `assert_framework.lua` (`ferry_request::LUA_ASSERTIONS`).
//! - `require("./sign")`, `require("lib.sign")`: a `.lua` file in the request file's folder, which
//!   Ferry reads (`imports.rs`). It runs once for a script, and gives what the file returns.
//!
//! A script stops after 10 seconds or 256 MB of memory. It gets no other files, no programs and
//! no network: `require` is Ferry's own, without Lua's `package` library.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mlua::chunk::ChunkMode;
use mlua::{HookTriggers, Lua, LuaOptions, StdLib, Table, Value, VmState};

use super::{Request, Response, imports};

use ferry_request::LUA_ASSERTIONS as FRAMEWORK;
const MEMORY: usize = 256 << 20;
const TIME: Duration = Duration::from_secs(10);

/// A script of a request, before or after it.
#[derive(Debug, Clone, PartialEq)]
pub enum Script {
    /// Lua, which Ferry runs.
    Lua(Code),
    /// JavaScript or TypeScript, which QuickJS runs (`js.rs`), with the `js` feature (`js_refusal`).
    Js(Code),
    /// A script file that couldn't be read: why.
    Unread(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Code {
    /// What its errors call it ("pre-script", "check.lua").
    pub name: String,
    pub code: String,
    /// The file's line it starts on, for its errors; 0 when it isn't known (a collection's).
    pub line: usize,
    /// The request file's folder on the computer, which it may import scripts from.
    pub dir: Option<PathBuf>,
}

/// What a script did.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Ran {
    /// Its `print` lines.
    pub logs: Vec<String>,
    /// The variables it set with `env.set`, in order.
    pub set: Vec<(String, String)>,
    /// Those it took away (JavaScript's `unset`).
    pub unset: Vec<String>,
    /// A post-script's failed assertions; none when all passed.
    pub failures: Vec<String>,
}

type Shared<T> = Arc<Mutex<T>>;

/// A file `require` read.
#[derive(Clone)]
struct Module {
    /// From the request file's folder: "lib/sign.lua".
    name: String,
    /// What Lua's errors call it, as they cut a long name.
    label: String,
    running: bool,
}

/// `name` as Lua's errors show it whole: they keep 59 bytes.
fn label(name: &str, n: usize) -> String {
    if name.len() < 60 {
        return name.into();
    }
    let mut at = name.len() - 40;
    while !name.is_char_boundary(at) {
        at += 1;
    }
    format!("{n}…{}", &name[at..])
}

/// Where the running `require` was called: the chunk's label and line.
fn caller(lua: &Lua) -> Option<(String, usize)> {
    (1..100)
        .map_while(|level| {
            lua.inspect_stack(level, |d| {
                let chunk = d.source().source?.strip_prefix('=')?.to_string();
                Some((chunk, d.current_line()?))
            })
        })
        .flatten()
        .next()
}

/// The table of what each file `require` ran returned, by its name.
const LOADED: &str = "ferry.loaded";

/// `require(path)`. A path that starts with `./` or `../` is from the folder of the file it's in,
/// any other ("lib.sign", "lib/sign") from the request file's, as Lua's own is from one place.
fn require(
    lua: &Lua,
    script: &Code,
    modules: &Shared<Vec<Module>>,
    path: &str,
) -> mlua::Result<Value> {
    let known = || modules.lock().unwrap_or_else(|e| e.into_inner());
    let at = caller(lua);
    let fail = |e: String| {
        mlua::Error::runtime(match &at {
            Some((label, line)) => format!("{label}:{line}: {e}"),
            None => e,
        })
    };
    let near = path.starts_with("./") || path.starts_with("../");
    let from = match &at {
        _ if !near => String::new(),
        Some((label, _)) => known()
            .iter()
            .find(|m| m.label == *label)
            .map_or_else(|| script.name.clone(), |m| m.name.clone()),
        None => script.name.clone(),
    };
    let file = if near || path.contains('/') || path.ends_with(".lua") {
        path.to_string()
    } else {
        path.replace('.', "/")
    };
    let (dir, folder) = (script.dir.as_deref(), imports::folder(&from));
    let (name, code) = imports::read(dir, folder, &file, &[".lua"]).map_err(&fail)?;
    let loaded: Table = lua.named_registry_value(LOADED)?;
    let was: Value = loaded.raw_get(name.as_str())?;
    if !was.is_nil() {
        return Ok(was);
    }
    let n = {
        let mut known = known();
        if known.iter().any(|m| m.name == name && m.running) {
            return Err(fail(format!(
                "{name} requires itself, or a file that does."
            )));
        }
        if known.len() >= imports::FILES {
            let most = imports::FILES;
            return Err(fail(format!("A script can require {most} files, no more.")));
        }
        let n = known.len();
        known.push(Module {
            label: label(&name, n),
            name: name.clone(),
            running: true,
        });
        n
    };
    let chunk = format!("={}", known()[n].label);
    let got = lua
        .load(code)
        .set_name(chunk)
        .set_mode(ChunkMode::Text)
        .eval::<Value>();
    known()[n].running = false;
    let got = match got? {
        Value::Nil => Value::Boolean(true),
        v => v,
    };
    loaded.raw_set(name, &got)?;
    Ok(got)
}

/// A Lua with the libraries scripts get, `print`, `json`, `env` and `require`, stopped at `TIME`.
fn state(
    script: &Code,
    modules: &Shared<Vec<Module>>,
    vars: &HashMap<String, String>,
    logs: &Shared<Vec<String>>,
    set: &Shared<Vec<(String, String)>>,
) -> mlua::Result<Lua> {
    let libs = StdLib::STRING | StdLib::TABLE | StdLib::MATH | StdLib::UTF8;
    let lua = Lua::new_with(libs, LuaOptions::default())?;
    lua.set_memory_limit(MEMORY)?;
    let end = Instant::now() + TIME;
    lua.set_hook(
        HookTriggers::new().every_nth_instruction(10_000),
        move |_, _| {
            if Instant::now() > end {
                Err(mlua::Error::runtime(
                    "It ran for 10 seconds and was stopped.",
                ))
            } else {
                Ok(VmState::Continue)
            }
        },
    )?;
    crate::scripts::without_files(&lua)?;
    let g = lua.globals();
    let out = logs.clone();
    g.set(
        "print",
        lua.create_function(move |lua, args: mlua::Variadic<Value>| {
            let tostring: mlua::Function = lua.globals().get("tostring")?;
            let mut words = vec![];
            for a in args {
                words.push(tostring.call::<String>(a)?);
            }
            out.lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(words.join("\t"));
            Ok(())
        })?,
    )?;
    let json = lua.create_table()?;
    json.set(
        "encode",
        lua.create_function(|_, v: Value| {
            from_lua(&v, 0)
                .map(|j| j.to_string())
                .map_err(mlua::Error::runtime)
        })?,
    )?;
    json.set(
        "decode",
        lua.create_function(|lua, text: mlua::LuaString| decode(lua, &text.as_bytes()))?,
    )?;
    g.set("json", json)?;
    let env = lua.create_table()?;
    let (known, sets) = (vars.clone(), set.clone());
    env.set(
        "get",
        lua.create_function(move |_, name: String| {
            let set = sets.lock().unwrap_or_else(|e| e.into_inner());
            Ok(set
                .iter()
                .rev()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| v.clone())
                .or_else(|| known.get(&name).cloned()))
        })?,
    )?;
    let sets = set.clone();
    env.set(
        "set",
        lua.create_function(move |_, (name, v): (String, Value)| {
            let v = match v {
                Value::String(s) => s.to_string_lossy(),
                Value::Nil => String::new(),
                other => match from_lua(&other, 0).map_err(mlua::Error::runtime)? {
                    serde_json::Value::String(s) => s,
                    j => j.to_string(),
                },
            };
            sets.lock()
                .unwrap_or_else(|e| e.into_inner())
                .push((name, v));
            Ok(())
        })?,
    )?;
    g.set("env", env)?;
    lua.set_named_registry_value(LOADED, lua.create_table()?)?;
    let (script, modules) = (script.clone(), modules.clone());
    g.set(
        "require",
        lua.create_function(move |lua, path: String| require(lua, &script, &modules, &path))?,
    )?;
    Ok(lua)
}

fn decode(lua: &Lua, text: &[u8]) -> mlua::Result<Value> {
    let j: serde_json::Value = serde_json::from_slice(text)
        .map_err(|e| mlua::Error::runtime(format!("json.decode: {e}")))?;
    to_lua(lua, &j)
}

fn to_lua(lua: &Lua, j: &serde_json::Value) -> mlua::Result<Value> {
    use serde_json::Value as J;
    Ok(match j {
        J::Null => Value::Nil,
        J::Bool(b) => Value::Boolean(*b),
        J::Number(n) => match n.as_i64() {
            Some(i) => Value::Integer(i),
            None => Value::Number(n.as_f64().unwrap_or(0.0)),
        },
        J::String(s) => Value::String(lua.create_string(s)?),
        J::Array(a) => {
            let t = lua.create_table_with_capacity(a.len(), 0)?;
            for (n, v) in a.iter().enumerate() {
                t.raw_set(n + 1, to_lua(lua, v)?)?;
            }
            Value::Table(t)
        }
        J::Object(o) => {
            let t = lua.create_table_with_capacity(0, o.len())?;
            for (k, v) in o {
                t.raw_set(k.as_str(), to_lua(lua, v)?)?;
            }
            Value::Table(t)
        }
    })
}

/// A Lua value as JSON: a table numbered 1 to n is an array, any other an object.
fn from_lua(v: &Value, depth: usize) -> Result<serde_json::Value, String> {
    use serde_json::Value as J;
    if depth > 100 {
        return Err("json.encode: the table is nested too deeply (or holds itself).".into());
    }
    Ok(match v {
        Value::Nil => J::Null,
        Value::Boolean(b) => J::Bool(*b),
        Value::Integer(i) => J::from(*i),
        Value::Number(n) => serde_json::Number::from_f64(*n).map_or(J::Null, J::Number),
        Value::String(s) => J::String(s.to_string_lossy()),
        Value::Table(t) => {
            let len = t.raw_len();
            let pairs: Vec<(Value, Value)> = t
                .pairs()
                .collect::<mlua::Result<_>>()
                .map_err(|e| e.to_string())?;
            if len > 0 && pairs.len() == len {
                let mut a = vec![];
                for n in 1..=len {
                    a.push(from_lua(
                        &t.raw_get(n).map_err(|e| e.to_string())?,
                        depth + 1,
                    )?);
                }
                J::Array(a)
            } else {
                let mut o = serde_json::Map::new();
                for (k, v) in pairs {
                    let k = match k {
                        Value::String(s) => s.to_string_lossy(),
                        Value::Integer(i) => i.to_string(),
                        Value::Number(n) => n.to_string(),
                        _ => continue,
                    };
                    o.insert(k, from_lua(&v, depth + 1)?);
                }
                J::Object(o)
            }
        }
        other => return Err(format!("json.encode can't write a {}.", other.type_name())),
    })
}

fn headers(lua: &Lua, list: &[(String, String)]) -> mlua::Result<Table> {
    let t = lua.create_table()?;
    for (k, v) in list {
        t.set(k.to_ascii_lowercase(), v.as_str())?;
    }
    Ok(t)
}

fn req_table(lua: &Lua, r: &Request) -> mlua::Result<Table> {
    let t = lua.create_table()?;
    t.set("url", r.url.as_str())?;
    t.set("method", r.method.as_str())?;
    t.set("headers", headers(lua, &r.headers)?)?;
    t.set("body", r.body.as_deref())?;
    Ok(t)
}

fn taken<T: Default>(s: &Shared<T>) -> T {
    std::mem::take(&mut *s.lock().unwrap_or_else(|e| e.into_inner()))
}

fn main(lua: &Lua, script: &Code) -> mlua::Result<Value> {
    lua.load(script.code.as_str())
        .set_name(format!("={}", label(&script.name, 0)))
        .set_mode(ChunkMode::Text)
        .eval()
}

/// Runs `script` before request `r` (filled in). Gives what it did and `r` as it returned it.
pub fn pre(
    script: &Code,
    r: &Request,
    vars: &HashMap<String, String>,
) -> Result<(Ran, Request), String> {
    let (logs, set, modules) = (Shared::default(), Shared::default(), Shared::default());
    let run = || -> mlua::Result<Request> {
        let lua = state(script, &modules, vars, &logs, &set)?;
        lua.globals().set("req", req_table(&lua, r)?)?;
        let got: Value = main(&lua, script)?;
        let mut r = r.clone();
        if let Value::Table(t) = got {
            if let Some(url) = t.get::<Option<String>>("url")? {
                r.url = url;
            }
            if let Some(m) = t.get::<Option<String>>("method")? {
                r.method = m.to_uppercase();
            }
            if let Some(b) = t.get::<Option<String>>("body")? {
                r.body = Some(b);
            }
            if let Some(h) = t.get::<Option<Table>>("headers")? {
                for pair in h.pairs::<String, String>() {
                    let (k, v) = pair?;
                    match r
                        .headers
                        .iter_mut()
                        .find(|(n, _)| n.eq_ignore_ascii_case(&k))
                    {
                        Some(was) => was.1 = v,
                        None => r.headers.push((k, v)),
                    }
                }
            }
        }
        Ok(r)
    };
    let got = run().map_err(|e| said(script, &taken(&modules), e))?;
    Ok((
        Ran {
            logs: taken(&logs),
            set: taken(&set),
            unset: vec![],
            failures: vec![],
        },
        got,
    ))
}

/// Runs `script` after request `r` got answer `resp`, with the assertions.
pub fn post(
    script: &Code,
    r: &Request,
    resp: &Response,
    vars: &HashMap<String, String>,
) -> Result<Ran, String> {
    let (logs, set, modules) = (Shared::default(), Shared::default(), Shared::default());
    let run = || -> mlua::Result<Vec<String>> {
        let lua = state(script, &modules, vars, &logs, &set)?;
        let g = lua.globals();
        g.set("req", req_table(&lua, r)?)?;
        let t = lua.create_table()?;
        t.set("status", resp.status)?;
        t.set("ok", (200..300).contains(&resp.status))?;
        t.set("body", resp.body.as_str())?;
        t.set("headers", headers(&lua, &resp.headers)?)?;
        t.set("response_time_ms", resp.took.as_millis() as u64)?;
        let body = resp.body.clone();
        t.set(
            "json",
            lua.create_function(move |lua, _: mlua::Variadic<Value>| decode(lua, body.as_bytes()))?,
        )?;
        g.set("response", t)?;
        let make: mlua::Function = lua
            .load(FRAMEWORK)
            .set_name("assert_framework.lua")
            .eval()?;
        let tools: Table = make.call(())?;
        for pair in tools.pairs::<String, Value>() {
            let (k, v) = pair?;
            g.set(k, v)?;
        }
        let got: Value = main(&lua, script)?;
        // `return results()` gives {pass, failures}; else what's still recorded is asked for.
        let results = match got {
            Value::Table(t) if t.contains_key("pass")? => t,
            _ => tools.get::<mlua::Function>("results")?.call(())?,
        };
        let failures: Option<Table> = results.get("failures")?;
        Ok(match failures {
            Some(f) => f.sequence_values::<String>().collect::<mlua::Result<_>>()?,
            None => vec![],
        })
    };
    let failures = run().map_err(|e| said(script, &taken(&modules), e))?;
    Ok(Ran {
        logs: taken(&logs),
        set: taken(&set),
        unset: vec![],
        failures,
    })
}

/// A script's error in a line, without mlua's stack of callbacks: "The pre-script failed on
/// line 3: attempt to index a nil value".
fn said(script: &Code, modules: &[Module], mut e: mlua::Error) -> String {
    let name = &script.name;
    // One a required file made is inside its `require`'s.
    while let mlua::Error::CallbackError { cause, .. } = &e {
        e = (**cause).clone();
    }
    let words = match &e {
        mlua::Error::RuntimeError(m) | mlua::Error::SyntaxError { message: m, .. } => m.clone(),
        mlua::Error::MemoryError(_) => "it used over 256 MB of memory and was stopped.".into(),
        e => e.to_string(),
    };
    let words = words.lines().next().unwrap_or_default();
    let at = |label: &str| {
        let (n, w) = words
            .strip_prefix(label)?
            .strip_prefix(':')?
            .split_once(':')?;
        Some((n.parse::<usize>().ok()?, w.trim()))
    };
    if let Some((n, w)) = at(&label(name, 0)) {
        return format!("The {name} failed on line {}: {w}", script.line + n - 1);
    }
    match modules.iter().find_map(|m| Some((&m.name, at(&m.label)?))) {
        Some((file, (n, w))) => format!("The {name} failed in {file}, line {n}: {w}"),
        None => format!("The {name} failed: {words}"),
    }
}
