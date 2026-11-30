//! `ferry.db`: a script reads an SQLite database, read-only, through the same `Session` as the
//! Databases view. A file on a phone or server is copied to the computer first, and the copy is
//! read. Nothing here can change a database.

use super::*;
use crate::db::{Cell, Query, Session};

/// Rows fetched at a time.
const PAGE: usize = 500;

/// `ferry.db(path)`: opens the database file at `path` on the script's device.
pub(super) fn open_fn(
    lua: &Lua,
    dev: Arc<Device>,
    stop: &'static AtomicBool,
) -> mlua::Result<mlua::Function> {
    func(lua, move |lua, path: String| {
        let e = dev
            .stat(&path)
            .map_err(fail)?
            .ok_or_else(|| fail(format!("No such file: {path}")))?;
        if e.dir {
            return Err(fail(format!("{path} is a folder, not a database.")));
        }
        let local = crate::files::local_copy(&dev, dev.kind() == "mac", &path).map_err(fail)?;
        let s: Arc<dyn Session> = Arc::from(crate::db::open_read_only(&local).map_err(fail)?);
        handle(lua, s, stop)
    })
}

/// The database's table: `query` and `tables`, called with `:`.
fn handle(lua: &Lua, s: Arc<dyn Session>, stop: &'static AtomicBool) -> mlua::Result<Table> {
    let t = lua.create_table()?;
    let q = s.clone();
    t.set(
        "query",
        func(lua, move |lua, (_, sql): (Value, String)| {
            query(lua, &*q, sql, stop)
        })?,
    )?;
    t.set(
        "tables",
        func(lua, move |lua, _: Value| {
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
    lua.load(LIFT).set_name("ferry.db").call(t)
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
                confirmed: false,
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
