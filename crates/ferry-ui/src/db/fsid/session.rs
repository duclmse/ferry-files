//! The session: each open result has a thread of its own, with its own SQLite connection and
//! statement, all reading the one index. A list opened for changes is read anew after each, while
//! results already open go on reading the index they began with.

use crate::db::fsid::editing::{self, ListFile, Stage, lock};
use crate::db::fsid::index::Index;
use crate::db::fsid::table::{self, Source, Staging, Table, connect};
use ferry_core::db::export::{Dialect, Format, Val, Writer};
use ferry_core::db::{
    Applied, Cell, Column, ColumnInfo, Edit, Full, Node, Opened, Page, Query, Result, Session,
    Structure, TableRef,
};
use rusqlite::types::{Value, ValueRef};
use rusqlite::{Connection, ErrorCode, InterruptHandle, Statement};
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Instant;

const SCHEMA: &str = "main";
const READ_ONLY: &str = "This can only be read: use SELECT.";
const FILES_ONLY: &str =
    "Only the rows of files can be changed: use SELECT, INSERT, UPDATE or DELETE.";

fn gone() -> String {
    "These results were closed. Run the query again.".into()
}

fn find(tables: &[Table], t: &TableRef) -> Result<Table> {
    tables
        .iter()
        .find(|x| t.schema == SCHEMA && t.name == x.name)
        .cloned()
        .ok_or_else(|| format!("There's no table called “{}”.", t.name))
}

/// SQLite's error in plain words, with the line of `sql` it's on.
fn plain(e: rusqlite::Error, sql: &str) -> String {
    match e.sqlite_error_code() {
        Some(ErrorCode::OperationInterrupted) => return "Stopped.".into(),
        Some(ErrorCode::AuthorizationForStatementDenied) => {
            return READ_ONLY.into();
        }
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
        e => e.to_string(),
    }
}

/// Prepares `sql` as typed. One that names columns with no FROM is read as asking for `table`.
fn prepare<'c>(c: &'c Connection, sql: &str, table: &str) -> Result<Statement<'c>> {
    let e = match c.prepare(sql) {
        Ok(s) => return Ok(s),
        Err(e) => e,
    };
    // Only what SQLite can't run as it is: `SELECT 1` needs no table.
    let said = e.to_string();
    let lacks = said.starts_with("no such column") || said.starts_with("no tables specified");
    match super::from::filled_in(sql, &table::quote(table)).filter(|_| lacks) {
        Some(whole) => c.prepare(&whole).map_err(|e| plain(e, &whole)),
        None => Err(plain(e, sql)),
    }
}

/// A table's columns: name and type.
type Columns = Vec<(String, String)>;

/// The SQL for a query, and the table's columns when it browses one. `ids` puts each row's number
/// before them.
fn sql_of(q: Query, tables: &[Table], ids: bool) -> Result<(String, Option<Columns>)> {
    let (t, sort, filter) = match q {
        Query::Sql { sql, .. } => return Ok((sql, None)),
        Query::Table {
            table,
            sort,
            filter,
        } => (table, sort, filter),
    };
    let Table { name, columns, .. } = find(tables, &t)?;
    let first = if ids { "rowid, " } else { "" };
    let mut sql = format!("SELECT {first}* FROM {}", table::quote(&name));
    if let Some(f) = filter.filter(|f| !f.trim().is_empty()) {
        // On lines of its own, so a comment in it ends there.
        sql += &format!(" WHERE (\n{f}\n)");
    }
    if let Some(s) = sort {
        let (c, _) = columns
            .iter()
            .find(|(c, _)| *c == s.column)
            .ok_or_else(|| format!("There's no column called “{}”.", s.column))?;
        sql += &format!(
            " ORDER BY {}{}",
            table::quote(c),
            if s.desc { " DESC" } else { "" }
        );
    }
    Ok((sql, Some(columns)))
}

/// A connection's handle for `cancel`, there only while it runs something: SQLite would keep an
/// interrupt for results that are open but waiting, and end them.
#[derive(Clone, Default)]
struct Running(Arc<Mutex<HashMap<u32, InterruptHandle>>>);

impl Running {
    fn during<T>(&self, id: u32, c: &Connection, f: impl FnOnce() -> T) -> T {
        lock(&self.0).insert(id, c.get_interrupt_handle());
        let r = f();
        lock(&self.0).remove(&id);
        r
    }
}

enum Ask {
    Fetch(usize, mpsc::Sender<Result<Page>>),
    Cell(u64, usize, mpsc::Sender<Result<Full>>),
}

/// The numbers in the index of a cursor's rows, as they're read.
type Ids = Arc<Mutex<Vec<i64>>>;

struct Cursor {
    to: mpsc::Sender<Ask>,
    /// For a list's `files` browsed to be changed: the index the rows are from, and which.
    rows: Option<(Arc<Index>, Ids)>,
}

pub struct FsidSession {
    source: Source,
    /// A list open for changes, and the index of it as last saved, read in place of `source`.
    editable: Option<(ListFile, Mutex<Arc<Index>>)>,
    tables: Vec<Table>,
    cursors: Mutex<HashMap<u32, Cursor>>,
    next: AtomicU32,
    running: Running,
}

impl FsidSession {
    pub fn new(index: Index) -> FsidSession {
        FsidSession::of(Source::File(Arc::new(index)))
    }

    /// A list whose rows can be changed.
    pub fn editable(file: ListFile, index: Index) -> FsidSession {
        let index = Arc::new(index);
        let mut s = FsidSession::of(Source::File(index.clone()));
        s.editable = Some((file, Mutex::new(index)));
        s
    }

    fn source(&self) -> Source {
        match &self.editable {
            Some((_, now)) => Source::File(lock(now).clone()),
            None => self.source.clone(),
        }
    }

    /// The running fsd's index, read as it is at each query.
    #[cfg(feature = "fsd")]
    pub fn live() -> FsidSession {
        FsidSession::of(Source::Live)
    }

    pub fn delimited(d: crate::db::fsid::delimited::Delimited) -> FsidSession {
        FsidSession::of(Source::Delimited(Arc::new(d)))
    }

    /// Whether it reads an Everything file list.
    pub fn is_list(&self) -> bool {
        matches!(&self.source, Source::File(index) if index.is_list())
    }

    /// Whether the index's unpacked copy is kept in Ferry's cache; None for what isn't an index
    /// file, or one read in place (version 6), which has no copy.
    pub fn kept(&self) -> Option<bool> {
        match self.source() {
            Source::File(index) => index.is_kept(),
            _ => None,
        }
    }

    /// Keeps the index's unpacked copy in Ferry's cache, or deletes it; returns the size kept.
    pub fn keep(&self, on: bool) -> Result<Option<u64>> {
        let Source::File(index) = self.source() else {
            return Err("Only a file index has an unpacked copy.".into());
        };
        let dir = crate::db::fsid::index::kept::dir();
        if on {
            index.keep_in(&dir).map(Some)
        } else {
            index.forget_in(&dir).map(|()| None)
        }
    }

    fn of(source: Source) -> FsidSession {
        FsidSession {
            tables: source.tables(),
            source,
            editable: None,
            cursors: Mutex::default(),
            next: AtomicU32::new(1),
            running: Running::default(),
        }
    }

    /// The table a SELECT without a FROM asks: `files`, or delimited text's only one.
    fn main_table(&self) -> &str {
        self.tables.first().map_or("files", |t| &t.name)
    }

    fn id(&self) -> u32 {
        self.next.fetch_add(1, Ordering::Relaxed)
    }

    fn ask<T>(&self, cursor: u32, f: impl FnOnce(mpsc::Sender<Result<T>>) -> Ask) -> Result<T> {
        let to = lock(&self.cursors)
            .get(&cursor)
            .map(|c| c.to.clone())
            .ok_or_else(gone)?;
        let (tx, rx) = mpsc::channel();
        to.send(f(tx)).map_err(|_| gone())?;
        rx.recv().map_err(|_| gone())?
    }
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

enum Started {
    Rows(Vec<String>, Page),
    /// How many rows the statement staged a change of.
    Changed(u64),
}

/// Runs `sql` and answers for its rows until its cursor is closed (`asks` ends). With `ids`, the
/// first column goes there instead. A statement that changes rows puts the changes in `stage`.
fn serve_rows(
    source: &Source,
    (sql, table): (&str, &str),
    (rows, ids): (usize, Option<Ids>),
    stage: Option<Staging>,
    (id, running): (u32, Running),
    started: &mpsc::Sender<Result<Started>>,
    asks: mpsc::Receiver<Ask>,
) -> Result<()> {
    let c = connect(source, stage.clone()).map_err(|e| e.to_string())?;
    let mut stmt = prepare(&c, sql, table)?;
    if stage.is_some() && !stmt.readonly() && stmt.is_explain() == 0 {
        if stmt.column_count() > 0 {
            return Err("RETURNING isn't supported here.".into());
        }
        let n = running
            .during(id, &c, || stmt.execute([]))
            .map_err(|e| plain(e, sql))?;
        let _ = started.send(Ok(Started::Changed(n as u64)));
        return Ok(());
    }
    let skip = usize::from(ids.is_some());
    let names: Vec<String> = stmt.column_names().skip(skip).map(String::from).collect();
    if names.is_empty() {
        return Err("Type a SELECT to run.".into());
    }
    let mut all = stmt.query([]).map_err(|e| plain(e, sql))?;
    // Values the page shows only the start of, for `cell`.
    let mut cut: HashMap<(u64, usize), Value> = HashMap::new();
    let (mut sent, mut done) = (0u64, false);
    let mut page = |n: usize, cut: &mut HashMap<(u64, usize), Value>| -> Result<Page> {
        let mut out = vec![];
        running.during(id, &c, || {
            // Asked again after its end, SQLite would run it from the start.
            while !done && out.len() < n {
                let Some(r) = all.next().map_err(|e| plain(e, sql))? else {
                    done = true;
                    break;
                };
                let mut row = Vec::with_capacity(names.len());
                for i in 0..names.len() {
                    let v = r.get_ref(i + skip).map_err(|e| e.to_string())?;
                    let shown = cell(v);
                    if shown.is_cut() {
                        let whole = match v {
                            ValueRef::Blob(b) => Value::Blob(b.to_vec()),
                            ValueRef::Text(t) => Value::Text(String::from_utf8_lossy(t).into()),
                            _ => Value::Null,
                        };
                        cut.insert((sent, i), whole);
                    }
                    row.push(shown);
                }
                if let Some(ids) = &ids {
                    lock(ids).push(r.get(0).map_err(|e| e.to_string())?);
                }
                out.push(row);
                sent += 1;
            }
            Ok::<_, String>(())
        })?;
        Ok(Page { rows: out, done })
    };
    let first = page(rows, &mut cut)?;
    if started
        .send(Ok(Started::Rows(names.clone(), first)))
        .is_err()
    {
        return Ok(());
    }
    for ask in asks {
        // Whoever asked may be gone: there's nobody to tell.
        match ask {
            Ask::Fetch(n, to) => drop(to.send(page(n, &mut cut))),
            Ask::Cell(row, col, to) => drop(to.send(match cut.get(&(row, col)) {
                Some(Value::Text(s)) => Ok(Full::text(s)),
                Some(Value::Blob(b)) => Ok(Full::bytes(b)),
                _ => Err("That value is already shown whole.".into()),
            })),
        }
    }
    Ok(())
}

impl Session for FsidSession {
    fn tree(&self, at: &[String]) -> Result<Vec<Node>> {
        Ok(match at {
            [] => vec![Node::new(SCHEMA, "schema", "", false)],
            [s] if s == SCHEMA => self
                .tables
                .iter()
                .map(|t| Node::new(&t.name, t.kind, "", false))
                .collect(),
            [s, t] => {
                let t = find(
                    &self.tables,
                    &TableRef {
                        schema: s.clone(),
                        name: t.clone(),
                    },
                )?;
                t.columns
                    .iter()
                    .map(|(name, ty)| Node::new(name, "column", ty, true))
                    .collect()
            }
            _ => vec![],
        })
    }

    fn structure(&self, t: &TableRef) -> Result<Structure> {
        let t = find(&self.tables, t)?;
        Ok(Structure {
            kind: t.kind.into(),
            columns: t
                .columns
                .iter()
                .map(|(column, ty)| ColumnInfo {
                    name: column.to_string(),
                    decl: ty.to_string(),
                    not_null: false,
                    default: None,
                    pk: u32::from(t.key == Some(column.as_str())),
                })
                .collect(),
            indexes: vec![],
            foreign: vec![],
            create: vec![t.create],
            rowid: false,
        })
    }

    fn count(&self, t: &TableRef) -> Result<u64> {
        let Table { name, .. } = find(&self.tables, t)?;
        let source = self.source();
        match &source {
            Source::File(index) if name == "files" => return Ok(index.live),
            // Counting by reading every row from fsd would take seconds: its own counts.
            #[cfg(feature = "fsd")]
            Source::Live if name == "files" => {
                let stats = ferry_core::fsd::rows::Rows::connect().and_then(|mut f| f.stats())?;
                let n = |k: &str| stats.iter().find(|s| s.0 == k).map_or(0, |s| s.1);
                return Ok(n("files") + n("folders") + n("archive_entries"));
            }
            _ => {}
        }
        let sql = format!("SELECT count(*) FROM {}", table::quote(&name));
        let c = connect(&source, None).map_err(|e| e.to_string())?;
        self.running
            .during(self.id(), &c, || {
                c.query_row(&sql, [], |r| r.get::<_, i64>(0))
            })
            .map(|n| n as u64)
            .map_err(|e| plain(e, &sql))
    }

    fn open(&self, query: Query, rows: usize) -> Result<Opened> {
        let began = Instant::now();
        let id = self.id();
        let (source, running) = (self.source(), self.running.clone());
        let (mut stage, mut browsed) = (None, None);
        if let (Source::File(index), true) = (&source, self.editable.is_some()) {
            match &query {
                Query::Sql { .. } => {
                    stage = Some(Arc::new(Mutex::new(Stage::new(index.clone()))));
                }
                Query::Table { table, .. } if table.name == "files" => {
                    browsed = Some((index.clone(), Ids::default()));
                }
                Query::Table { .. } => {}
            }
        }
        let (sql, columns) = sql_of(query, &self.tables, browsed.is_some())?;
        let ids = browsed.as_ref().map(|b| b.1.clone());
        let staged = stage.clone();
        let table = self.main_table().to_string();
        let (ask, asks) = mpsc::channel();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let (sql, changes) = ((sql.as_str(), table.as_str()), stage.is_some());
            let running = (id, running);
            if let Err(e) = serve_rows(&source, sql, (rows, ids), stage, running, &tx, asks) {
                let e = if changes && e == READ_ONLY {
                    FILES_ONLY.into()
                } else {
                    e
                };
                let _ = tx.send(Err(e));
            }
        });
        let started = rx
            .recv()
            .map_err(|_| "The query stopped unexpectedly.".to_string())??;
        let (names, page) = match started {
            Started::Rows(names, page) => (names, page),
            Started::Changed(n) => {
                if let (Some((file, now)), Some(stage)) = (&self.editable, staged) {
                    file.save(&lock(&stage), now)?;
                }
                return Ok(Opened {
                    cursor: None,
                    columns: vec![],
                    page: Page {
                        rows: vec![],
                        done: true,
                    },
                    changed: Some(n),
                    paging: None,
                    ms: began.elapsed().as_millis() as u64,
                });
            }
        };
        lock(&self.cursors).insert(
            id,
            Cursor {
                to: ask,
                rows: browsed,
            },
        );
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
        for h in lock(&self.running.0).values() {
            h.interrupt();
        }
    }

    fn apply(&self, cursor: u32, edits: Vec<Edit>, dry_run: bool) -> Result<Applied> {
        let Some((file, now)) = &self.editable else {
            return Err("This can only be read here.".into());
        };
        let (index, ids) = lock(&self.cursors)
            .get(&cursor)
            .ok_or_else(gone)?
            .rows
            .clone()
            .ok_or("Only the rows of files can be changed.")?;
        let ids = lock(&ids).clone();
        let id_of = |row: u64| {
            let id = usize::try_from(row).ok().and_then(|r| ids.get(r).copied());
            id.ok_or_else(|| {
                format!(
                    "Row {} isn't loaded any more. Refresh, then make the change again.",
                    row + 1
                )
            })
        };
        let values = |set: Vec<(usize, Option<String>)>| -> Vec<(usize, Value)> {
            set.into_iter()
                .map(|(c, v)| (c, v.map_or(Value::Null, Value::Text)))
                .collect()
        };
        let mut stage = Stage::new(index);
        let mut sql = vec![];
        for e in edits {
            match e {
                Edit::Update { row, set } => {
                    let (id, set) = (id_of(row)?, values(set));
                    sql.push(editing::update_sql(&stage.shown(id)?[0], &set));
                    stage.update(id, set)?;
                }
                Edit::Insert { values: set } => {
                    let set = values(set);
                    sql.push(editing::insert_sql(&set));
                    stage.insert(set)?;
                }
                Edit::Delete { row } => {
                    let id = id_of(row)?;
                    sql.push(editing::delete_sql(&stage.shown(id)?[0]));
                    stage.delete(id)?;
                }
            }
        }
        let backup = if dry_run {
            None
        } else {
            file.save(&stage, now)?
        };
        Ok(Applied {
            changed: if dry_run { 0 } else { sql.len() as u64 },
            sql,
            backup,
        })
    }

    fn backs_up(&self) -> bool {
        self.editable.is_some()
    }

    fn export(&self, query: Query, format: Format, to: &Path) -> Result<u64> {
        let name = match &query {
            Query::Table { table, .. } => table.name.clone(),
            Query::Sql { .. } => "result".into(),
        };
        let (sql, _) = sql_of(query, &self.tables, false)?;
        let c = connect(&self.source(), None).map_err(|e| e.to_string())?;
        let mut stmt = prepare(&c, &sql, self.main_table())?;
        let names: Vec<String> = stmt.column_names().map(String::from).collect();
        if names.is_empty() {
            return Err("Type a SELECT to export.".into());
        }
        let n = names.len();
        let file = std::fs::File::create(to).map_err(|e| {
            format!(
                "Couldn't write {}: {e}",
                ferry_core::platform::shown_native(to)
            )
        })?;
        let mut w = Writer::new(
            std::io::BufWriter::new(file),
            format,
            Dialect::Sqlite,
            names,
            &[name],
        )?;
        let mut rows = stmt.query([]).map_err(|e| plain(e, &sql))?;
        self.running.during(self.id(), &c, || {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::fsid::index::tests::sample;
    use ferry_core::db::Sort;

    fn session() -> FsidSession {
        FsidSession::new(sample())
    }

    fn files() -> TableRef {
        TableRef {
            schema: SCHEMA.into(),
            name: "files".into(),
        }
    }

    fn sql(s: &str) -> Query {
        Query::Sql {
            sql: s.into(),
            confirmed: true,
        }
    }

    /// Every row, as text.
    fn run(s: &FsidSession, q: &str) -> Result<Vec<Vec<String>>> {
        let o = s.open(sql(q), 1000)?;
        s.close_cursor(o.cursor.unwrap());
        Ok(o.page
            .rows
            .iter()
            .map(|r| r.iter().map(show).collect())
            .collect())
    }

    fn show(c: &Cell) -> String {
        match c {
            Cell::Null => "NULL".into(),
            Cell::Int { v } | Cell::Float { v } | Cell::Text { v, .. } => v.clone(),
            Cell::Bytes { len, .. } => format!("{len} bytes"),
        }
    }

    #[test]
    fn a_files_row_has_every_column() {
        let s = session();
        let rows = run(&s, "SELECT * FROM files WHERE id IN (3, 5) ORDER BY id").unwrap();
        assert_eq!(
            rows[0].join("|"),
            "3|/data/gone|é.txt|txt|file|30|1969-12-31 23:59:59|\
             1969-12-31 23:59:59|1|NULL|0|0|3"
        );
        assert_eq!(
            rows[1].join("|"),
            "5|/data/b.zip!/in|c.txt|txt|file|7|NULL|NULL|0|/data/b.zip|0|0|3"
        );
        // The full path is there when it's asked for, by any of the ways to find it.
        for q in [
            "full_path = '/data/gone/é.txt'",
            "full_path LIKE '/DATA/gone/%'",
            "path = '/data/gone'",
            "folder = '/data/gone'",
            "path GLOB '/data/gon*'",
        ] {
            assert_eq!(
                run(
                    &s,
                    &format!("SELECT full_path, folder FROM files WHERE {q}")
                )
                .unwrap(),
                [["/data/gone/é.txt", "/data/gone"]],
                "{q}"
            );
        }
        // A removed entry isn't there, nor is one past the end, nor a number that isn't whole.
        for id in ["2", "99", "-1", "1.5", "NULL"] {
            let q = format!("SELECT * FROM files WHERE id = {id}");
            assert!(run(&s, &q).unwrap().is_empty(), "{id}");
        }
    }

    #[test]
    fn a_file_list_has_its_own_columns() {
        let s = FsidSession::new(crate::db::fsid::index::list_sample());
        let o = s
            .open(
                Query::Table {
                    table: files(),
                    sort: Some(Sort {
                        column: "Date Modified".into(),
                        desc: true,
                    }),
                    filter: Some("Size > 0".into()),
                },
                10,
            )
            .unwrap();
        let names: Vec<_> = o.columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "Filename",
                "Size",
                "Date Modified",
                "Date Created",
                "Attributes"
            ]
        );
        assert_eq!(o.page.rows.len(), 2);
        let rows = run(&s, r"SELECT * FROM files WHERE Filename LIKE 'd:\photos\%'").unwrap();
        assert_eq!(
            rows[0].join("|"),
            r"D:\Photos\beach, 2024.JPG|2048|2023-09-24 03:33:20|NULL|32"
        );
        // What the list doesn't give isn't 0.
        assert_eq!(rows[1][1..], ["NULL", "NULL", "NULL", "2"]);
        assert_eq!(
            run(&s, "SELECT * WHERE Filename = '/home/é/.profile'").unwrap()[0][4],
            "NULL"
        );
        assert_eq!(s.count(&files()).unwrap(), 5);
        assert!(run(&s, "SELECT * FROM extensions").is_err());
        assert_eq!(s.tables.len(), 3);
    }

    #[test]
    fn a_table_is_sorted_filtered_and_paged() {
        let s = session();
        assert_eq!(s.count(&files()).unwrap(), 6);
        let o = s
            .open(
                Query::Table {
                    table: files(),
                    sort: Some(Sort {
                        column: "size".into(),
                        desc: true,
                    }),
                    filter: Some("kind = 'file' -- not folders".into()),
                },
                3,
            )
            .unwrap();
        let names = |p: &Page| -> Vec<String> { p.rows.iter().map(|r| show(&r[2])).collect() };
        assert_eq!(names(&o.page), ["b.zip", "é.txt", "a.txt"]);
        assert!(!o.page.done);
        assert_eq!(o.columns[5].decl.as_deref(), Some("INTEGER"));
        let cursor = o.cursor.unwrap();
        let p = s.fetch(cursor, 3).unwrap();
        assert_eq!((names(&p), p.done), (vec!["c.txt".to_string()], true));
        // Past the end, it stays at the end.
        assert!(s.fetch(cursor, 3).unwrap().rows.is_empty());
        s.close_cursor(cursor);
        assert!(s.fetch(cursor, 3).is_err());
    }

    #[test]
    fn the_other_tables_read_too() {
        let s = session();
        assert_eq!(
            run(&s, "SELECT * FROM extensions").unwrap(),
            [["txt", "3", "47"], ["zip", "1", "5000000000"]]
        );
        assert_eq!(
            run(&s, "SELECT value FROM meta WHERE key = 'last_crawl_time'").unwrap(),
            [["9"]]
        );
        assert_eq!(
            run(&s, "SELECT value FROM header WHERE name = 'entries'").unwrap(),
            [["6"]]
        );
        for node in s.tree(&[SCHEMA.into()]).unwrap() {
            let t = TableRef {
                schema: SCHEMA.into(),
                name: node.name.clone(),
            };
            let o = s
                .open(
                    Query::Table {
                        table: t.clone(),
                        sort: None,
                        filter: None,
                    },
                    100,
                )
                .unwrap();
            let said: Vec<String> = s
                .structure(&t)
                .unwrap()
                .columns
                .into_iter()
                .map(|c| c.name)
                .collect();
            let got: Vec<String> = o.columns.into_iter().map(|c| c.name).collect();
            assert_eq!(said, got);
            assert_eq!(s.count(&t).unwrap(), o.page.rows.len() as u64);
        }
    }

    #[test]
    fn nothing_but_reading_runs() {
        let s = session();
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("out.db");
        let out = out.display();
        for q in [
            format!("ATTACH '{out}' AS x"),
            format!("VACUUM INTO '{out}'"),
            "VACUUM".into(),
            "CREATE TABLE t(x)".into(),
            "CREATE TEMP TABLE t(x)".into(),
            "DROP TABLE files".into(),
            "DELETE FROM files".into(),
            "DELETE FROM meta".into(),
            "INSERT INTO meta VALUES ('a', 'b')".into(),
            "UPDATE files SET name = 'x'".into(),
            "PRAGMA writable_schema = 1".into(),
            "PRAGMA temp_store_directory = '/tmp'".into(),
            "SELECT load_extension('x')".into(),
            "BEGIN".into(),
        ] {
            assert!(run(&s, &q).is_err(), "{q}");
        }
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        assert_eq!(run(&s, "PRAGMA table_info(files)").unwrap().len(), 13);
        assert!(s.apply(1, vec![], true).is_err());
    }

    #[test]
    fn mistakes_are_said_plainly() {
        let s = session();
        let why = |q: &str| run(&s, q).unwrap_err();
        assert_eq!(
            why("SELECT *\nFRM files"),
            "Line 2: near \"FRM\": syntax error"
        );
        assert!(why("SELECT 1; SELECT 2").contains("more than one statement"));
        assert!(why("  ").contains("SELECT"));
        assert!(why("DELETE FROM meta").contains("only be read"));
    }

    #[test]
    fn a_select_without_a_from_asks_the_files() {
        let s = session();
        assert_eq!(
            run(&s, "select name where name like 'A.TXT'").unwrap(),
            [["a.txt"]]
        );
        assert_eq!(
            run(&s, "SELECT count(*) WHERE extension = 'txt';").unwrap(),
            [["3"]]
        );
        assert_eq!(run(&s, "SELECT * LIMIT 2").unwrap().len(), 2);
        // What needs no table still runs as it is, and mistakes are still said.
        assert_eq!(run(&s, "SELECT 1 WHERE 1").unwrap(), [["1"]]);
        assert_eq!(
            run(&s, "SELECT name\nWHERE nme = 1").unwrap_err(),
            "Line 2: no such column: nme"
        );
        let dir = tempfile::tempdir().unwrap();
        let to = dir.path().join("out.csv");
        let q = sql("SELECT name WHERE extension = 'txt'");
        assert_eq!(s.export(q, Format::Csv, &to).unwrap(), 3);
        // Delimited text's only table, its name quoted.
        let (_dir, s) = delimited("order.csv", "a;b\n1;2\n");
        assert_eq!(run(&s, "SELECT b WHERE a = 1").unwrap(), [["2"]]);
    }

    #[test]
    fn a_cut_value_is_read_whole() {
        let s = session();
        let o = s
            .open(sql("SELECT 1, replace(hex(zeroblob(5000)), '00', 'é')"), 10)
            .unwrap();
        assert!(o.page.rows[0][1].is_cut());
        let c = o.cursor.unwrap();
        assert_eq!(s.cell(c, 0, 1).unwrap().text.unwrap(), "é".repeat(5000));
        assert!(s.cell(c, 7, 0).is_err());
    }

    #[test]
    fn cancel_stops_what_runs_and_not_what_waits() {
        let s = session();
        let waiting = s.open(sql("SELECT * FROM files"), 1).unwrap();
        std::thread::scope(|scope| {
            let long = scope.spawn(|| {
                run(
                    &s,
                    "WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM n)
                     SELECT count(*) FROM n",
                )
            });
            while !long.is_finished() {
                s.cancel();
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert_eq!(long.join().unwrap().unwrap_err(), "Stopped.");
        });
        let rest = s.fetch(waiting.cursor.unwrap(), 100).unwrap();
        assert_eq!(rest.rows.len(), 5);
    }

    #[test]
    fn exports_every_row() {
        let s = session();
        let dir = tempfile::tempdir().unwrap();
        let to = dir.path().join("out.csv");
        let n = s
            .export(
                sql("SELECT name, size FROM files WHERE extension = 'txt'"),
                Format::Csv,
                &to,
            )
            .unwrap();
        assert_eq!(n, 3);
        let text = std::fs::read_to_string(&to).unwrap();
        assert_eq!(
            text.lines().collect::<Vec<_>>(),
            ["name,size", "a.txt,10", "é.txt,30", "c.txt,7"]
        );
    }

    /// SQL on a running fsd's index (`FERRY_FSD_IPC`, a scratch one), whose watch path
    /// `FERRY_FSD_DIR` holds `a.txt` and `inner/b.md` ("bb").
    #[cfg(feature = "fsd")]
    #[test]
    #[ignore]
    fn the_live_index_answers_sql() {
        let dir = std::env::var("FERRY_FSD_DIR").expect("FERRY_FSD_DIR");
        let s = FsidSession::live();
        let inner = format!("{dir}/inner");
        let q = |sql: &str| run(&s, sql).unwrap();
        assert_eq!(
            q(&format!(
                "SELECT name, kind, size, extension FROM files WHERE folder = '{inner}'"
            )),
            [["b.md", "file", "2", "md"]]
        );
        assert_eq!(
            q(&format!(
                "SELECT name FROM files WHERE full_path LIKE '{dir}/%' AND kind = 'file' ORDER BY name"
            )),
            [["a.txt"], ["b.md"]]
        );
        // Conditions fsd can't take are SQLite's alone.
        assert_eq!(
            q(&format!(
                "SELECT name FROM files WHERE path GLOB '{dir}/*' AND name GLOB '*.MD'"
            )),
            Vec::<Vec<String>>::new()
        );
        assert_eq!(
            q(&format!(
                "SELECT name FROM files WHERE full_path = '{dir}/inner/b.md' AND size >= 2"
            )),
            [["b.md"]]
        );
        assert_eq!(
            q("SELECT count(*) FROM files WHERE name = 'b.md' AND extension = 'md'")[0][0],
            "1"
        );
        assert_eq!(q("SELECT count(*) FROM files WHERE name = NULL"), [["0"]]);
        assert!(s.count(&files()).unwrap() >= 3);
        assert!(run(&s, "DELETE FROM files").is_err());
    }

    /// A file `name` holding `text`, in a folder of its own, opened as a table.
    fn delimited(name: &str, text: &str) -> (tempfile::TempDir, FsidSession) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(name);
        std::fs::write(&path, text).unwrap();
        let d = crate::db::fsid::delimited::Delimited::open(&path).unwrap();
        (dir, FsidSession::delimited(d))
    }

    #[test]
    fn delimited_text_reads_as_a_table() {
        let (_dir, s) = delimited(
            "2024 sales.csv",
            "\u{feff}zip,city,\"amount\",amount\n\
             02134,\"Boston, MA\",12,1.5\n\
             10001,New York,,2\n\
             94103,\"San \"\"SF\"\"\",7,x\n",
        );
        let t = &s.tables[0];
        assert_eq!(t.name, "t2024_sales");
        assert_eq!(
            t.columns,
            [
                ("zip", "TEXT"),
                ("city", "TEXT"),
                ("amount", "INTEGER"),
                ("amount_2", "TEXT")
            ]
            .map(|(n, ty)| (n.to_string(), ty.to_string()))
        );
        assert_eq!(
            run(
                &s,
                "SELECT zip, city, amount, typeof(amount) FROM t2024_sales"
            )
            .unwrap(),
            [
                ["02134", "Boston, MA", "12", "integer"],
                ["10001", "New York", "NULL", "null"],
                ["94103", "San \"SF\"", "7", "integer"],
            ]
        );
        assert_eq!(
            run(
                &s,
                "SELECT sum(amount), count(*) FROM t2024_sales WHERE amount > 7"
            )
            .unwrap(),
            [["12", "1"]]
        );
        let table = TableRef {
            schema: SCHEMA.into(),
            name: "t2024_sales".into(),
        };
        assert_eq!(s.count(&table).unwrap(), 3);
        let browse = s
            .open(
                Query::Table {
                    table: table.clone(),
                    sort: Some(Sort {
                        column: "amount_2".into(),
                        desc: true,
                    }),
                    filter: None,
                },
                10,
            )
            .unwrap();
        assert_eq!(browse.page.rows.len(), 3);
        assert_eq!(show(&browse.page.rows[0][3]), "x");
        assert!(run(&s, "DELETE FROM t2024_sales").is_err());
        assert!(
            s.structure(&table).unwrap().create[0].starts_with("CREATE TABLE t2024_sales(zip TEXT")
        );
    }

    #[test]
    fn delimited_text_without_a_header_or_with_tabs() {
        let (_dir, s) = delimited("n.tsv", "1\t2.5\n3\t4\n5");
        let t = &s.tables[0];
        assert_eq!(t.name, "n");
        assert_eq!(
            t.columns,
            [("column1", "INTEGER"), ("column2", "REAL")]
                .map(|(n, ty)| (n.to_string(), ty.to_string()))
        );
        assert_eq!(
            run(&s, "SELECT column1, column2, typeof(column2) FROM n").unwrap(),
            [
                ["1", "2.5", "real"],
                ["3", "4.0", "real"],
                ["5", "NULL", "null"]
            ]
        );
        // A keyword as a name is quoted where Ferry writes it.
        let (_dir, s) = delimited("order.csv", "group;select\na;b\n");
        assert_eq!(s.tables[0].columns[0].0, "group");
        assert_eq!(run(&s, "SELECT \"group\" FROM \"order\"").unwrap(), [["a"]]);
        let o = s
            .open(
                Query::Table {
                    table: TableRef {
                        schema: SCHEMA.into(),
                        name: "order".into(),
                    },
                    sort: Some(Sort {
                        column: "select".into(),
                        desc: false,
                    }),
                    filter: None,
                },
                10,
            )
            .unwrap();
        assert_eq!(o.page.rows.len(), 1);
        // An empty file is one empty column.
        let (_dir, s) = delimited("empty.csv", "");
        assert!(run(&s, "SELECT * FROM empty").unwrap().is_empty());
    }

    /// `FERRY_TEST_CSV`, a big file, counted and grouped by its first column.
    #[test]
    #[ignore]
    fn a_big_delimited_file() {
        let path = std::env::var("FERRY_TEST_CSV").expect("FERRY_TEST_CSV");
        let start = Instant::now();
        let d = crate::db::fsid::delimited::Delimited::open(Path::new(&path)).unwrap();
        let (name, first) = (d.table.clone(), table::quote(&d.columns[0].0));
        let s = FsidSession::delimited(d);
        println!("opened in {:?}", start.elapsed());
        let start = Instant::now();
        let n = run(&s, &format!("SELECT count(*) FROM {}", table::quote(&name))).unwrap();
        println!("{} rows counted in {:?}", n[0][0], start.elapsed());
        let start = Instant::now();
        let g = run(
            &s,
            &format!(
                "SELECT {first} % 10, count(*) FROM {} GROUP BY 1",
                table::quote(&name)
            ),
        )
        .unwrap();
        println!("{} groups in {:?}", g.len(), start.elapsed());
    }

    const LIST: &str = "Filename,Size,Date Modified,Date Created,Attributes\r\n\
        \"D:\\a\\\",,133395680008674360,,16\r\n\
        \"D:\\a\\b.txt\",5,133395680008674360,,32\r\n\
        \r\n\
        ,7,,,\r\n\
        \"D:\\c, d.txt\",9,,,\r\n";

    fn editable(dir: &std::path::Path) -> (FsidSession, std::path::PathBuf) {
        let file = dir.join("list.efu");
        std::fs::write(&file, LIST).unwrap();
        let dev = ferry_core::device::Device::new(Box::new(ferry_core::local::Local));
        let s = crate::db::fsid::open_for_changes(
            Arc::new(dev),
            &ferry_core::platform::app_path(&file),
        )
        .unwrap();
        (s, file)
    }

    fn browse(s: &FsidSession, filter: &str) -> Opened {
        let filter = (!filter.is_empty()).then(|| filter.to_string());
        let (table, sort) = (files(), None);
        let q = Query::Table {
            table,
            sort,
            filter,
        };
        s.open(q, 100).unwrap()
    }

    #[test]
    fn sql_changes_a_lists_rows() {
        let dir = tempfile::tempdir().unwrap();
        let (s, file) = editable(dir.path());
        let text = || std::fs::read_to_string(&file).unwrap();
        let change = |q: &str| s.open(sql(q), 10).map(|o| (o.changed, o.cursor));
        assert_eq!(
            change("UPDATE files SET Size = Size + 1 WHERE Size > 0"),
            Ok((Some(2), None))
        );
        // Only the sizes: the date's ticks, the folder's `\` and the rows not read stay.
        assert_eq!(text(), LIST.replace(",5,", ",6,").replace(",9,", ",10,"));
        let before = text();
        assert_eq!(
            change("DELETE FROM files WHERE Size = 6"),
            Ok((Some(1), None))
        );
        assert_eq!(
            text(),
            before.replace("\"D:\\a\\b.txt\",6,133395680008674360,,32\r\n", "")
        );
        change(
            "INSERT INTO files (Filename, Size, \"Date Modified\") \
             VALUES ('D:\\new, 1.txt', '', '1970-01-02'), ('D:\\n.txt', 3, NULL)",
        )
        .unwrap();
        assert_eq!(
            run(&s, "SELECT * FROM files WHERE Filename LIKE 'D:\\n%'").unwrap(),
            [
                [
                    "D:\\new, 1.txt",
                    "NULL",
                    "1970-01-02 00:00:00",
                    "NULL",
                    "NULL"
                ],
                ["D:\\n.txt", "3", "NULL", "NULL", "NULL"]
            ]
        );
        assert_eq!(s.count(&files()).unwrap(), 4);

        // One bad row, and none of the statement's changes are written.
        let before = text();
        for q in [
            "UPDATE files SET Size = Size - 5",
            "UPDATE files SET Size = 1.5",
            "UPDATE files SET Filename = NULL",
            "UPDATE files SET Filename = ' a'",
            "UPDATE files SET Attributes = 4294967296",
            "UPDATE files SET \"Date Created\" = 'today'",
            "UPDATE files SET rowid = rowid + 1",
            "INSERT INTO files (Size) VALUES (1)",
            "INSERT INTO files (rowid, Filename) VALUES (1, 'a')",
            "DELETE FROM files RETURNING Filename",
        ] {
            assert!(change(q).is_err(), "{q}");
            assert_eq!(text(), before, "{q}");
        }
        let out = dir.path().join("out.db");
        for q in [
            format!("ATTACH '{}' AS x", out.display()),
            "DELETE FROM meta".into(),
            "INSERT INTO header VALUES ('a', 'b')".into(),
            "DROP TABLE files".into(),
            "CREATE TEMP TABLE t(x)".into(),
            "PRAGMA writable_schema = 1".into(),
            "BEGIN".into(),
        ] {
            assert_eq!(change(&q).unwrap_err(), FILES_ONLY, "{q}");
        }
        assert!(!out.exists());
        assert_eq!(text(), before);
        assert!(run(&s, "EXPLAIN DELETE FROM files").is_ok());
        assert_eq!(text(), before);
    }

    #[test]
    fn the_grid_changes_a_lists_rows() {
        let dir = tempfile::tempdir().unwrap();
        let (s, file) = editable(dir.path());
        let text = || std::fs::read_to_string(&file).unwrap();
        let set = |row, col, v: &str| {
            vec![Edit::Update {
                row,
                set: vec![(col, Some(v.to_string()))],
            }]
        };
        assert!(s.backs_up());
        // The rows' numbers are kept, not shown.
        let o = browse(&s, "Size = 9");
        assert_eq!(o.columns.len(), 5);
        assert_eq!(show(&o.page.rows[0][0]), "D:\\c, d.txt");
        let c = o.cursor.unwrap();
        let a = s.apply(c, set(0, 0, "D:\\it's.txt"), true).unwrap();
        assert_eq!(
            a.sql,
            ["UPDATE files SET Filename = 'D:\\it''s.txt' WHERE Filename = 'D:\\c, d.txt'"]
        );
        assert_eq!(text(), LIST);
        assert!(
            s.apply(c, set(1, 0, "x"), false)
                .unwrap_err()
                .contains("Row 2")
        );
        // What's shown already is no change.
        let same = s.apply(c, set(0, 1, "9"), false).unwrap();
        assert_eq!((same.backup, text()), (None, LIST.to_string()));

        let a = s.apply(c, set(0, 0, "D:\\it's.txt"), false).unwrap();
        assert_eq!(a.changed, 1);
        let backup = ferry_core::platform::native(&a.backup.unwrap());
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), LIST);
        std::fs::remove_file(backup).unwrap();
        let saved = text();
        assert!(saved.ends_with("\"D:\\it's.txt\",9,,,\r\n"), "{saved}");
        // The rows shown are from before that change.
        assert!(
            s.apply(c, set(0, 1, "1"), false)
                .unwrap_err()
                .contains("Refresh")
        );

        let c = browse(&s, "").cursor.unwrap();
        s.apply(c, vec![Edit::Delete { row: 1 }], false).unwrap();
        assert_eq!(browse(&s, "").page.rows.len(), 2);

        // Another program's change isn't written over.
        let c = browse(&s, "").cursor.unwrap();
        std::fs::write(&file, LIST).unwrap();
        let e = s.apply(c, set(0, 1, "1"), false).unwrap_err();
        assert!(e.contains("another program"), "{e}");
        assert!(s.open(sql("DELETE FROM files"), 10).is_err());
        assert_eq!(text(), LIST);
        // The other tables have no rows to change.
        let header = Query::Table {
            table: TableRef {
                schema: SCHEMA.into(),
                name: "header".into(),
            },
            sort: None,
            filter: None,
        };
        let c = s.open(header, 10).unwrap().cursor.unwrap();
        assert!(s.apply(c, set(0, 1, "1"), true).is_err());
    }
}
