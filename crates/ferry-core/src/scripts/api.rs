//! The `ferry` table a script gets: what it can read, and the changes it can ask for.

use super::*;

/// An entry as a table: { name, path, dir, size, mtime }.
pub(super) fn entry(lua: &Lua, e: &Entry) -> mlua::Result<Table> {
    let t = lua.create_table()?;
    t.set("name", e.name.as_str())?;
    t.set("path", e.path.as_str())?;
    t.set("dir", e.dir)?;
    t.set("size", e.size)?;
    t.set("mtime", e.mtime)?;
    Ok(t)
}

/// What kind of media a file is, by its extension: "picture", "video" or "sound".
pub(super) fn media_kind(name: &str) -> Option<&'static str> {
    let ext = name.rsplit_once('.').map(|(_, x)| x.to_ascii_lowercase())?;
    const PICTURES: &[&str] = &[
        "jpg", "jpeg", "png", "gif", "webp", "bmp", "heic", "heif", "avif", "tif", "tiff", "svg",
    ];
    const VIDEOS: &[&str] = &[
        "mp4", "m4v", "mov", "3gp", "mkv", "webm", "avi", "wmv", "mpg", "mpeg", "ts",
    ];
    const SOUNDS: &[&str] = &[
        "mp3", "m4a", "aac", "wav", "flac", "ogg", "oga", "opus", "wma",
    ];
    [("picture", PICTURES), ("video", VIDEOS), ("sound", SOUNDS)]
        .into_iter()
        .find(|(_, xs)| xs.contains(&ext.as_str()))
        .map(|(k, _)| k)
}

/// The file at `path`, for reading as an archive: an error for the script when it's a folder or isn't
/// there.
pub(super) fn zip_file(d: &Device, path: &str) -> mlua::Result<Entry> {
    let e = d
        .stat(path)
        .map_err(fail)?
        .ok_or_else(|| fail(format!("No such file: {path}")))?;
    if e.dir {
        return Err(fail(format!("{path} is a folder, not an archive.")));
    }
    Ok(e)
}

/// A device error as the script's error, which it can catch with pcall.
pub(super) fn fail(e: impl std::fmt::Display) -> mlua::Error {
    mlua::Error::runtime(e.to_string())
}

/// Refuses an option not in `known`: a misspelt one would otherwise change what the script does
/// without a word.
pub(super) fn only(opts: &Table, known: &[&str]) -> mlua::Result<()> {
    for pair in opts.pairs::<Value, Value>() {
        let name = show(&pair?.0);
        if !known.contains(&name.as_str()) {
            return Err(fail(format!(
                "There's no option “{name}” here, only {}.",
                known.join(", ")
            )));
        }
    }
    Ok(())
}

/// A path, or a list of them, as paths.
pub(super) fn paths(v: Value, what: &str) -> mlua::Result<Vec<String>> {
    match v {
        Value::String(s) => Ok(vec![s.to_str()?.to_string()]),
        Value::Table(t) => t.sequence_values::<String>().collect(),
        _ => Err(fail(format!("{what} takes a path, or a list of paths."))),
    }
}

/// The `ferry` table. `ask` puts a script's question to the user.
#[allow(clippy::too_many_arguments)]
pub(super) fn api(
    lua: &Lua,
    on: &On,
    changed: &Changed,
    stop: &'static AtomicBool,
    pretend: Option<Arc<Pretend>>,
    ask: Asker,
    dbs: Arc<db::Ctx>,
    books: Arc<epub::Ctx>,
    zips: Arc<zipping::Ctx>,
    shows: &search::Shows,
) -> mlua::Result<Table> {
    let dev = on.dev.clone();
    let t = lua.create_table()?;
    t.set("dir", on.folder())?;
    t.set(
        "items",
        lua.create_sequence_from(on.items.iter().map(String::as_str))?,
    )?;
    t.set("device", dev.label())?;
    t.set("trial", pretend.is_some())?;
    t.set("db", db::open_fn(lua, dbs)?)?;
    t.set("epub", epub::open_fn(lua, books)?)?;
    t.set("new_zip", zipping::open_fn(lua, zips)?)?;
    search::add(lua, &t, on, stop, shows)?;
    let d = dev.clone();
    t.set(
        "list",
        func(lua, move |lua, dir: String| {
            let es = d.listdir(&dir).map_err(fail)?;
            lua.create_sequence_from(
                es.iter()
                    .map(|e| entry(lua, e))
                    .collect::<mlua::Result<Vec<_>>>()?,
            )
        })?,
    )?;
    let (d, pt) = (dev.clone(), pretend.clone());
    t.set(
        "stat",
        func(lua, move |lua, path: String| {
            if let Some(p) = &pt {
                // Gone in the trial; one it made has no entry to give.
                let t = p.t.lock().unwrap_or_else(|e| e.into_inner());
                if p.there(&t, &path).map_err(fail)?.is_none() {
                    return Ok(Value::Nil);
                }
            }
            match d.stat(&path).map_err(fail)? {
                Some(e) => Ok(Value::Table(entry(lua, &e)?)),
                None => Ok(Value::Nil),
            }
        })?,
    )?;
    let d = dev.clone();
    t.set(
        "read",
        func(lua, move |lua, path: String| {
            let e = d
                .stat(&path)
                .map_err(fail)?
                .ok_or_else(|| fail(format!("No such file: {path}")))?;
            if e.dir {
                return Err(fail(format!("{path} is a folder.")));
            }
            if e.size > READ_MAX {
                return Err(fail(format!(
                    "{path} is bigger than {} MB, which is as much as ferry.read reads.",
                    READ_MAX / 1024 / 1024
                )));
            }
            let (data, _) = d.read(&path).map_err(fail)?;
            lua.create_string(&data)
        })?,
    )?;
    let (d, c, pt) = (dev.clone(), changed.clone(), pretend.clone());
    t.set(
        "write",
        func(lua, move |_, (path, data): (String, mlua::LuaString)| {
            if let Some(p) = &pt {
                return p.act(Would::Write(path));
            }
            d.write(&path, &data.as_bytes(), None, false)
                .map_err(fail)?;
            c.fetch_add(1, Ordering::Relaxed);
            Ok(())
        })?,
    )?;
    let d = dev.clone();
    t.set(
        "media",
        func(lua, move |lua, path: String| {
            let name = device::basename(&path).to_string();
            let Some(kind) = media_kind(&name) else {
                return Ok(Value::Nil);
            };
            let m = lua.create_table()?;
            m.set("kind", kind)?;
            // Only the header is read; a size that can't be told from it is left out.
            if let Ok(i) = crate::preview::media::info(&name, &mut |at, len| {
                d.read_range(&path, at, len).map_err(|e| e.to_string())
            }) {
                m.set("width", i.width)?;
                m.set("height", i.height)?;
                m.set("duration", i.duration)?;
            }
            Ok(Value::Table(m))
        })?,
    )?;
    let d = dev.clone();
    let colour = func(lua, move |lua, path: String| {
        if media_kind(device::basename(&path)) != Some("picture") {
            return Ok(Value::Nil);
        }
        let e = d
            .stat(&path)
            .map_err(fail)?
            .ok_or_else(|| fail(format!("No such file: {path}")))?;
        if e.size > READ_MAX {
            return Err(fail(format!(
                "{path} is bigger than {} MB, which is as much as ferry.colour reads.",
                READ_MAX / 1024 / 1024
            )));
        }
        let (data, _) = d.read(&path).map_err(fail)?;
        // Decoding and shrinking a big photo takes a moment; the script waits, as for read.
        let Some(c) = crate::preview::colour::colour(&data) else {
            return Ok(Value::Nil);
        };
        let m = lua.create_table()?;
        m.set("share", c.share)?;
        m.set("peak", c.peak)?;
        Ok(Value::Table(m))
    })?;
    t.set("colour", colour.clone())?;
    t.set("color", colour)?;
    use crate::files::picture::Side;
    // A picture's bytes made smaller, in memory: from `ferry.read` or `ferry.unzip`, for
    // `ferry.write` or a ZIP's `add`. Changes nothing, so a trial does it too.
    t.set(
        "resize",
        func(
            lua,
            |lua, (data, side, o): (mlua::LuaString, i64, Option<Table>)| {
                let side = u32::try_from(side)
                    .ok()
                    .filter(|&s| s >= 1)
                    .ok_or_else(|| fail("ferry.resize needs a size of at least 1 pixel."))?;
                let (mut to, mut quality, mut by) = (None, 85, Side::Longer);
                if let Some(o) = &o {
                    only(o, &["format", "quality", "by"])?;
                    if let Some(b) = o.get::<Option<String>>("by")? {
                        by = Side::named(&b).ok_or_else(|| {
                            fail(format!(
                                "ferry.resize's by is \"longer\", \"shorter\", \"width\" or \"height\", not “{b}”."
                            ))
                        })?;
                    }
                    if let Some(f) = o.get::<Option<String>>("format")? {
                        to = Some(crate::files::picture::Format::named(&f).ok_or_else(|| {
                            fail(format!("ferry.resize makes \"jpg\" or \"png\", not “{f}”."))
                        })?);
                    }
                    if let Some(q) = o.get::<Option<i64>>("quality")? {
                        quality = u8::try_from(q)
                            .ok()
                            .filter(|q| (1..=100).contains(q))
                            .ok_or_else(|| fail("The quality is from 1 to 100."))?;
                    }
                }
                let Some(r) = crate::files::picture::shrink(&data.as_bytes(), side, by, to, quality)
                    .map_err(fail)?
                else {
                    return Ok(mlua::MultiValue::from_iter([Value::Nil]));
                };
                (
                    lua.create_string(&r.data)?,
                    r.format.ext(),
                    r.width,
                    r.height,
                )
                    .into_lua_multi(lua)
            },
        )?,
    )?;
    // A ZIP's directory and the files packed in it, read a range at a time: never the whole ZIP.
    // A RAR, 7z or tar is read the same way through `preview::archive::packed`.
    let d = dev.clone();
    t.set(
        "zip",
        func(lua, move |lua, path: String| {
            let e = zip_file(&d, &path)?;
            let l = crate::preview::password::with(&d, &path, || {
                if crate::preview::archive::packed::reads(&d, &path, e.size) {
                    crate::preview::archive::packed::list(&d, &path, e.size)
                } else {
                    crate::preview::archive::list(e.size, &mut |at, len| {
                        stopped(stop)?;
                        d.read_range(&path, at, len).map_err(|e| e.to_string())
                    })
                }
            })
            .map_err(|e| fail(format!("{path}: {e}")))?;
            let items = lua.create_table()?;
            for (i, p) in l.items.iter().enumerate() {
                let r = lua.create_table()?;
                r.set("name", p.name.as_str())?;
                r.set("size", p.size)?;
                r.set("dir", p.dir)?;
                r.set("stored", p.stored)?;
                items.raw_set(i + 1, r)?;
            }
            Ok((items, l.total))
        })?,
    )?;
    let d = dev.clone();
    t.set(
        "unzip",
        func(
            lua,
            move |lua, (path, name, start, count): (String, String, Option<u64>, Option<u64>)| {
                let e = zip_file(&d, &path)?;
                let name = name.trim_start_matches('/');
                let (start, count) = (start.unwrap_or(0), count.unwrap_or(u64::MAX));
                let (data, size) = crate::preview::password::with(&d, &path, || {
                    if crate::preview::archive::packed::reads(&d, &path, e.size) {
                        crate::preview::archive::packed::read_part(
                            &d, &path, e.size, name, start, count, READ_MAX,
                        )
                    } else {
                        crate::preview::archive::unpack_part(
                            e.size,
                            &mut |at, len| {
                                stopped(stop)?;
                                d.read_range(&path, at, len).map_err(|e| e.to_string())
                            },
                            name,
                            start,
                            count,
                            READ_MAX,
                        )
                    }
                })
                .map_err(|e| fail(format!("{path}: {e}")))?;
                Ok((lua.create_string(&data)?, size))
            },
        )?,
    )?;
    let (d, pt) = (dev.clone(), pretend.clone());
    t.set(
        "exists",
        func(lua, move |_, path: String| {
            if let Some(p) = &pt {
                let t = p.t.lock().unwrap_or_else(|e| e.into_inner());
                return Ok(p.there(&t, &path).map_err(fail)?.is_some());
            }
            Ok(d.stat(&path).map_err(fail)?.is_some())
        })?,
    )?;
    let (d, c, pt) = (dev.clone(), changed.clone(), pretend.clone());
    t.set(
        "create",
        func(
            lua,
            move |_, (path, data): (String, Option<mlua::LuaString>)| {
                if let Some(p) = &pt {
                    return p.act(Would::Create(path));
                }
                let bytes = data.map(|s| s.as_bytes().to_vec()).unwrap_or_default();
                d.write(&path, &bytes, None, true).map_err(fail)?;
                c.fetch_add(1, Ordering::Relaxed);
                Ok(())
            },
        )?,
    )?;
    let (d, c, pt) = (dev.clone(), changed.clone(), pretend.clone());
    t.set(
        "append",
        func(lua, move |_, (path, data): (String, mlua::LuaString)| {
            if let Some(p) = &pt {
                return p.act(Would::Append(path));
            }
            let mut now = match d.stat(&path).map_err(fail)? {
                Some(e) if e.dir => return Err(fail(format!("{path} is a folder."))),
                Some(e) if e.size > READ_MAX => {
                    return Err(fail(format!(
                        "{path} is bigger than {} MB, too big to add to.",
                        READ_MAX / 1024 / 1024
                    )));
                }
                Some(_) => d.read(&path).map_err(fail)?.0,
                None => vec![],
            };
            now.extend_from_slice(&data.as_bytes());
            d.write(&path, &now, None, false).map_err(fail)?;
            c.fetch_add(1, Ordering::Relaxed);
            Ok(())
        })?,
    )?;
    let (d, c, pt) = (dev.clone(), changed.clone(), pretend.clone());
    t.set(
        "mkdir",
        func(lua, move |_, (path, parents): (String, Option<bool>)| {
            if let Some(p) = &pt {
                return p.act(Would::Mkdir(path, parents.unwrap_or(false)));
            }
            make_dirs(&d, &path, parents.unwrap_or(false), &c).map_err(fail)
        })?,
    )?;
    let (d, c, pt) = (dev.clone(), changed.clone(), pretend.clone());
    t.set(
        "copy",
        func(lua, move |_, (from, to): (String, String)| {
            if let Some(p) = &pt {
                return p.act(Would::Copy(from, to));
            }
            copy_tree(&d, &from, &to, stop, &c).map_err(fail)
        })?,
    )?;
    let (d, c, pt) = (dev.clone(), changed.clone(), pretend.clone());
    t.set(
        "move",
        func(lua, move |_, (from, to): (String, String)| {
            if let Some(p) = &pt {
                return p.act(Would::Move(from, to));
            }
            move_tree(&d, &from, &to, stop, &c).map_err(fail)
        })?,
    )?;
    let (d, c, pt) = (dev.clone(), changed.clone(), pretend.clone());
    t.set(
        "rename",
        func(lua, move |_, (path, new_name): (String, String)| {
            if let Some(p) = &pt {
                let to = device::join(&device::dirname(&path), &new_name);
                p.act(Would::Rename(path, to.clone()))?;
                return Ok(to);
            }
            let to = d.rename(&path, &new_name).map_err(fail)?;
            c.fetch_add(1, Ordering::Relaxed);
            Ok(to)
        })?,
    )?;
    let (d, c, pt) = (dev.clone(), changed.clone(), pretend.clone());
    t.set(
        "pack",
        func(lua, move |_, (from, to): (Value, String)| {
            let from = paths(from, "ferry.pack")?;
            if let Some(p) = &pt {
                p.act(Would::Pack(from.clone(), to))?;
                return Ok(0);
            }
            pack(&d, &from, &to, stop, &c).map_err(fail)
        })?,
    )?;
    // Questions for the user, answered in the pane's notice; the script waits meanwhile.
    let a = ask.clone();
    t.set(
        "ask",
        func(lua, move |_, (text, default): (String, Option<String>)| {
            a(text, default, false).map_err(fail)
        })?,
    )?;
    t.set(
        "confirm",
        func(lua, move |_, text: String| {
            Ok(ask(text, None, true).map_err(fail)?.is_some())
        })?,
    )?;
    let (d, c, pt) = (dev, changed.clone(), pretend);
    t.set(
        "remove",
        func(lua, move |_, (path, all): (String, Option<bool>)| {
            if let Some(p) = &pt {
                p.act(Would::Remove(path, all.unwrap_or(false)))?;
                return Ok(None);
            }
            if all.unwrap_or(false) {
                return remove_tree(&d, &path, stop, &c).map(|_| None).map_err(fail);
            }
            let backup = d.remove(&path).map_err(fail)?;
            c.fetch_add(1, Ordering::Relaxed);
            Ok(backup)
        })?,
    )?;
    t.set(
        "join",
        func(lua, |_, (dir, name): (String, String)| {
            Ok(device::join(&dir, &name))
        })?,
    )?;
    t.set(
        "basename",
        func(lua, |_, path: String| {
            Ok(device::basename(&path).to_string())
        })?,
    )?;
    t.set(
        "dirname",
        func(lua, |_, path: String| Ok(device::dirname(&path)))?,
    )?;
    // The computer's paths as its system writes them, made app paths when the script asks:
    // the paths it gives the other functions are taken as they are, as a name can have `$`, `%`
    // or `~` in it. What the system is, for the script to choose: `ferry.os`.
    t.set("os", std::env::consts::OS)?;
    t.set(
        "app_path",
        func(lua, |_, text: String| {
            Ok(crate::platform::text_app_path(&text))
        })?,
    )?;
    t.set(
        "expand",
        func(lua, |_, text: String| Ok(crate::platform::expand(&text)))?,
    )?;
    // Config files: text in, tables out. A null inside is ferry.null.
    t.set("null", config::null())?;
    t.set(
        "json",
        func(lua, |lua, text: mlua::LuaString| {
            let d = config::json(&text.to_str()?).map_err(|e| fail(format!("JSON {e}")))?;
            config::to_lua(lua, d)
        })?,
    )?;
    t.set(
        "toml",
        func(lua, |lua, text: mlua::LuaString| {
            let d = config::toml(&text.to_str()?).map_err(|e| fail(format!("TOML {e}")))?;
            config::to_lua(lua, d)
        })?,
    )?;
    t.set(
        "yaml",
        func(lua, |lua, text: mlua::LuaString| {
            let docs = config::yaml(&text.to_str()?).map_err(|e| fail(format!("YAML {e}")))?;
            docs.into_iter()
                .map(|d| config::to_lua(lua, d))
                .collect::<mlua::Result<mlua::MultiValue>>()
        })?,
    )?;
    t.set(
        "xml",
        func(lua, |lua, text: mlua::LuaString| {
            let d = config::xml(&text.to_str()?).map_err(|e| fail(format!("XML {e}")))?;
            config::xml_lua(lua, d)
        })?,
    )?;
    // Failures come back as (false, message), which `lift` turns into errors that are plain
    // strings, raised where the script called: printable, and joinable with `..`.
    let t = lift(lua, t)?;
    if on.folder().is_none() {
        lua.load(NO_DIR).set_name("ferry").call::<()>(&t)?;
    }
    Ok(t)
}

/// Has `ferry.dir` say why there's none, rather than be nil: a script that joined names to it, or
/// listed it, would otherwise stop on an error that says nothing of the search.
const NO_DIR: &str = r#"
setmetatable(..., {__index = function(_, k)
  if k == "dir" then
    error("There's no ferry.dir here: these are a search's results, from any folder. Use ferry.items.", 2)
  end
end})
"#;

/// A copy of `raw` with each of its functions `lifted`.
pub(super) fn lift(lua: &Lua, raw: Table) -> mlua::Result<Table> {
    let t = lua.create_table()?;
    for pair in raw.pairs::<Value, Value>() {
        let (k, v) = pair?;
        let v = match v {
            Value::Function(f) => Value::Function(lifted(lua, f)?),
            v => v,
        };
        t.raw_set(k, v)?;
    }
    Ok(t)
}

/// `f`, which gives (true, ...) or (false, message), as a function that returns `...` or raises
/// `message` at the line that called it.
pub(super) fn lifted(lua: &Lua, f: mlua::Function) -> mlua::Result<mlua::Function> {
    // SAFETY: pops the one value exec_raw pushed (`f`) as the closure's upvalue and leaves the
    // closure; nothing that can raise an error.
    unsafe {
        lua.exec_raw(f, |state| {
            mlua::ffi::lua_pushcclosure(state, call_lifted, 1)
        })
    }
}

/// The function `lifted` makes: calls its upvalue with its arguments. It's a C function, not Lua,
/// because Lua keeps the caller's frame under a C function called in a tail position
/// (`return require("util")`, `return ferry.read(p)`) but replaces it with a Lua function there,
/// and the error would then name no line of the script.
unsafe extern "C-unwind" fn call_lifted(state: *mut mlua::ffi::lua_State) -> std::ffi::c_int {
    use mlua::ffi;
    // SAFETY: Lua's C API as a C function uses it: the stack holds the arguments, a C function
    // has LUA_MINSTACK free slots (this pushes two at most), and no Rust value needing a drop is
    // live when lua_call or lua_error may jump out.
    unsafe {
        let n = ffi::lua_gettop(state);
        ffi::lua_pushvalue(state, ffi::lua_upvalueindex(1));
        ffi::lua_insert(state, 1);
        ffi::lua_call(state, n, ffi::LUA_MULTRET);
        if ffi::lua_toboolean(state, 1) != 0 {
            return ffi::lua_gettop(state) - 1;
        }
        ffi::lua_settop(state, 2);
        // As error(message, 2) does: a string gets the place it was called from.
        if ffi::lua_type(state, 2) == ffi::LUA_TSTRING {
            ffi::luaL_where(state, 1);
            ffi::lua_insert(state, 2);
            ffi::lua_concat(state, 2);
        }
        ffi::lua_error(state)
    }
}

/// A function for `ferry`: its result as (true, value), or a failure (a runtime error, from
/// `fail`) as (false, message), for `lift`.
pub(super) fn func<A: mlua::FromLuaMulti, R: mlua::IntoLuaMulti>(
    lua: &Lua,
    f: impl Fn(&Lua, A) -> mlua::Result<R> + 'static,
) -> mlua::Result<mlua::Function> {
    lua.create_function(move |lua, a: A| {
        let mut out = match f(lua, a) {
            Ok(r) => r.into_lua_multi(lua)?,
            Err(mlua::Error::RuntimeError(m)) => {
                return (false, lua.create_string(&m)?).into_lua_multi(lua);
            }
            Err(e) => return Err(e),
        };
        out.push_front(Value::Boolean(true));
        Ok(out)
    })
}
