//! `ferry.db`: a script reads, and when it asks to, changes an SQLite database, through the same
//! `Session` as the Databases view.
//!
//! Read-only unless opened with `{write = true}`. A database on the computer is then changed in
//! place, backed up first (the session's own backup, before its first change, into the Backups
//! panel). A database on a phone or server is copied to the computer, and the copy is changed;
//! when the script ends (or calls `db:close()`), the copy goes back through `Device::write`,
//! which refuses if the file changed there meanwhile and backs up the one it replaces. A
//! statement that destroys data (`db::guard::warnings`) runs only once the user says yes. In a
//! trial nothing is changed: `db:exec` says what it would run.

use super::*;
use crate::db::{guard, Backup, Cell, Opts, Query, Session};
use std::path::PathBuf;

/// Rows fetched at a time.
const PAGE: usize = 500;

/// A changed copy of a database on a phone or server, to be written back.
struct Copy {
    path: String,
    local: PathBuf,
    /// The file's version when it was copied: writing back is refused if it's changed since.
    version: String,
}

/// One database a script opened.
struct Open {
    /// None once closed.
    s: Mutex<Option<Arc<dyn Session>>>,
    /// The database's path on the script's device.
    path: String,
    write: bool,
    /// Something was changed, so a copy goes back and the change is counted.
    dirty: AtomicBool,
    copy: Option<Copy>,
}

/// The databases a script opened to change, which `finish` writes back.
#[derive(Default, Clone)]
pub(super) struct Opened(Arc<Mutex<Vec<Arc<Open>>>>);

/// What `ferry.db` needs from the run.
pub(super) struct Ctx {
    pub(super) dev: Arc<Device>,
    pub(super) stop: &'static AtomicBool,
    pub(super) changed: Changed,
    pub(super) pretend: Option<Arc<Pretend>>,
    pub(super) ask: Asker,
    pub(super) opened: Opened,
}

/// `ferry.db(path [, {write = true}])`: opens the database file at `path` on the script's device.
pub(super) fn open_fn(lua: &Lua, cx: Arc<Ctx>) -> mlua::Result<mlua::Function> {
    func(lua, move |lua, (path, opts): (String, Option<Table>)| {
        let write = match &opts {
            Some(o) => o.get::<Option<bool>>("write")?.unwrap_or(false),
            None => false,
        };
        let e = cx
            .dev
            .stat(&path)
            .map_err(fail)?
            .ok_or_else(|| fail(format!("No such file: {path}")))?;
        if e.dir {
            return Err(fail(format!("{path} is a folder, not a database.")));
        }
        let mac = cx.dev.kind() == "mac";
        // A trial changes nothing, so it reads.
        let write = write && cx.pretend.is_none();
        let (local, copy) = if mac {
            (crate::platform::native(&path), None)
        } else {
            let local = crate::files::local_copy(&cx.dev, false, &path).map_err(fail)?;
            let version = cx
                .dev
                .version(&path)
                .map_err(fail)?
                .ok_or_else(|| fail(format!("No such file: {path}")))?;
            let copy = write.then(|| Copy {
                path: path.clone(),
                local: local.clone(),
                version,
            });
            (local, copy)
        };
        let s: Arc<dyn Session> = if write {
            let backup = mac.then(|| backup(cx.dev.clone()));
            Arc::from(
                crate::db::open_file(
                    &local,
                    Opts {
                        allow: true,
                        backup,
                        via: None,
                    },
                )
                .map_err(fail)?,
            )
        } else {
            Arc::from(crate::db::open_read_only(&local).map_err(fail)?)
        };
        let open = Arc::new(Open {
            s: Mutex::new(Some(s)),
            path,
            write,
            dirty: AtomicBool::new(false),
            copy,
        });
        if write {
            cx.opened
                .0
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(open.clone());
        }
        handle(lua, cx.clone(), open)
    })
}

/// How a database on the computer is backed up before its first change: as `db_connect` does it.
fn backup(dev: Arc<Device>) -> Backup {
    Arc::new(
        move |file: &std::path::Path,
              copy: &mut dyn FnMut(&std::path::Path) -> crate::db::Result<()>| {
            dev.backup_with(&crate::platform::app_path(file), |dest| {
                copy(dest).map_err(crate::device::DevError::Msg)
            })
            .map(|p| crate::platform::app_path(&p))
            .map_err(|e| e.to_string())
        },
    )
}

impl Open {
    fn session(&self) -> Result<Arc<dyn Session>, String> {
        self.s
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .ok_or_else(|| "This database is closed.".to_string())
    }
}

/// Before `sql` runs on a database open to change: what it destroys must be agreed to.
fn agreed(cx: &Ctx, o: &Open, sql: &str) -> Result<(), String> {
    let what = guard::warnings(sql);
    if !o.write || what.is_empty() {
        return Ok(());
    }
    let kept = if o.copy.is_some() {
        "The file there is backed up when the change goes back."
    } else {
        "The database is backed up first."
    };
    let q = format!(
        "The script wants to change {}: {} {kept} Run it?",
        device::basename(&o.path),
        what.join(" ")
    );
    match (cx.ask)(q, None, true)? {
        Some(_) => Ok(()),
        None => Err(format!("Not run, as you said: {}", what.join(" "))),
    }
}

/// The first statement of `sql`, cut short, for the trial's output.
fn short(sql: &str) -> String {
    let one: String = sql.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() > 80 {
        format!("{}…", one.chars().take(79).collect::<String>())
    } else {
        one
    }
}

/// The database's table: `query`, `exec`, `tables`, `quote` and `close`, called with `:`.
fn handle(lua: &Lua, cx: Arc<Ctx>, o: Arc<Open>) -> mlua::Result<Table> {
    let t = lua.create_table()?;
    let (c, q) = (cx.clone(), o.clone());
    t.set(
        "query",
        func(lua, move |lua, (_, sql): (Value, String)| {
            let s = q.session().map_err(fail)?;
            agreed(&c, &q, &sql).map_err(fail)?;
            let rows = query(lua, &*s, sql.clone(), c.stop);
            if q.write && !guard::reads(&sql) {
                q.dirty.store(true, Ordering::Relaxed);
            }
            rows
        })?,
    )?;
    let (c, q) = (cx.clone(), o.clone());
    t.set(
        "exec",
        func(lua, move |_, (_, sql): (Value, String)| {
            if let Some(p) = &c.pretend {
                p.act(Would::Sql(q.path.clone(), short(&sql)))?;
                return Ok(0);
            }
            if !q.write {
                return Err(fail(
                    "Open the database with ferry.db(path, {write = true}) to change it.",
                ));
            }
            let s = q.session().map_err(fail)?;
            agreed(&c, &q, &sql).map_err(fail)?;
            let changed = run(&*s, sql, c.stop).map_err(fail)?;
            if !q.dirty.swap(true, Ordering::Relaxed) {
                c.changed.fetch_add(1, Ordering::Relaxed);
            }
            Ok(changed)
        })?,
    )?;
    let q = o.clone();
    t.set(
        "tables",
        func(lua, move |lua, _: Value| {
            let s = q.session().map_err(fail)?;
            let mut out = Vec::new();
            for schema in s.tree(&[]).map_err(fail)? {
                for n in s.tree(std::slice::from_ref(&schema.name)).map_err(fail)? {
                    if n.kind == "table" || n.kind == "view" {
                        let e = lua.create_table()?;
                        e.set("schema", schema.name.as_str())?;
                        e.set("name", n.name)?;
                        e.set("kind", n.kind)?;
                        out.push(e);
                    }
                }
            }
            lua.create_sequence_from(out)
        })?,
    )?;
    t.set(
        "quote",
        func(lua, move |_, (_, v): (Value, Value)| {
            literal(&v).map_err(fail)
        })?,
    )?;
    let (c, q) = (cx, o);
    t.set(
        "close",
        func(lua, move |_, _: Value| {
            let s = q.s.lock().unwrap_or_else(|e| e.into_inner()).take();
            drop(s);
            c.opened
                .0
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .retain(|x| !Arc::ptr_eq(x, &q));
            write_back(&c, &q).map_err(fail)
        })?,
    )?;
    lua.load(LIFT).set_name("ferry.db").call(t)
}

/// A Lua value as an SQL literal: nil and `ferry.null` as NULL, numbers and booleans as
/// numbers, strings as quoted text (or a blob, X'…', when they aren't UTF-8).
fn literal(v: &Value) -> Result<String, String> {
    Ok(match v {
        Value::Nil => "NULL".into(),
        v if *v == config::null() => "NULL".into(),
        Value::Boolean(b) => (*b as i32).to_string(),
        Value::Integer(i) => i.to_string(),
        Value::Number(n) if n.is_finite() => format!("{n:?}"),
        Value::Number(_) => return Err("SQL has no infinite or NaN numbers.".into()),
        Value::String(s) => match s.to_str() {
            Ok(t) => format!("'{}'", t.replace('\'', "''")),
            Err(_) => {
                let hex: String = s.as_bytes().iter().map(|b| format!("{b:02X}")).collect();
                format!("X'{hex}'")
            }
        },
        other => return Err(format!("A {} can't go into SQL.", other.type_name())),
    })
}

/// Runs `sql`, a statement that changes something, to its end; gives how many rows it changed.
fn run(s: &dyn Session, sql: String, stop: &AtomicBool) -> Result<i64, String> {
    stopped(stop)?;
    let opened = s.open(
        Query::Sql {
            sql,
            confirmed: true,
        },
        1,
    )?;
    if let Some(c) = opened.cursor {
        s.close_cursor(c);
    }
    Ok(opened.changed.map_or(0, |n| n as i64))
}

/// Writes a changed copy back to its phone or server.
fn write_back(cx: &Ctx, o: &Open) -> Result<(), String> {
    let Some(copy) = &o.copy else {
        return Ok(());
    };
    if !o.dirty.load(Ordering::Relaxed) {
        return Ok(());
    }
    // A whole copy through SQLite's backup, so changes still in its WAL file go too.
    let whole = copy.local.with_extension("whole");
    let _ = std::fs::remove_file(&whole);
    let made = (|| -> rusqlite::Result<()> {
        let from = rusqlite::Connection::open_with_flags(
            &copy.local,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        let mut to = rusqlite::Connection::open(&whole)?;
        let b = rusqlite::backup::Backup::new(&from, &mut to)?;
        b.run_to_completion(1024, std::time::Duration::ZERO, None)?;
        Ok(())
    })();
    let done = made
        .map_err(|e| format!("Can't read the changed copy of {}: {e}", copy.path))
        .and_then(|()| {
            cx.dev
                .write_from(&copy.path, &whole, Some(&copy.version), false)
                .map(drop)
                .map_err(|e| format!("The changes to {} weren't written back: {e}", copy.path))
        });
    let _ = std::fs::remove_file(&whole);
    done
}

/// When the script ends: each database's copy that changed goes back to its phone or server.
/// The first failure is given; the others still go.
pub(super) fn finish(cx: &Ctx) -> Result<(), String> {
    let all = std::mem::take(&mut *cx.opened.0.lock().unwrap_or_else(|e| e.into_inner()));
    let mut first = None;
    for o in all {
        drop(o.s.lock().unwrap_or_else(|e| e.into_inner()).take());
        if let Err(e) = write_back(cx, &o) {
            first.get_or_insert(e);
        }
    }
    first.map_or(Ok(()), Err)
}

/// Runs `sql` and gives every row, each a table by column name. Stop cancels it.
fn query(lua: &Lua, s: &dyn Session, sql: String, stop: &AtomicBool) -> mlua::Result<Table> {
    let done = AtomicBool::new(false);
    std::thread::scope(|sc| {
        // Stop reaches a query that's still running, not only the script between pages.
        sc.spawn(|| {
            while !done.load(Ordering::Relaxed) {
                if stop.load(Ordering::Relaxed) {
                    s.cancel();
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        });
        let r = rows(lua, s, sql, stop);
        done.store(true, Ordering::Relaxed);
        r
    })
}

fn rows(lua: &Lua, s: &dyn Session, sql: String, stop: &AtomicBool) -> mlua::Result<Table> {
    let opened = s
        .open(
            Query::Sql {
                sql,
                confirmed: true,
            },
            PAGE,
        )
        .map_err(fail)?;
    let out = lua.create_table()?;
    let Some(cursor) = opened.cursor else {
        return Ok(out);
    };
    let names: Vec<String> = opened.columns.iter().map(|c| c.name.clone()).collect();
    let r = (|| {
        let mut page = opened.page;
        let mut n: u64 = 0;
        loop {
            stopped(stop).map_err(fail)?;
            for row in page.rows {
                let t = lua.create_table()?;
                for (col, (cell, name)) in row.into_iter().zip(&names).enumerate() {
                    t.set(name.as_str(), value(lua, s, cursor, n, col, cell)?)?;
                }
                out.push(t)?;
                n += 1;
            }
            if page.done {
                return Ok(out);
            }
            page = s.fetch(cursor, PAGE).map_err(fail)?;
        }
    })();
    s.close_cursor(cursor);
    r
}

/// A cell as Lua has it: NULL is `ferry.null`, numbers are numbers, text and bytes are strings
/// (whole, not as cut for the grid).
fn value(
    lua: &Lua,
    s: &dyn Session,
    cursor: u32,
    row: u64,
    col: usize,
    cell: Cell,
) -> mlua::Result<Value> {
    Ok(match cell {
        Cell::Null => config::null(),
        Cell::Int { v } => match v.parse::<i64>() {
            Ok(i) => Value::Integer(i),
            Err(_) => Value::String(lua.create_string(&v)?),
        },
        Cell::Float { v } => match v.parse::<f64>() {
            Ok(f) => Value::Number(f),
            Err(_) => Value::String(lua.create_string(&v)?),
        },
        Cell::Text { v, len: None } => Value::String(lua.create_string(&v)?),
        Cell::Text { .. } | Cell::Bytes { .. } => {
            let full = s.cell(cursor, row, col).map_err(fail)?;
            if full.cut {
                return Err(fail(format!(
                    "A value in row {} is bigger than {} MB, which is as much as a query gives.",
                    row + 1,
                    ferry_db_protocol::FULL_MAX / 1024 / 1024
                )));
            }
            match (full.text, full.base64) {
                (Some(t), _) => Value::String(lua.create_string(&t)?),
                (None, Some(b)) => {
                    use base64::Engine;
                    let bytes = base64::engine::general_purpose::STANDARD
                        .decode(b)
                        .map_err(fail)?;
                    Value::String(lua.create_string(&bytes)?)
                }
                (None, None) => Value::String(lua.create_string("")?),
            }
        }
    })
}
