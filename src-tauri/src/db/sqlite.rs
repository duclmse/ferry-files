//! SQLite, through rusqlite. Each session has a thread of its own that owns the `Connection` and
//! does the session's work in turn, sent to it over a channel: a rusqlite `Statement` borrows its
//! connection, so a query's results being read a page at a time stay on that thread.
//!
//! Sessions are read-only: the file is opened with `SQLITE_OPEN_READ_ONLY`, so SQLite itself
//! refuses changes, whatever the UI lets through.
//!
//! A table is paged by its key (the rowid, or a WITHOUT ROWID table's primary key), each page a
//! query of its own that starts after the last row of the one before, so between pages nothing
//! holds the database. Sorted by another column, or a view, it's paged by OFFSET. SQL as typed is
//! read straight from its statement, a page at a time; while such results aren't finished, the
//! statement keeps a read transaction open, which in a database without WAL makes other programs
//! wait to write. So unfinished results are let go of after `IDLE` without being read.

use super::{
    Cell, Column, ColumnInfo, Driver, DriverInfo, Field, ForeignKey, Full, IndexInfo, Node, Opened,
    Page, Query, Result, Session, Sort, Structure, TableRef,
};
use rusqlite::types::{Value, ValueRef};
use rusqlite::{Connection, ErrorCode, InterruptHandle, OpenFlags, Statement};
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

/// How long unfinished results of typed SQL are kept without being read.
const IDLE: Duration = Duration::from_secs(120);
/// The most bytes of cut values a cursor keeps from its last page, for `cell`.
const KEEP_MAX: usize = 64 * 1024 * 1024;

pub(crate) struct Sqlite;

impl Driver for Sqlite {
    fn info(&self) -> DriverInfo {
        DriverInfo {
            name: "sqlite",
            title: "SQLite",
            fields: vec![Field {
                key: "path",
                label: "File",
                kind: "file",
                default: "",
                choices: vec![],
            }],
        }
    }

    fn connect(&self, fields: &HashMap<String, String>) -> Result<Box<dyn Session>> {
        let path = fields
            .get("path")
            .filter(|p| !p.is_empty())
            .ok_or("Choose the database file.")?;
        Ok(Box::new(SqliteSession::open(&crate::platform::native(
            path,
        ))?))
    }
}

type Job = Box<dyn FnOnce(&mut Worker<'_>) + Send>;

pub(crate) struct SqliteSession {
    jobs: mpsc::Sender<Job>,
    interrupt: InterruptHandle,
    /// Set by `cancel`: the worker then lets go of unfinished results, since SQLite would
    /// otherwise stop every statement after them too (see `Worker::settle`).
    cancelled: Arc<AtomicBool>,
}

impl SqliteSession {
    pub(crate) fn open(path: &Path) -> Result<SqliteSession> {
        if !path.is_file() {
            return Err(format!("There's no file at {}.", path.display()));
        }
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(plain)?;
        // Another program writing: wait for it a little, rather than fail at once.
        conn.busy_timeout(Duration::from_secs(5)).map_err(plain)?;
        // Reading the schema is the first thing that finds a file isn't a database.
        conn.query_row("SELECT count(*) FROM sqlite_schema", [], |_| Ok(()))
            .map_err(plain)?;
        let interrupt = conn.get_interrupt_handle();
        let cancelled = Arc::new(AtomicBool::new(false));
        let (jobs, rx) = mpsc::channel::<Job>();
        let flag = cancelled.clone();
        std::thread::Builder::new()
            .name("sqlite session".into())
            .spawn(move || serve(conn, rx, flag))
            .map_err(|e| format!("Can't start reading the database: {e}"))?;
        Ok(SqliteSession {
            jobs,
            interrupt,
            cancelled,
        })
    }

    /// Runs `f` on the session's thread and waits for its answer.
    fn ask<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Worker<'_>) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let (tx, rx) = mpsc::sync_channel(1);
        let job: Job = Box::new(move |w: &mut Worker<'_>| {
            let _ = tx.send(f(w));
        });
        let gone = || "The database was closed. Open it again.".to_string();
        self.jobs.send(job).map_err(|_| gone())?;
        rx.recv().map_err(|_| gone())?
    }
}

impl Session for SqliteSession {
    fn tree(&self, at: &[String]) -> Result<Vec<Node>> {
        let at = at.to_vec();
        self.ask(move |w| w.tree(&at))
    }

    fn structure(&self, table: &TableRef) -> Result<Structure> {
        let t = table.clone();
        self.ask(move |w| w.structure(&t))
    }

    fn count(&self, table: &TableRef) -> Result<u64> {
        let from = from(table);
        self.ask(move |w| {
            w.conn
                .query_row(&format!("SELECT count(*) FROM {from}"), [], |r| {
                    r.get::<_, i64>(0)
                })
                .map(|n| n as u64)
                .map_err(plain)
        })
    }

    fn open(&self, query: Query, rows: usize) -> Result<Opened> {
        self.ask(move |w| {
            let t0 = Instant::now();
            let mut o = match query {
                Query::Sql { sql } => w.open_sql(&sql, rows),
                Query::Table {
                    table,
                    sort,
                    filter,
                } => w.open_table(&table, sort, filter, rows),
            }?;
            o.ms = t0.elapsed().as_millis() as u64;
            Ok(o)
        })
    }

    fn fetch(&self, cursor: u32, rows: usize) -> Result<Page> {
        self.ask(move |w| w.fetch(cursor, rows))
    }

    fn close_cursor(&self, cursor: u32) {
        let _ = self.ask(move |w| {
            w.cursors.remove(&cursor);
            Ok(())
        });
    }

    fn cell(&self, cursor: u32, row: u64, col: usize) -> Result<Full> {
        self.ask(move |w| w.cell(cursor, row, col))
    }

    fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        self.interrupt.interrupt();
    }
}

/// The session's thread: does each job in turn until the session is dropped.
fn serve(conn: Connection, rx: mpsc::Receiver<Job>, cancelled: Arc<AtomicBool>) {
    let mut w = Worker {
        conn: &conn,
        cursors: HashMap::new(),
        next: 0,
        cancelled,
    };
    loop {
        match rx.recv_timeout(Duration::from_secs(15)) {
            Ok(job) => {
                w.settle();
                job(&mut w);
                w.settle();
            }
            Err(mpsc::RecvTimeoutError::Timeout) => w.let_go_idle(),
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    // The statements go before the connection they borrow.
    drop(w);
}

struct Worker<'c> {
    conn: &'c Connection,
    cursors: HashMap<u32, Cursor<'c>>,
    next: u32,
    cancelled: Arc<AtomicBool>,
}

enum Cursor<'c> {
    Sql(SqlCursor<'c>),
    Table(TableCursor),
}

/// Typed SQL's results, read from its statement as they're asked for.
struct SqlCursor<'c> {
    stmt: Statement<'c>,
    width: usize,
    /// Rows read so far.
    rows: u64,
    done: bool,
    /// Why the rest can't be read, when the statement was let go of before the end.
    stopped: Option<&'static str>,
    used: Instant,
    kept: Kept,
}

/// A table's rows, a page per query.
struct TableCursor {
    plan: Plan,
    /// The key of the last row read, for the next page by key.
    after: Option<Vec<Value>>,
    rows: u64,
    done: bool,
    /// The key of each row read, for `cell` (empty when the plan has no key).
    keys: Vec<Vec<Value>>,
    kept: Kept,
}

/// The whole values of the cut cells of a cursor's last page, by (row, column).
#[derive(Default)]
struct Kept {
    values: HashMap<(u64, usize), Value>,
    bytes: usize,
    /// Some were too big to keep.
    full: bool,
}

impl Kept {
    fn clear(&mut self) {
        *self = Kept::default();
    }

    fn keep(&mut self, row: u64, col: usize, v: ValueRef<'_>) {
        let len = match v {
            ValueRef::Text(b) | ValueRef::Blob(b) => b.len(),
            _ => return,
        };
        if self.bytes + len > KEEP_MAX {
            self.full = true;
            return;
        }
        self.bytes += len;
        self.values.insert((row, col), owned(v));
    }

    fn get(&self, row: u64, col: usize) -> Result<Full> {
        match self.values.get(&(row, col)) {
            Some(v) => Ok(full(v.into())),
            None if self.full => Err(
                "That value was too big to keep with the results. Run a query for that row alone to see it whole."
                    .into(),
            ),
            None => Err("That value isn't held any more. Run the query again to see it.".into()),
        }
    }
}

/// How a table is read.
#[derive(Clone, Debug, PartialEq)]
struct Plan {
    /// `"schema"."table"`.
    from: String,
    /// Its key, quoted: `rowid`, or the primary key's columns. Empty for a view.
    key: Vec<String>,
    filter: Option<String>,
    sort: Option<Sort>,
}

impl Plan {
    fn by_key(&self) -> bool {
        !self.key.is_empty() && self.sort.is_none()
    }

    fn filter_and(&self, more: Option<String>) -> String {
        let parts: Vec<String> = self
            .filter
            .iter()
            .map(|f| format!("({f})"))
            .chain(more)
            .collect();
        if parts.is_empty() {
            String::new()
        } else {
            format!(" WHERE {}", parts.join(" AND "))
        }
    }

    /// The query for the next page and its parameters (the last key, the page size, the offset).
    fn page_sql(&self, after: Option<&[Value]>, rows: u64, n: usize) -> (String, Vec<Value>) {
        let keys = self.key.join(", ");
        let select = if keys.is_empty() {
            "*".to_string()
        } else {
            format!("{keys}, *")
        };
        let mut params: Vec<Value> = Vec::new();
        if self.by_key() {
            let after = after.map(|a| {
                params.extend(a.iter().cloned());
                let marks = vec!["?"; a.len()].join(", ");
                format!("({keys}) > ({marks})")
            });
            params.push(Value::Integer(n as i64));
            let sql = format!(
                "SELECT {select} FROM {}{} ORDER BY {keys} LIMIT ?",
                self.from,
                self.filter_and(after)
            );
            (sql, params)
        } else {
            let mut order: Vec<String> = Vec::new();
            if let Some(s) = &self.sort {
                order.push(format!(
                    "{}{}",
                    quote(&s.column),
                    if s.desc { " DESC" } else { "" }
                ));
            }
            order.extend(self.key.iter().cloned());
            let order = if order.is_empty() {
                String::new()
            } else {
                format!(" ORDER BY {}", order.join(", "))
            };
            params.push(Value::Integer(n as i64));
            params.push(Value::Integer(rows as i64));
            let sql = format!(
                "SELECT {select} FROM {}{}{order} LIMIT ? OFFSET ?",
                self.from,
                self.filter_and(None)
            );
            (sql, params)
        }
    }
}

impl<'c> Worker<'c> {
    /// After Cancel, lets go of unfinished results: while a statement is part-read, SQLite stops
    /// every new statement too, until none is left running.
    fn settle(&mut self) {
        if self.cancelled.swap(false, Ordering::SeqCst) {
            for c in self.cursors.values_mut() {
                if let Cursor::Sql(s) = c {
                    s.stop(
                        "These results were stopped by Cancel. Run the query again for the rest.",
                    );
                }
            }
        }
    }

    fn let_go_idle(&mut self) {
        for c in self.cursors.values_mut() {
            if let Cursor::Sql(s) = c {
                if s.used.elapsed() >= IDLE {
                    s.stop("These results were let go of after two minutes unread, so the database wasn't held. Run the query again for the rest.");
                }
            }
        }
    }

    fn tree(&self, at: &[String]) -> Result<Vec<Node>> {
        match at {
            [] => {
                let mut st = self
                    .conn
                    .prepare(
                        "SELECT name FROM pragma_database_list WHERE name != 'temp' ORDER BY seq",
                    )
                    .map_err(plain)?;
                let names = st
                    .query_map([], |r| r.get::<_, String>(0))
                    .map_err(plain)?
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .map_err(plain)?;
                Ok(names
                    .into_iter()
                    .map(|name| Node {
                        name,
                        kind: "schema",
                        detail: String::new(),
                        leaf: false,
                    })
                    .collect())
            }
            [schema] => {
                let sql = format!(
                    "SELECT name, type FROM {}.sqlite_schema WHERE type IN ('table', 'view') \
                     ORDER BY name LIKE 'sqlite\\_%' ESCAPE '\\', name COLLATE NOCASE",
                    quote(schema)
                );
                let mut st = self.conn.prepare(&sql).map_err(plain)?;
                let rows = st
                    .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
                    .map_err(plain)?
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .map_err(plain)?;
                Ok(rows
                    .into_iter()
                    .map(|(name, kind)| Node {
                        name,
                        kind: if kind == "view" { "view" } else { "table" },
                        detail: String::new(),
                        leaf: false,
                    })
                    .collect())
            }
            [schema, table] => {
                let t = TableRef {
                    schema: schema.clone(),
                    name: table.clone(),
                };
                let mut nodes: Vec<Node> = self
                    .columns(&t)?
                    .into_iter()
                    .map(|c| {
                        let mut detail = c.decl;
                        if c.pk > 0 {
                            detail = format!("{detail} · key")
                                .trim_start_matches(" · ")
                                .to_string();
                        }
                        Node {
                            name: c.name,
                            kind: "column",
                            detail,
                            leaf: true,
                        }
                    })
                    .collect();
                nodes.extend(self.indexes(&t)?.into_iter().map(|i| Node {
                    name: i.name,
                    kind: "index",
                    detail: i.columns.join(", "),
                    leaf: true,
                }));
                let sql = format!(
                    "SELECT name FROM {}.sqlite_schema WHERE type = 'trigger' AND tbl_name = ?1 ORDER BY name",
                    quote(schema)
                );
                let mut st = self.conn.prepare(&sql).map_err(plain)?;
                let triggers = st
                    .query_map([table], |r| r.get::<_, String>(0))
                    .map_err(plain)?
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .map_err(plain)?;
                nodes.extend(triggers.into_iter().map(|name| Node {
                    name,
                    kind: "trigger",
                    detail: String::new(),
                    leaf: true,
                }));
                Ok(nodes)
            }
            _ => Ok(Vec::new()),
        }
    }

    fn columns(&self, t: &TableRef) -> Result<Vec<ColumnInfo>> {
        let mut st = self
            .conn
            .prepare(
                "SELECT name, type, \"notnull\", dflt_value, pk FROM pragma_table_info(?1, ?2) ORDER BY cid",
            )
            .map_err(plain)?;
        let cols = st
            .query_map([&t.name, &t.schema], |r| {
                Ok(ColumnInfo {
                    name: r.get(0)?,
                    decl: r.get(1)?,
                    not_null: r.get::<_, i64>(2)? != 0,
                    default: r.get(3)?,
                    pk: r.get::<_, i64>(4)? as u32,
                })
            })
            .map_err(plain)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(plain)?;
        if cols.is_empty() {
            return Err(format!(
                "There's no table or view called “{}” any more.",
                t.name
            ));
        }
        Ok(cols)
    }

    fn indexes(&self, t: &TableRef) -> Result<Vec<IndexInfo>> {
        let mut st = self
            .conn
            .prepare("SELECT name, \"unique\", origin FROM pragma_index_list(?1, ?2) ORDER BY seq")
            .map_err(plain)?;
        let list = st
            .query_map([&t.name, &t.schema], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)? != 0,
                    r.get::<_, String>(2)?,
                ))
            })
            .map_err(plain)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(plain)?;
        let mut cols = self
            .conn
            .prepare("SELECT coalesce(name, '(expression)') FROM pragma_index_info(?1, ?2) ORDER BY seqno")
            .map_err(plain)?;
        list.into_iter()
            .map(|(name, unique, origin)| {
                let columns = cols
                    .query_map([&name, &t.schema], |r| r.get::<_, String>(0))
                    .map_err(plain)?
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .map_err(plain)?;
                Ok(IndexInfo {
                    name,
                    unique,
                    columns,
                    origin,
                })
            })
            .collect()
    }

    /// "table" or "view", and whether it has a rowid.
    fn kind(&self, t: &TableRef) -> Result<(&'static str, bool)> {
        self.conn
            .query_row(
                "SELECT type, wr FROM pragma_table_list WHERE schema = ?1 AND name = ?2",
                [&t.schema, &t.name],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? != 0)),
            )
            .map(|(kind, without_rowid)| {
                if kind == "view" {
                    ("view", false)
                } else {
                    ("table", !without_rowid)
                }
            })
            .map_err(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => {
                    format!("There's no table or view called “{}” any more.", t.name)
                }
                e => plain(e),
            })
    }

    fn structure(&self, t: &TableRef) -> Result<Structure> {
        let (kind, rowid) = self.kind(t)?;
        let columns = self.columns(t)?;
        let indexes = self.indexes(t)?;
        let mut st = self
            .conn
            .prepare("SELECT id, \"table\", \"from\", \"to\" FROM pragma_foreign_key_list(?1, ?2) ORDER BY id, seq")
            .map_err(plain)?;
        let mut foreign: Vec<(i64, ForeignKey)> = Vec::new();
        let rows = st
            .query_map([&t.name, &t.schema], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                ))
            })
            .map_err(plain)?;
        for row in rows {
            let (id, table, from, to) = row.map_err(plain)?;
            match foreign.last_mut() {
                Some((last, fk)) if *last == id => {
                    fk.from.push(from);
                    fk.to.extend(to);
                }
                _ => foreign.push((
                    id,
                    ForeignKey {
                        from: vec![from],
                        table,
                        to: to.into_iter().collect(),
                    },
                )),
            }
        }
        let sql = format!(
            "SELECT sql FROM {}.sqlite_schema WHERE tbl_name = ?1 AND sql IS NOT NULL \
             ORDER BY type NOT IN ('table', 'view'), type, name",
            quote(&t.schema)
        );
        let mut st = self.conn.prepare(&sql).map_err(plain)?;
        let create = st
            .query_map([&t.name], |r| r.get::<_, String>(0))
            .map_err(plain)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(plain)?;
        Ok(Structure {
            kind,
            columns,
            indexes,
            foreign: foreign.into_iter().map(|(_, fk)| fk).collect(),
            create,
            rowid,
        })
    }

    fn add(&mut self, c: Cursor<'c>) -> u32 {
        self.next += 1;
        self.cursors.insert(self.next, c);
        self.next
    }

    fn open_sql(&mut self, sql: &str, n: usize) -> Result<Opened> {
        if sql.trim().is_empty() {
            return Err("There's no SQL to run.".into());
        }
        let mut stmt = self.conn.prepare(sql).map_err(|e| plain_in(e, sql))?;
        let width = stmt.column_count();
        if width == 0 {
            stmt.raw_execute().map_err(|e| plain_in(e, sql))?;
            let changed = (!stmt.readonly()).then(|| self.conn.changes());
            return Ok(Opened {
                cursor: None,
                columns: Vec::new(),
                page: Page {
                    rows: Vec::new(),
                    done: true,
                },
                changed,
                paging: None,
                ms: 0,
            });
        }
        let columns = stmt
            .columns()
            .into_iter()
            .map(|c| Column {
                name: c.name().to_string(),
                decl: c.decl_type().map(str::to_string),
            })
            .collect();
        let mut c = SqlCursor {
            stmt,
            width,
            rows: 0,
            done: false,
            stopped: None,
            used: Instant::now(),
            kept: Kept::default(),
        };
        let page = c.fetch(n)?;
        let cursor = self.add(Cursor::Sql(c));
        Ok(Opened {
            cursor: Some(cursor),
            columns,
            page,
            changed: None,
            paging: None,
            ms: 0,
        })
    }

    fn open_table(
        &mut self,
        t: &TableRef,
        sort: Option<Sort>,
        filter: Option<String>,
        n: usize,
    ) -> Result<Opened> {
        let (_, rowid) = self.kind(t)?;
        let cols = self.columns(t)?;
        if let Some(s) = &sort {
            if !cols.iter().any(|c| c.name == s.column) {
                return Err(format!("There's no column called “{}”.", s.column));
            }
        }
        let key = if rowid {
            // The rowid by a name no column has taken.
            ["rowid", "_rowid_", "oid"]
                .into_iter()
                .find(|k| !cols.iter().any(|c| c.name.eq_ignore_ascii_case(k)))
                .map(|k| vec![k.to_string()])
                .unwrap_or_default()
        } else {
            let mut pk: Vec<&ColumnInfo> = cols.iter().filter(|c| c.pk > 0).collect();
            pk.sort_by_key(|c| c.pk);
            pk.into_iter().map(|c| quote(&c.name)).collect()
        };
        let plan = Plan {
            from: from(t),
            key,
            filter: filter.filter(|f| !f.trim().is_empty()),
            sort,
        };
        let mut c = TableCursor {
            plan,
            after: None,
            rows: 0,
            done: false,
            keys: Vec::new(),
            kept: Kept::default(),
        };
        let (page, columns) = c.fetch(self.conn, n)?;
        let paging = Some(if c.plan.by_key() { "key" } else { "offset" });
        let cursor = self.add(Cursor::Table(c));
        Ok(Opened {
            cursor: Some(cursor),
            columns,
            page,
            changed: None,
            paging,
            ms: 0,
        })
    }

    fn fetch(&mut self, cursor: u32, n: usize) -> Result<Page> {
        let conn = self.conn;
        match self.cursors.get_mut(&cursor) {
            Some(Cursor::Sql(c)) => c.fetch(n),
            Some(Cursor::Table(c)) => c.fetch(conn, n).map(|(page, _)| page),
            None => Err(gone_cursor()),
        }
    }

    fn cell(&mut self, cursor: u32, row: u64, col: usize) -> Result<Full> {
        match self.cursors.get(&cursor) {
            Some(Cursor::Sql(c)) => c.kept.get(row, col),
            Some(Cursor::Table(c)) => match c.keys.get(row as usize) {
                Some(key) if !key.is_empty() => {
                    let p = &c.plan;
                    let marks = vec!["?"; key.len()].join(", ");
                    let sql = format!(
                        "SELECT * FROM {} WHERE ({}) = ({marks})",
                        p.from,
                        p.key.join(", ")
                    );
                    self.conn
                        .query_row(&sql, rusqlite::params_from_iter(key.iter()), |r| {
                            Ok(full(r.get_ref(col)?))
                        })
                        .map_err(|e| match e {
                            rusqlite::Error::QueryReturnedNoRows => {
                                "That row isn't there any more.".to_string()
                            }
                            e => plain(e),
                        })
                }
                _ => c.kept.get(row, col),
            },
            None => Err(gone_cursor()),
        }
    }
}

impl SqlCursor<'_> {
    fn fetch(&mut self, n: usize) -> Result<Page> {
        self.used = Instant::now();
        if let Some(why) = self.stopped {
            return Err(why.into());
        }
        self.kept.clear();
        let mut out = Vec::new();
        if self.done {
            return Ok(Page {
                rows: out,
                done: true,
            });
        }
        let mut rows = self.stmt.raw_query();
        while out.len() < n {
            match rows.next().map_err(plain)? {
                Some(r) => {
                    let at = self.rows + out.len() as u64;
                    out.push(read_row(r, 0, self.width, at, &mut self.kept).map_err(plain)?);
                }
                None => {
                    // Finished: `Rows` has reset the statement, which holds nothing now.
                    self.done = true;
                    break;
                }
            }
        }
        if !self.done {
            // Dropping `rows` would reset the statement and lose the rest; forgetting it keeps
            // the statement where it is, for the next page (`raw_query` doesn't reset).
            std::mem::forget(rows);
        }
        self.rows += out.len() as u64;
        Ok(Page {
            rows: out,
            done: self.done,
        })
    }

    /// Lets go of the statement's place, so it holds nothing, and says why for the next fetch.
    fn stop(&mut self, why: &'static str) {
        if !self.done && self.stopped.is_none() {
            drop(self.stmt.raw_query());
            self.stopped = Some(why);
        }
    }
}

impl TableCursor {
    fn fetch(&mut self, conn: &Connection, n: usize) -> Result<(Page, Vec<Column>)> {
        self.kept.clear();
        if self.done {
            return Ok((
                Page {
                    rows: Vec::new(),
                    done: true,
                },
                Vec::new(),
            ));
        }
        let (sql, params) = self.plan.page_sql(self.after.as_deref(), self.rows, n);
        let mut st = conn.prepare_cached(&sql).map_err(|e| plain_in(e, &sql))?;
        let nkey = self.plan.key.len();
        let columns: Vec<Column> = st
            .columns()
            .skip(nkey)
            .map(|c| Column {
                name: c.name().to_string(),
                decl: c.decl_type().map(str::to_string),
            })
            .collect();
        let width = st.column_count();
        let mut rows = st
            .query(rusqlite::params_from_iter(params.iter()))
            .map_err(plain)?;
        let mut out = Vec::new();
        while let Some(r) = rows.next().map_err(plain)? {
            let at = self.rows + out.len() as u64;
            out.push(read_row(r, nkey, width, at, &mut self.kept).map_err(plain)?);
            if nkey > 0 {
                let key = (0..nkey)
                    .map(|i| r.get_ref(i).map(owned))
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .map_err(plain)?;
                self.keys.push(key.clone());
                self.after = Some(key);
            }
        }
        self.rows += out.len() as u64;
        self.done = out.len() < n;
        Ok((
            Page {
                rows: out,
                done: self.done,
            },
            columns,
        ))
    }
}

/// A row's cells from column `skip` to `width`, keeping the whole of cut ones.
fn read_row(
    r: &rusqlite::Row<'_>,
    skip: usize,
    width: usize,
    at: u64,
    kept: &mut Kept,
) -> rusqlite::Result<Vec<Cell>> {
    (skip..width)
        .map(|i| {
            let v = r.get_ref(i)?;
            let c = cell(v);
            if c.is_cut() {
                kept.keep(at, i - skip, v);
            }
            Ok(c)
        })
        .collect()
}

fn cell(v: ValueRef<'_>) -> Cell {
    match v {
        ValueRef::Null => Cell::Null,
        ValueRef::Integer(i) => Cell::int(i),
        ValueRef::Real(f) => Cell::float(f),
        ValueRef::Text(b) => Cell::text(&String::from_utf8_lossy(b)),
        ValueRef::Blob(b) => Cell::bytes(b),
    }
}

fn full(v: ValueRef<'_>) -> Full {
    match v {
        ValueRef::Null => Full::text(""),
        ValueRef::Integer(i) => Full::text(&i.to_string()),
        ValueRef::Real(f) => match Cell::float(f) {
            Cell::Float { v } => Full::text(&v),
            _ => unreachable!(),
        },
        ValueRef::Text(b) => Full::text(&String::from_utf8_lossy(b)),
        ValueRef::Blob(b) => Full::bytes(b),
    }
}

/// A value as it is, kept past its row.
fn owned(v: ValueRef<'_>) -> Value {
    match v {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(i) => Value::Integer(i),
        ValueRef::Real(f) => Value::Real(f),
        ValueRef::Text(b) => Value::Text(String::from_utf8_lossy(b).into_owned()),
        ValueRef::Blob(b) => Value::Blob(b.to_vec()),
    }
}

fn from(t: &TableRef) -> String {
    format!("{}.{}", quote(&t.schema), quote(&t.name))
}

/// A name as SQL: in double quotes, any inside doubled.
fn quote(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn gone_cursor() -> String {
    "These results were closed. Run the query again.".into()
}

/// SQLite's error in plain words where it has a common cause.
fn plain(e: rusqlite::Error) -> String {
    match e.sqlite_error_code() {
        Some(ErrorCode::OperationInterrupted) => "Stopped.".into(),
        Some(ErrorCode::ReadOnly) => {
            "This database is open read-only, so it can't be changed here.".into()
        }
        Some(ErrorCode::NotADatabase) => "That file isn't an SQLite database.".into(),
        Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => {
            "Another program is changing the database. Try again in a moment.".into()
        }
        Some(ErrorCode::CannotOpen) => {
            "Can't open the database file. Check that Ferry may read it and the folder it's in."
                .into()
        }
        _ => match e {
            rusqlite::Error::SqlInputError { msg, .. } => msg,
            rusqlite::Error::MultipleStatement => {
                "That's more than one statement. Run them one at a time, or with Run all.".into()
            }
            e => e.to_string(),
        },
    }
}

/// As `plain`, naming the line of `sql` a syntax error is on.
fn plain_in(e: rusqlite::Error, sql: &str) -> String {
    if let rusqlite::Error::SqlInputError { offset, .. } = &e {
        if *offset >= 0 {
            let at = (*offset as usize).min(sql.len());
            let line = sql.as_bytes()[..at].iter().filter(|&&b| b == b'\n').count() + 1;
            return format!("Line {line}: {}", plain(e));
        }
    }
    plain(e)
}

#[cfg(test)]
mod tests {
    use super::super::testdb::{self, LONG_BLOB, LONG_TEXT, NOTES, PNG, TAGS};
    use super::super::CUT;
    use super::*;

    fn session(t: &testdb::TestDb) -> SqliteSession {
        SqliteSession::open(&t.path).unwrap()
    }

    fn notes() -> TableRef {
        TableRef {
            schema: "main".into(),
            name: "notes".into(),
        }
    }

    fn tags() -> TableRef {
        TableRef {
            schema: "main".into(),
            name: "tags".into(),
        }
    }

    fn table(t: TableRef) -> Query {
        Query::Table {
            table: t,
            sort: None,
            filter: None,
        }
    }

    fn sql(s: &str) -> Query {
        Query::Sql { sql: s.into() }
    }

    fn int(c: &Cell) -> i64 {
        match c {
            Cell::Int { v } => v.parse().unwrap(),
            c => panic!("not an integer: {c:?}"),
        }
    }

    fn text(c: &Cell) -> &str {
        match c {
            Cell::Text { v, .. } => v,
            c => panic!("not text: {c:?}"),
        }
    }

    /// All the rows of a cursor, a page at a time, and how many pages it took.
    fn drain(s: &SqliteSession, o: Opened, n: usize) -> (Vec<Vec<Cell>>, usize) {
        let mut rows = o.page.rows;
        let mut pages = 1;
        let mut done = o.page.done;
        while !done {
            let p = s.fetch(o.cursor.unwrap(), n).unwrap();
            assert!(p.rows.len() <= n);
            rows.extend(p.rows);
            done = p.done;
            pages += 1;
        }
        (rows, pages)
    }

    #[test]
    fn the_tree_goes_from_schemas_to_columns() {
        let t = testdb::sample();
        let s = session(&t);
        let top = s.tree(&[]).unwrap();
        assert_eq!(
            top.iter().map(|n| n.name.as_str()).collect::<Vec<_>>(),
            ["main"]
        );
        let main = s.tree(&["main".into()]).unwrap();
        let names: Vec<_> = main.iter().map(|n| (n.name.as_str(), n.kind)).collect();
        assert_eq!(
            names,
            [("notes", "table"), ("tags", "table"), ("titled", "view")]
        );
        let cols = s.tree(&["main".into(), "notes".into()]).unwrap();
        let id = &cols[0];
        assert_eq!(
            (id.name.as_str(), id.kind, id.detail.as_str()),
            ("id", "column", "INTEGER · key")
        );
        assert!(cols
            .iter()
            .any(|n| n.kind == "index" && n.name == "notes_by_score" && n.detail == "score"));
    }

    #[test]
    fn the_structure_names_keys_indexes_and_the_create_statement() {
        let t = testdb::sample();
        let s = session(&t);
        let st = s.structure(&tags()).unwrap();
        assert_eq!(st.kind, "table");
        assert!(!st.rowid, "tags is WITHOUT ROWID");
        let pk: Vec<_> = st.columns.iter().map(|c| (c.name.as_str(), c.pk)).collect();
        assert_eq!(pk, [("name", 1), ("note_id", 2)]);
        assert_eq!(st.foreign.len(), 1);
        assert_eq!(st.foreign[0].table, "notes");
        assert_eq!(st.foreign[0].from, ["note_id"]);
        assert!(st.create[0].starts_with("CREATE TABLE tags"));
        let st = s.structure(&notes()).unwrap();
        assert!(st.rowid);
        assert_eq!(st.create.len(), 2, "the table and its index");
        let view = s
            .structure(&TableRef {
                schema: "main".into(),
                name: "titled".into(),
            })
            .unwrap();
        assert_eq!(view.kind, "view");
        assert_eq!(s.count(&notes()).unwrap(), NOTES as u64);
    }

    #[test]
    fn a_rowid_table_is_paged_by_its_key() {
        let t = testdb::sample();
        let s = session(&t);
        let o = s.open(table(notes()), 500).unwrap();
        assert_eq!(o.paging, Some("key"));
        assert_eq!(
            o.columns
                .iter()
                .map(|c| c.name.as_str())
                .collect::<Vec<_>>(),
            ["id", "title", "body", "score", "data"]
        );
        assert_eq!(o.columns[3].decl.as_deref(), Some("REAL"));
        assert_eq!(o.page.rows.len(), 500);
        let (rows, pages) = drain(&s, o, 500);
        assert_eq!(pages, 3, "500, 500 and the last 234");
        let ids: Vec<i64> = rows.iter().map(|r| int(&r[0])).collect();
        assert_eq!(ids, (1..=NOTES).collect::<Vec<_>>());
        // NULLs and values as they are.
        assert_eq!(rows[6][1], Cell::Null, "note 7 has no title");
        assert_eq!(text(&rows[7][1]), "Note 8");
        assert_eq!(rows[4][3], Cell::Null, "note 5 has no score");
        assert_eq!(rows[3][3], Cell::Float { v: "2.0".into() });
    }

    #[test]
    fn a_without_rowid_table_is_paged_by_both_key_columns() {
        let t = testdb::sample();
        let s = session(&t);
        let o = s.open(table(tags()), 100).unwrap();
        assert_eq!(o.paging, Some("key"));
        assert_eq!(o.columns.len(), 2, "the key isn't shown twice");
        let (rows, pages) = drain(&s, o, 100);
        assert_eq!(rows.len() as i64, TAGS);
        assert_eq!(pages, 13);
        let got: Vec<(String, i64)> = rows
            .iter()
            .map(|r| (text(&r[0]).to_string(), int(&r[1])))
            .collect();
        let mut want = got.clone();
        want.sort();
        want.dedup();
        assert_eq!(got, want, "in key order, none twice");
    }

    #[test]
    fn a_sorted_or_filtered_table_and_a_view_page_by_offset() {
        let t = testdb::sample();
        let s = session(&t);
        let o = s
            .open(
                Query::Table {
                    table: notes(),
                    sort: Some(Sort {
                        column: "score".into(),
                        desc: true,
                    }),
                    filter: Some("score IS NOT NULL".into()),
                },
                300,
            )
            .unwrap();
        assert_eq!(o.paging, Some("offset"));
        let (rows, _) = drain(&s, o, 300);
        let want = (1..=NOTES).filter(|id| id % 5 != 0).count();
        assert_eq!(rows.len(), want);
        let ids: Vec<i64> = rows.iter().map(|r| int(&r[0])).collect();
        assert!(ids.windows(2).all(|w| w[0] > w[1]), "highest score first");

        let view = TableRef {
            schema: "main".into(),
            name: "titled".into(),
        };
        let o = s.open(table(view), 400).unwrap();
        assert_eq!(o.paging, Some("offset"));
        let (rows, _) = drain(&s, o, 400);
        assert_eq!(rows.len(), (1..=NOTES).filter(|id| id % 7 != 0).count());

        let bad = s.open(
            Query::Table {
                table: notes(),
                sort: Some(Sort {
                    column: "nope".into(),
                    desc: false,
                }),
                filter: None,
            },
            10,
        );
        assert!(bad.unwrap_err().contains("nope"));
    }

    #[test]
    fn typed_sql_is_read_a_page_at_a_time() {
        let t = testdb::sample();
        let s = session(&t);
        let o = s
            .open(sql("SELECT id, title FROM notes ORDER BY id"), 200)
            .unwrap();
        assert_eq!(o.page.rows.len(), 200);
        assert!(!o.page.done);
        let (rows, pages) = drain(&s, o, 200);
        assert_eq!(rows.len() as i64, NOTES);
        assert_eq!(pages, 7);
        assert_eq!(int(&rows[1233][0]), NOTES);

        let o = s.open(sql("SELECT count(*) AS n FROM tags"), 10).unwrap();
        assert!(o.page.done);
        assert_eq!(o.columns[0].name, "n");
        assert_eq!(int(&o.page.rows[0][0]), TAGS);
    }

    #[test]
    fn long_values_are_cut_and_fetched_whole() {
        let t = testdb::sample();
        let s = session(&t);
        let o = s.open(table(notes()), 10).unwrap();
        let c = o.cursor.unwrap();
        let row = (LONG_TEXT - 1) as u64;
        match &o.page.rows[row as usize][2] {
            Cell::Text { v, len } => {
                assert!(v.len() <= CUT);
                assert_eq!(*len, Some(testdb::long_text().len()));
            }
            c => panic!("{c:?}"),
        }
        assert_eq!(s.cell(c, row, 2).unwrap().text, Some(testdb::long_text()));
        let blob = (LONG_BLOB - 1) as u64;
        assert_eq!(
            o.page.rows[blob as usize][4],
            Cell::Bytes {
                len: 6000,
                mime: None
            }
        );
        let png = (PNG - 1) as u64;
        assert_eq!(
            o.page.rows[png as usize][4],
            Cell::Bytes {
                len: testdb::png().len(),
                mime: Some("image/png")
            }
        );
        use base64::Engine;
        let whole = s.cell(c, blob, 4).unwrap();
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(whole.base64.unwrap())
            .unwrap();
        assert_eq!(bytes, testdb::long_blob());
        // Still there by its key after more pages.
        s.fetch(c, 10).unwrap();
        assert_eq!(s.cell(c, row, 2).unwrap().text, Some(testdb::long_text()));

        // Typed SQL keeps the whole values of its last page only.
        let o = s
            .open(sql("SELECT body FROM notes ORDER BY id"), 5)
            .unwrap();
        let c = o.cursor.unwrap();
        assert_eq!(s.cell(c, 0, 0).unwrap().text, Some(testdb::long_text()));
        s.fetch(c, 5).unwrap();
        assert!(s.cell(c, 0, 0).is_err());
    }

    #[test]
    fn changes_are_refused() {
        let t = testdb::sample();
        let s = session(&t);
        let e = s.open(sql("DELETE FROM notes"), 10).unwrap_err();
        assert!(e.contains("read-only"), "{e}");
        assert_eq!(s.count(&notes()).unwrap(), NOTES as u64);
    }

    #[test]
    fn errors_are_plain_and_name_the_line() {
        let t = testdb::sample();
        let s = session(&t);
        let e = s
            .open(sql("SELECT id\nFROM notes\nWHERE ORDER BY id"), 10)
            .unwrap_err();
        assert!(e.starts_with("Line 3: "), "{e}");
        let e = s.open(sql("SELECT 1; SELECT 2"), 10).unwrap_err();
        assert!(e.contains("one at a time"), "{e}");
        let not_db = t.path.with_file_name("not.db");
        std::fs::write(
            &not_db,
            b"this is not a database, just some text that goes on",
        )
        .unwrap();
        let e = SqliteSession::open(&not_db).err().unwrap();
        assert_eq!(e, "That file isn't an SQLite database.");
    }

    #[test]
    fn cancel_stops_a_running_query_and_the_session_goes_on() {
        let t = testdb::sample();
        let s = Arc::new(session(&t));
        // Part-read results, which Cancel must let go of too.
        let paused = s.open(sql("SELECT id FROM notes"), 10).unwrap();
        let slow = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) SELECT count(*) FROM n";
        let s2 = s.clone();
        let run = std::thread::spawn(move || s2.open(sql(slow), 10));
        std::thread::sleep(Duration::from_millis(300));
        s.cancel();
        let got = run.join().unwrap();
        assert_eq!(got.unwrap_err(), "Stopped.");
        // What comes next runs as usual.
        assert_eq!(s.count(&notes()).unwrap(), NOTES as u64);
        let e = s.fetch(paused.cursor.unwrap(), 10).unwrap_err();
        assert!(e.contains("Cancel"), "{e}");
    }

    #[test]
    fn a_cancel_while_idle_doesnt_stop_the_next_query() {
        let t = testdb::sample();
        let s = session(&t);
        let _paused = s.open(sql("SELECT id FROM notes"), 10).unwrap();
        s.cancel();
        assert_eq!(s.count(&notes()).unwrap(), NOTES as u64);
    }

    #[test]
    fn page_queries_are_as_planned() {
        let p = Plan {
            from: "\"main\".\"t\"".into(),
            key: vec!["\"a\"".into(), "\"b\"".into()],
            filter: Some("x > 1".into()),
            sort: None,
        };
        let (q, params) = p.page_sql(Some(&[Value::Integer(1), Value::Text("z".into())]), 10, 5);
        assert_eq!(
            q,
            "SELECT \"a\", \"b\", * FROM \"main\".\"t\" WHERE (x > 1) AND (\"a\", \"b\") > (?, ?) ORDER BY \"a\", \"b\" LIMIT ?"
        );
        assert_eq!(params.len(), 3);
        assert_eq!(quote("we\"ird"), "\"we\"\"ird\"");
    }
}
