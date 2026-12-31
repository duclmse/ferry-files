//! The session: each open result has a thread of its own, with its own SQLite connection and
//! statement, all reading the one file. A file that changed on disk is opened again for the next
//! query, while results already open go on reading the one they began with.

use crate::file::{ParquetFile, lock};
use crate::table::{ABOUT, connect, create, quote};
use ferry_db_protocol::export::{Dialect, Format, Val, Writer};
use ferry_db_protocol::{
    Applied, Cell, Column, ColumnInfo, Edit, Full, Node, Opened, Page, Query, Result, Session,
    Structure, TableRef,
};
use rusqlite::types::{Value, ValueRef};
use rusqlite::{Connection, ErrorCode, InterruptHandle, Statement};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Instant;

const SCHEMA: &str = "main";
const READ_ONLY: &str = "A Parquet file can only be read: use SELECT.";
/// The most bytes of cut values a result keeps, to show them whole.
const KEPT_MAX: usize = 256 << 20;

fn gone() -> String {
    "These results were closed. Run the query again.".into()
}

/// SQLite's error in plain words, with the line of `sql` it's on.
fn plain(e: rusqlite::Error, sql: &str) -> String {
    match e.sqlite_error_code() {
        Some(ErrorCode::OperationInterrupted) => return "Stopped.".into(),
        Some(ErrorCode::AuthorizationForStatementDenied) => return READ_ONLY.into(),
        _ => {}
    }
    match e {
        rusqlite::Error::SqlInputError { msg, offset, .. } => match usize::try_from(offset) {
            Ok(at) => {
                let before = &sql.as_bytes()[..at.min(sql.len())];
                let line = before.iter().filter(|b| **b == b'\n').count() + 1;
                format!("Line {line}: {msg}")
            }
            Err(_) => msg,
        },
        rusqlite::Error::MultipleStatement => {
            "That's more than one statement. Run them one at a time, or with Run all.".into()
        }
        // What the table says itself (`Error::ModuleError`) comes back as SQLite's message.
        rusqlite::Error::SqliteFailure(_, Some(msg)) => msg,
        e => e.to_string(),
    }
}

/// What a query running needs to be stopped. There only while it runs: SQLite would keep an
/// interrupt for results that are open but waiting, and end them.
#[derive(Clone, Default)]
struct Running(Arc<Mutex<HashMap<u32, Stopper>>>);

type Stopper = (InterruptHandle, Arc<AtomicBool>);

impl Running {
    fn during<T>(
        &self,
        id: u32,
        (c, stop): (&Connection, &Arc<AtomicBool>),
        f: impl FnOnce() -> T,
    ) -> T {
        stop.store(false, Ordering::Relaxed);
        lock(&self.0).insert(id, (c.get_interrupt_handle(), stop.clone()));
        let r = f();
        lock(&self.0).remove(&id);
        r
    }
}

enum Ask {
    Fetch(usize, mpsc::Sender<Result<Page>>),
    Cell(u64, usize, mpsc::Sender<Result<Full>>),
}

pub struct ParquetSession {
    path: PathBuf,
    file: Mutex<Arc<ParquetFile>>,
    cursors: Mutex<HashMap<u32, mpsc::Sender<Ask>>>,
    next: AtomicU32,
    running: Running,
}

fn cell(v: ValueRef<'_>) -> Cell {
    match v {
        ValueRef::Null => Cell::Null,
        ValueRef::Integer(i) => Cell::int(i),
        ValueRef::Real(f) => Cell::float(f),
        ValueRef::Text(t) => Cell::text(&String::from_utf8_lossy(t)),
        ValueRef::Blob(b) => Cell::bytes(b),
    }
}

/// The values the pages showed only the start of, the latest of them.
#[derive(Default)]
struct Cut {
    values: HashMap<(u64, usize), Value>,
    order: VecDeque<((u64, usize), usize)>,
    bytes: usize,
}

impl Cut {
    fn keep(&mut self, at: (u64, usize), v: ValueRef<'_>) {
        let (v, len) = match v {
            ValueRef::Blob(b) => (Value::Blob(b.to_vec()), b.len()),
            ValueRef::Text(t) => (Value::Text(String::from_utf8_lossy(t).into()), t.len()),
            _ => return,
        };
        self.values.insert(at, v);
        self.order.push_back((at, len));
        self.bytes += len;
        while self.bytes > KEPT_MAX && self.order.len() > 1 {
            if let Some((at, len)) = self.order.pop_front() {
                self.values.remove(&at);
                self.bytes -= len;
            }
        }
    }

    fn get(&self, at: (u64, usize)) -> Result<Full> {
        match self.values.get(&at) {
            Some(Value::Text(s)) => Ok(Full::text(s)),
            Some(Value::Blob(b)) => Ok(Full::bytes(b)),
            _ => Err(
                "That value isn't in memory any more. Run the query again to see it whole.".into(),
            ),
        }
    }
}

fn prepare<'c>(c: &'c Connection, sql: &str) -> Result<Statement<'c>> {
    let stmt = c.prepare(sql).map_err(|e| plain(e, sql))?;
    if stmt.column_count() == 0 {
        return Err("Type a SELECT to run.".into());
    }
    Ok(stmt)
}

/// Runs `sql` and answers for its rows until its cursor is closed (`asks` ends).
fn serve_rows(
    file: &Arc<ParquetFile>,
    (sql, rows): (&str, usize),
    (id, running): (u32, Running),
    started: &mpsc::Sender<Result<(Vec<String>, Page)>>,
    asks: mpsc::Receiver<Ask>,
) -> Result<()> {
    let stop = Arc::new(AtomicBool::new(false));
    let c = connect(file, &stop, sql).map_err(|e| plain(e, sql))?;
    let mut stmt = prepare(&c, sql)?;
    let names: Vec<String> = stmt.column_names().map(String::from).collect();
    let mut all = stmt.query([]).map_err(|e| plain(e, sql))?;
    let mut cut = Cut::default();
    let (mut sent, mut done) = (0u64, false);
    let mut page = |n: usize, cut: &mut Cut| -> Result<Page> {
        let mut out = vec![];
        running.during(id, (&c, &stop), || {
            // Asked again after its end, SQLite would run it from the start.
            while !done && out.len() < n {
                let Some(r) = all.next().map_err(|e| plain(e, sql))? else {
                    done = true;
                    break;
                };
                let mut row = Vec::with_capacity(names.len());
                for i in 0..names.len() {
                    let v = r.get_ref(i).map_err(|e| e.to_string())?;
                    let shown = cell(v);
                    if shown.is_cut() {
                        cut.keep((sent, i), v);
                    }
                    row.push(shown);
                }
                out.push(row);
                sent += 1;
            }
            Ok::<_, String>(())
        })?;
        Ok(Page { rows: out, done })
    };
    let first = page(rows, &mut cut)?;
    if started.send(Ok((names.clone(), first))).is_err() {
        return Ok(());
    }
    for ask in asks {
        // Whoever asked may be gone: there's nobody to tell.
        match ask {
            Ask::Fetch(n, to) => drop(to.send(page(n, &mut cut))),
            Ask::Cell(row, col, to) => drop(to.send(cut.get((row, col)))),
        }
    }
    Ok(())
}

/// The columns of table `t`: name, and type as shown.
fn columns(file: &ParquetFile, t: &TableRef) -> Result<Vec<(String, String)>> {
    if t.schema == SCHEMA && t.name == file.table {
        let c = file.columns.iter();
        return Ok(c.map(|c| (c.name.clone(), c.shown.clone())).collect());
    }
    ABOUT
        .iter()
        .find(|(n, _)| t.schema == SCHEMA && t.name == *n)
        .map(|(_, c)| {
            c.iter()
                .map(|(n, t)| (n.to_string(), t.to_string()))
                .collect()
        })
        .ok_or_else(|| format!("There's no table called “{}”.", t.name))
}

/// The SQL for a query, and the table's columns when it browses one.
#[allow(clippy::type_complexity)]
fn sql_of(q: Query, file: &ParquetFile) -> Result<(String, Option<Vec<(String, String)>>)> {
    let (t, sort, filter) = match q {
        Query::Sql { sql, .. } => return Ok((sql, None)),
        Query::Table {
            table,
            sort,
            filter,
        } => (table, sort, filter),
    };
    let columns = columns(file, &t)?;
    let mut sql = format!("SELECT * FROM {}", quote(&t.name));
    if let Some(f) = filter.filter(|f| !f.trim().is_empty()) {
        // On lines of its own, so a comment in it ends there.
        sql += &format!(" WHERE (\n{f}\n)");
    }
    if let Some(s) = sort {
        if !columns.iter().any(|(c, _)| *c == s.column) {
            return Err(format!("There's no column called “{}”.", s.column));
        }
        let (name, way) = (quote(&s.column), if s.desc { " DESC" } else { "" });
        let long = t.name == file.table
            && file
                .columns
                .iter()
                .any(|c| c.long_numbers && c.name == s.column);
        sql += &if long {
            format!(" ORDER BY CAST({name} AS REAL){way}, {name}{way}")
        } else {
            format!(" ORDER BY {name}{way}")
        };
    }
    Ok((sql, Some(columns)))
}

impl ParquetSession {
    pub fn open(path: &Path) -> Result<ParquetSession> {
        Ok(ParquetSession {
            path: path.to_path_buf(),
            file: Mutex::new(Arc::new(ParquetFile::open(path)?)),
            cursors: Mutex::default(),
            next: AtomicU32::new(1),
            running: Running::default(),
        })
    }

    /// The file as it is on disk now.
    fn file(&self) -> Result<Arc<ParquetFile>> {
        let mut f = lock(&self.file);
        if f.changed() {
            *f = Arc::new(ParquetFile::open(&self.path)?);
        }
        Ok(f.clone())
    }

    fn id(&self) -> u32 {
        self.next.fetch_add(1, Ordering::Relaxed)
    }

    fn ask<T>(&self, cursor: u32, f: impl FnOnce(mpsc::Sender<Result<T>>) -> Ask) -> Result<T> {
        let to = lock(&self.cursors).get(&cursor).cloned().ok_or_else(gone)?;
        let (tx, rx) = mpsc::channel();
        to.send(f(tx)).map_err(|_| gone())?;
        rx.recv().map_err(|_| gone())?
    }
}

impl Session for ParquetSession {
    fn tree(&self, at: &[String]) -> Result<Vec<Node>> {
        Ok(match at {
            [] => vec![Node::new(SCHEMA, "schema", "", false)],
            [s] if s == SCHEMA => {
                let file = self.file()?;
                std::iter::once(file.table.as_str())
                    .chain(ABOUT.iter().map(|(n, _)| *n))
                    .map(|n| Node::new(n, "table", "", false))
                    .collect()
            }
            [s, t] => {
                let t = TableRef {
                    schema: s.clone(),
                    name: t.clone(),
                };
                columns(&*self.file()?, &t)?
                    .into_iter()
                    .map(|(name, ty)| Node::new(name, "column", ty, true))
                    .collect()
            }
            _ => vec![],
        })
    }

    fn structure(&self, t: &TableRef) -> Result<Structure> {
        let file = self.file()?;
        let columns = columns(&file, t)?;
        let own = t.name == file.table;
        Ok(Structure {
            kind: "table".into(),
            create: vec![create(
                &t.name,
                columns.iter().map(|(n, t)| (n.as_str(), t.as_str())),
            )],
            columns: columns
                .into_iter()
                .enumerate()
                .map(|(i, (name, decl))| ColumnInfo {
                    not_null: own && file.columns.get(i).is_some_and(|c| !c.nullable),
                    name,
                    decl,
                    default: None,
                    pk: 0,
                })
                .collect(),
            indexes: vec![],
            foreign: vec![],
            rowid: false,
        })
    }

    fn count(&self, t: &TableRef) -> Result<u64> {
        let file = self.file()?;
        if t.schema == SCHEMA && t.name == file.table {
            return Ok(file.rows());
        }
        columns(&file, t)?;
        let sql = format!("SELECT count(*) FROM {}", quote(&t.name));
        let c = connect(&file, &Arc::default(), &sql).map_err(|e| plain(e, &sql))?;
        c.query_row(&sql, [], |r| r.get::<_, i64>(0))
            .map(|n| n as u64)
            .map_err(|e| plain(e, &sql))
    }

    fn open(&self, query: Query, rows: usize) -> Result<Opened> {
        let began = Instant::now();
        let file = self.file()?;
        let (sql, columns) = sql_of(query, &file)?;
        let (id, running) = (self.id(), self.running.clone());
        let (ask, asks) = mpsc::channel();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            if let Err(e) = serve_rows(&file, (&sql, rows), (id, running), &tx, asks) {
                let _ = tx.send(Err(e));
            }
        });
        let (names, page) = rx
            .recv()
            .map_err(|_| "The query stopped unexpectedly.".to_string())??;
        lock(&self.cursors).insert(id, ask);
        Ok(Opened {
            cursor: Some(id),
            columns: names
                .into_iter()
                .enumerate()
                .map(|(i, name)| Column {
                    name,
                    decl: columns
                        .as_ref()
                        .and_then(|c| c.get(i))
                        .map(|(_, ty)| ty.clone()),
                })
                .collect(),
            page,
            changed: None,
            paging: columns.map(|_| "offset".into()),
            ms: began.elapsed().as_millis() as u64,
        })
    }

    fn fetch(&self, cursor: u32, rows: usize) -> Result<Page> {
        self.ask(cursor, |to| Ask::Fetch(rows, to))
    }

    fn close_cursor(&self, cursor: u32) {
        lock(&self.cursors).remove(&cursor);
    }

    fn cell(&self, cursor: u32, row: u64, col: usize) -> Result<Full> {
        self.ask(cursor, |to| Ask::Cell(row, col, to))
    }

    fn cancel(&self) {
        for (h, stop) in lock(&self.running.0).values() {
            stop.store(true, Ordering::Relaxed);
            h.interrupt();
        }
    }

    fn apply(&self, _: u32, _: Vec<Edit>, _: bool) -> Result<Applied> {
        Err("A Parquet file can only be read here.".into())
    }

    fn export(&self, query: Query, format: Format, to: &Path) -> Result<u64> {
        let name = match &query {
            Query::Table { table, .. } => table.name.clone(),
            Query::Sql { .. } => "result".into(),
        };
        let file = self.file()?;
        let (sql, _) = sql_of(query, &file)?;
        let stop = Arc::new(AtomicBool::new(false));
        let c = connect(&file, &stop, &sql).map_err(|e| plain(e, &sql))?;
        let mut stmt = prepare(&c, &sql)?;
        let names: Vec<String> = stmt.column_names().map(String::from).collect();
        let n = names.len();
        let whole = |p: &Path| std::fs::canonicalize(p).ok();
        if whole(to).is_some_and(|t| Some(t) == whole(&self.path)) {
            return Err("That's the file being read: export to another.".into());
        }
        let out = std::fs::File::create(to)
            .map_err(|e| format!("Couldn't write {}: {e}", to.display()))?;
        let out = std::io::BufWriter::new(out);
        let mut w = Writer::new(out, format, Dialect::Sqlite, names, &[name])?;
        let mut rows = stmt.query([]).map_err(|e| plain(e, &sql))?;
        self.running.during(self.id(), (&c, &stop), || {
            while let Some(r) = rows.next().map_err(|e| plain(e, &sql))? {
                let vals = (0..n)
                    .map(|i| {
                        Ok(match r.get_ref(i).map_err(|e| e.to_string())? {
                            ValueRef::Null => Val::Null,
                            ValueRef::Integer(v) => Val::Num(v.to_string()),
                            ValueRef::Real(v) => Val::Num(v.to_string()),
                            ValueRef::Text(t) => Val::Text(String::from_utf8_lossy(t).into()),
                            ValueRef::Blob(b) => Val::Bytes(b.to_vec()),
                        })
                    })
                    .collect::<Result<Vec<Val>>>()?;
                w.row(&vals)?;
            }
            Ok::<_, String>(())
        })?;
        w.finish()
    }
}
