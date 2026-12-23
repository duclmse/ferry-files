//! `ferry.state`: what a script keeps from one run to the next (the last photo imported, a count),
//! in a JSON file of its own with the app's data. It's the app's file, not the user's, so it's
//! written straight, not through `Device`; a trial changes it only in memory.

use super::*;
use serde_json::{Map, Value as Json};
use std::path::{Path, PathBuf};

/// Most a script may keep: its file is read whole at every run.
const MAX: usize = 1024 * 1024;
/// How deep a table kept may nest, so one that holds itself isn't followed forever.
const DEEP: usize = 32;

/// A script's kept values, and the file they're kept in (none in tests).
#[derive(Clone)]
pub(super) struct Saved {
    file: Option<PathBuf>,
    data: Arc<Mutex<Map<String, Json>>>,
    changed: Arc<AtomicBool>,
}

impl Saved {
    /// The values the script at `script` (its file on this computer) kept.
    pub(super) fn of(script: &Path) -> Saved {
        let file = file_of(script);
        let data = std::fs::read(&file)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        Saved {
            file: Some(file),
            data: Arc::new(Mutex::new(data)),
            changed: Arc::default(),
        }
    }

    /// Nothing kept, and nowhere to keep it.
    #[cfg(test)]
    pub(super) fn none() -> Saved {
        Saved {
            file: None,
            data: Arc::default(),
            changed: Arc::default(),
        }
    }

    /// Writes the values when the run changed them.
    pub(super) fn save(&self) -> Result<(), String> {
        let Some(file) = &self.file else {
            return Ok(());
        };
        if !self.changed.swap(false, Ordering::SeqCst) {
            return Ok(());
        }
        let data = self.data.lock().unwrap_or_else(|e| e.into_inner());
        let text = serde_json::to_vec_pretty(&*data).map_err(|e| e.to_string())?;
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        // Written beside it and moved over it, so a crash midway leaves the old values whole.
        let part = file.with_extension("json.part");
        std::fs::write(&part, text)
            .and_then(|()| std::fs::rename(&part, file))
            .map_err(|e| {
                format!(
                    "Can't keep the script's ferry.state in {}: {e}",
                    file.display()
                )
            })
    }
}

/// The state file of the script at `script`: by its name, and its path's hash, so two scripts
/// of one name in different folders keep their own.
pub(super) fn file_of(script: &Path) -> PathBuf {
    let stem = script
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let at = crate::platform::app_path(script);
    crate::platform::script_state_dir().join(format!("{stem}-{:08x}.json", rules::hash(&at) as u32))
}

/// Adds `ferry.state` to `ferry`: `get(key)`, `set(key, value)` (nil forgets it) and `keys()`.
pub(super) fn add(
    lua: &Lua,
    ferry: &Table,
    saved: &Saved,
    trial: bool,
    out: &Arc<Out>,
) -> mlua::Result<()> {
    let t = lua.create_table()?;
    let d = saved.data.clone();
    t.set(
        "get",
        func(lua, move |lua, key: String| {
            let d = d.lock().unwrap_or_else(|e| e.into_inner());
            match d.get(&key) {
                Some(v) => to_lua(lua, v),
                None => Ok(Value::Nil),
            }
        })?,
    )?;
    let d = saved.data.clone();
    t.set(
        "keys",
        func(lua, move |lua, ()| {
            let d = d.lock().unwrap_or_else(|e| e.into_inner());
            lua.create_sequence_from(d.keys().map(String::as_str))
        })?,
    )?;
    let (d, changed, out) = (saved.data.clone(), saved.changed.clone(), out.clone());
    t.set(
        "set",
        func(lua, move |_, (key, v): (String, Value)| {
            let v = to_json(&v, 0)?;
            let mut d = d.lock().unwrap_or_else(|e| e.into_inner());
            match v {
                Json::Null => d.remove(&key),
                v => d.insert(key.clone(), v),
            };
            let size = serde_json::to_vec(&*d).map(|b| b.len()).unwrap_or(0);
            if size > MAX {
                d.remove(&key);
                return Err(fail(format!(
                    "ferry.state keeps at most {} KB; {key} would make it {} KB.",
                    MAX / 1024,
                    size / 1024
                )));
            }
            if trial {
                out.push(format!("Would keep ferry.state {key}"));
            } else {
                changed.store(true, Ordering::SeqCst);
            }
            Ok(())
        })?,
    )?;
    ferry.set("state", lift(lua, t)?)
}

/// A Lua value as JSON: a table with only 1..n keys is a list, any other a map of string keys.
fn to_json(v: &Value, deep: usize) -> mlua::Result<Json> {
    if deep > DEEP {
        return Err(fail("ferry.state can't keep a table nested this deep."));
    }
    Ok(match v {
        Value::Nil => Json::Null,
        Value::Boolean(b) => Json::Bool(*b),
        Value::Integer(i) => Json::from(*i),
        Value::Number(n) => serde_json::Number::from_f64(*n)
            .map(Json::Number)
            .ok_or_else(|| fail("ferry.state can't keep nan or infinity."))?,
        Value::String(s) => Json::String(s.to_str()?.to_string()),
        Value::Table(t) => {
            let n = t.raw_len();
            let pairs = t.pairs::<Value, Value>().count();
            if n > 0 && n == pairs {
                let mut list = Vec::with_capacity(n);
                for v in t.sequence_values::<Value>() {
                    list.push(to_json(&v?, deep + 1)?);
                }
                Json::Array(list)
            } else {
                let mut m = Map::new();
                for pair in t.pairs::<Value, Value>() {
                    let (k, v) = pair?;
                    let k = match k {
                        Value::String(s) => s.to_str()?.to_string(),
                        Value::Integer(i) => i.to_string(),
                        other => {
                            return Err(fail(format!(
                                "ferry.state keeps tables with string or number keys, not {}.",
                                other.type_name()
                            )));
                        }
                    };
                    m.insert(k, to_json(&v, deep + 1)?);
                }
                Json::Object(m)
            }
        }
        other => {
            return Err(fail(format!(
                "ferry.state keeps strings, numbers, booleans and tables, not a {}.",
                other.type_name()
            )));
        }
    })
}

fn to_lua(lua: &Lua, v: &Json) -> mlua::Result<Value> {
    Ok(match v {
        Json::Null => Value::Nil,
        Json::Bool(b) => Value::Boolean(*b),
        Json::Number(n) => match n.as_i64() {
            Some(i) => Value::Integer(i),
            None => Value::Number(n.as_f64().unwrap_or(0.0)),
        },
        Json::String(s) => Value::String(lua.create_string(s)?),
        Json::Array(list) => {
            let t = lua.create_table()?;
            for (i, v) in list.iter().enumerate() {
                t.raw_set(i + 1, to_lua(lua, v)?)?;
            }
            Value::Table(t)
        }
        Json::Object(m) => {
            let t = lua.create_table()?;
            for (k, v) in m {
                t.raw_set(k.as_str(), to_lua(lua, v)?)?;
            }
            Value::Table(t)
        }
    })
}
