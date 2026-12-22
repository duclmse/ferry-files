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
//!   `assert_framework.lua` (vendor/hello_client).
//!
//! A script stops after 10 seconds or 256 MB of memory. It gets no files, programs or network.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mlua::{HookTriggers, Lua, LuaOptions, StdLib, Table, Value, VmState};

use super::{Request, Response};

const FRAMEWORK: &str = include_str!("../../../../vendor/hello_client/assert_framework.lua");
const MEMORY: usize = 256 << 20;
const TIME: Duration = Duration::from_secs(10);

/// A script of a request, before or after it.
#[derive(Debug, Clone, PartialEq)]
pub enum Script {
    /// Lua, which Ferry runs; `name` is what its errors call it ("pre-script", "check.lua").
    /// `line` is the file's line it starts on, for its errors.
    Lua {
        name: String,
        code: String,
        line: usize,
    },
    /// JavaScript or TypeScript: hello_api runs it in V8, which Ferry doesn't have.
    Js,
    /// A script file that couldn't be read: why.
    Unread(String),
}

/// What a script did.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Ran {
    /// Its `print` lines.
    pub logs: Vec<String>,
    /// The variables it set with `env.set`, in order.
    pub set: Vec<(String, String)>,
    /// A post-script's failed assertions; none when all passed.
    pub failures: Vec<String>,
}

type Shared<T> = Arc<Mutex<T>>;

/// A Lua with the libraries scripts get, `print`, `json` and `env`, stopped at `TIME`.
fn state(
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
    let g = lua.globals();
    // Lua's base library comes with every Lua: these would read the computer's files.
    for name in ["dofile", "loadfile", "load", "require", "collectgarbage"] {
        g.set(name, Value::Nil)?;
    }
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

/// Runs `code` before request `r` (filled in). Gives what it did and `r` as it returned it.
pub fn pre(
    name: &str,
    code: &str,
    line: usize,
    r: &Request,
    vars: &HashMap<String, String>,
) -> Result<(Ran, Request), String> {
    let (logs, set) = (Shared::default(), Shared::default());
    let run = || -> mlua::Result<Request> {
        let lua = state(vars, &logs, &set)?;
        lua.globals().set("req", req_table(&lua, r)?)?;
        let got: Value = lua.load(code).set_name(format!("={name}")).eval()?;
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
    let got = run().map_err(|e| said(name, line, e))?;
    Ok((
        Ran {
            logs: taken(&logs),
            set: taken(&set),
            failures: vec![],
        },
        got,
    ))
}

/// Runs `code` after request `r` got answer `resp`, with the assertions.
pub fn post(
    name: &str,
    code: &str,
    line: usize,
    r: &Request,
    resp: &Response,
    vars: &HashMap<String, String>,
) -> Result<Ran, String> {
    let (logs, set) = (Shared::default(), Shared::default());
    let run = || -> mlua::Result<Vec<String>> {
        let lua = state(vars, &logs, &set)?;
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
        let got: Value = lua.load(code).set_name(format!("={name}")).eval()?;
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
    let failures = run().map_err(|e| said(name, line, e))?;
    Ok(Ran {
        logs: taken(&logs),
        set: taken(&set),
        failures,
    })
}

/// A script's error in a line, without mlua's stack of callbacks: "The pre-script failed on
/// line 3: attempt to index a nil value".
fn said(name: &str, line: usize, e: mlua::Error) -> String {
    let words = match &e {
        mlua::Error::RuntimeError(m) | mlua::Error::SyntaxError { message: m, .. } => m.clone(),
        mlua::Error::CallbackError { cause, .. } => cause.to_string(),
        mlua::Error::MemoryError(_) => "it used over 256 MB of memory and was stopped.".into(),
        e => e.to_string(),
    };
    let words = words.lines().next().unwrap_or_default();
    let at = words
        .strip_prefix(name)
        .and_then(|w| w.strip_prefix(':'))
        .and_then(|w| w.split_once(':'))
        .and_then(|(n, w)| Some((n.parse::<usize>().ok()?, w)));
    match at {
        Some((n, w)) => format!("The {name} failed on line {}: {}", line + n - 1, w.trim()),
        None => format!("The {name} failed: {words}"),
    }
}
