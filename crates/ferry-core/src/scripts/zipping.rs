//! `ferry.new_zip`: a script makes a ZIP of what it gives it, a file at a time: pictures it
//! resized, text it made. The ZIP is built in a file on this computer as the files come, so they
//! needn't all fit in the script's memory, and written to its place through `Device::write_from`,
//! never over a file there, when the script calls `zip:close()`. One not closed isn't made. In a
//! trial nothing is built: the names are checked, and closing says it would make the ZIP.

use super::*;
use crate::files::pack::{pack_tmp, packed_already, zip_time};
use std::io::Write;

type Writer = zip::ZipWriter<std::io::BufWriter<std::fs::File>>;

/// What `ferry.new_zip` needs from the run.
pub(super) struct Ctx {
    pub(super) dev: Arc<Device>,
    pub(super) changed: Changed,
    pub(super) pretend: Option<Arc<Pretend>>,
    /// Every ZIP started, for `unclosed`.
    pub(super) opened: Mutex<Vec<Arc<Open>>>,
}

/// One ZIP a script is making.
pub(super) struct Open {
    to: String,
    s: Mutex<State>,
}

struct State {
    /// None in a trial, and once closed.
    z: Option<Writer>,
    tmp: Option<std::path::PathBuf>,
    /// The names in it, in lower case: two differing only in case would be one file where the
    /// ZIP is unpacked on a Mac or Windows.
    names: HashSet<String>,
    n: u32,
    closed: bool,
}

impl Open {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.s.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        let s = self.s.get_mut().unwrap_or_else(|e| e.into_inner());
        // The file is let go of before it's deleted: Windows can't delete one held open.
        s.z = None;
        if let Some(tmp) = s.tmp.take() {
            let _ = std::fs::remove_file(tmp);
        }
    }
}

/// When the script ends: a line for each ZIP it started and didn't close, which isn't made.
pub(super) fn unclosed(cx: &Ctx) -> Vec<String> {
    let all = std::mem::take(&mut *cx.opened.lock().unwrap_or_else(|e| e.into_inner()));
    all.iter()
        .filter(|o| !o.state().closed)
        .map(|o| {
            format!(
                "{} wasn't made: zip:close() makes it.",
                device::basename(&o.to)
            )
        })
        .collect()
}

/// `ferry.new_zip(path)`: starts a ZIP to go at `path` on the script's device.
pub(super) fn open_fn(lua: &Lua, cx: Arc<Ctx>) -> mlua::Result<mlua::Function> {
    func(lua, move |lua, to: String| {
        // A ZIP named as a tar would be read as a tar, and fail.
        let kind = crate::files::pack::Kind::of(&to);
        if kind != crate::files::pack::Kind::Zip {
            return Err(fail(format!(
                "ferry.new_zip makes ZIPs, not a {}: name it .zip, or ferry.pack a folder into a {}.",
                kind.label(),
                kind.label()
            )));
        }
        let up = device::dirname(&to);
        let (here, folder) = match &cx.pretend {
            Some(p) => {
                let t = p.t.lock().unwrap_or_else(|e| e.into_inner());
                (
                    p.there(&t, &to).map_err(fail)?.is_some(),
                    p.there(&t, &up).map_err(fail)?,
                )
            }
            None => (
                cx.dev.stat(&to).map_err(fail)?.is_some(),
                cx.dev.stat(&up).map_err(fail)?.map(|e| e.dir),
            ),
        };
        // Checked now, not after the script has put everything in.
        if here {
            return Err(fail(format!("{to} is already there. Not replaced.")));
        }
        if folder != Some(true) {
            return Err(fail(format!("The folder {up} isn't there.")));
        }
        let (z, tmp) = if cx.pretend.is_some() {
            (None, None)
        } else {
            let tmp = pack_tmp("script");
            let file = std::fs::File::create(&tmp)
                .map_err(|e| fail(format!("Can't make the ZIP on this computer: {e}")))?;
            (
                Some(zip::ZipWriter::new(std::io::BufWriter::new(file))),
                Some(tmp),
            )
        };
        let o = Arc::new(Open {
            to,
            s: Mutex::new(State {
                z,
                tmp,
                names: HashSet::new(),
                n: 0,
                closed: false,
            }),
        });
        cx.opened
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(o.clone());
        handle(lua, cx.clone(), o)
    })
}

/// Adds method `name` to the ZIP's table `t`: `f` gets what the script passed after `zip:`.
fn method<A: mlua::FromLuaMulti, R: IntoLuaMulti>(
    lua: &Lua,
    t: &Table,
    name: &str,
    f: impl Fn(&Lua, A) -> mlua::Result<R> + 'static,
) -> mlua::Result<()> {
    let call = func(lua, move |lua, mut args: mlua::MultiValue| {
        // Called with `.` instead of `:`, what should be the ZIP is the first argument.
        if !matches!(args.pop_front(), Some(Value::Table(z)) if z.contains_key("close")?) {
            return Err(fail("Call a ZIP's functions with a colon: zip:close()."));
        }
        f(lua, A::from_lua_multi(args, lua)?)
    })?;
    t.set(name, call)
}

/// The ZIP's table, its functions called with `:`.
fn handle(lua: &Lua, cx: Arc<Ctx>, o: Arc<Open>) -> mlua::Result<Table> {
    let t = lua.create_table()?;
    t.set("path", o.to.as_str())?;
    let z = o.clone();
    method(
        lua,
        &t,
        "add",
        move |_, (name, data): (String, mlua::LuaString)| {
            let mut s = z.state();
            if s.closed {
                return Err(fail("This ZIP is closed: add files before zip:close()."));
            }
            let name = name.trim_start_matches('/');
            let parts_ok = !name.contains('\\')
                && name
                    .split('/')
                    .all(|p| !p.is_empty() && p != "." && p != "..");
            if !parts_ok {
                return Err(fail(format!(
                    "“{name}” can't be a name in a ZIP: give one like Photos/a.jpg."
                )));
            }
            if !s.names.insert(name.to_lowercase()) {
                return Err(fail(format!("{name} is in the ZIP already.")));
            }
            let data = data.as_bytes();
            if let Some(w) = s.z.as_mut() {
                let method = if packed_already(name) {
                    zip::CompressionMethod::Stored
                } else {
                    zip::CompressionMethod::Deflated
                };
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs() as i64);
                let opts = zip::write::SimpleFileOptions::default()
                    .compression_method(method)
                    .last_modified_time(zip_time(now))
                    .large_file(data.len() as u64 >= u64::from(u32::MAX));
                w.start_file(name, opts)
                    .and_then(|()| w.write_all(&data).map_err(Into::into))
                    .map_err(|e| fail(format!("Can't add {name} to the ZIP: {e}")))?;
            }
            s.n += 1;
            Ok(())
        },
    )?;
    method(lua, &t, "close", move |_, ()| {
        let mut s = o.state();
        if s.closed {
            return Err(fail("This ZIP is closed already."));
        }
        s.closed = true;
        if let Some(p) = &cx.pretend {
            p.act(Would::Create(o.to.clone()))?;
            return Ok(s.n);
        }
        let (Some(w), Some(tmp)) = (s.z.take(), s.tmp.clone()) else {
            return Err(fail("This ZIP is closed already."));
        };
        let mut file = w
            .finish()
            .map_err(|e| fail(format!("Can't finish the ZIP: {e}")))?;
        file.flush()
            .map_err(|e| fail(format!("Can't finish the ZIP: {e}")))?;
        drop(file);
        let saved = cx.dev.write_from(&o.to, &tmp, None, true);
        let _ = std::fs::remove_file(&tmp);
        s.tmp = None;
        saved.map_err(|e| fail(format!("Couldn't save {}: {e}", o.to)))?;
        cx.changed.fetch_add(1, Ordering::Relaxed);
        Ok(s.n)
    })?;
    lift(lua, t)
}
