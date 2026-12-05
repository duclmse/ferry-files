//! A MySQL session: the browsing connection, the SQL connection's thread, and cancelling.

use crate::sqltext::{changes_rows, from, quote, reads};
use crate::value::{decode, type_name, Kept, V};
use crate::Settings;
use ferry_db_protocol::export::{self, Dialect, Format, Val, Writer};
use ferry_db_protocol::{
    Applied, ColumnInfo, Edit, ForeignKey, Full, IndexInfo, Node, Opened, Page, Query, Result,
    Session, Sort, Structure, TableRef,
};
use mysql::prelude::Queryable;
use mysql::{Column, Conn, Opts, Params, QueryResult, Row, Text, TxOpts, Value};
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The server's message as a sentence.
fn sentence(s: &str) -> String {
    let mut out = s.trim().to_string();
    if !out.ends_with(['.', '!', '?']) {
        out.push('.');
    }
    out
}

/// MySQL's error in plain words where it has a common cause.
pub fn plain(e: &mysql::Error) -> String {
    match e {
        mysql::Error::MySqlError(m) => match m.code {
            1317 => "Stopped.".into(),
            1792 => "This connection is read-only, so it can't change the database.".into(),
            1045 => "The server refused the user or password.".into(),
            _ => sentence(&m.message),
        },
        mysql::Error::IoError(io)
            if matches!(
                io.kind(),
                std::io::ErrorKind::BrokenPipe
                    | std::io::ErrorKind::ConnectionReset
                    | std::io::ErrorKind::ConnectionAborted
                    | std::io::ErrorKind::UnexpectedEof
            ) =>
        {
            "The connection to the server was lost. Connect again.".into()
        }
        e => sentence(&e.to_string()),
    }
}

fn gone_cursor() -> String {
    "These results were closed. Run the query again.".into()
}

/// A text column of an information_schema row.
fn text(r: &Row, i: usize) -> String {
    opt_text(r, i).unwrap_or_default()
}

fn opt_text(r: &Row, i: usize) -> Option<String> {
    match r.as_ref(i)? {
        Value::NULL => None,
        Value::Bytes(b) => Some(String::from_utf8_lossy(b).into_owned()),
        Value::Int(n) => Some(n.to_string()),
        Value::UInt(n) => Some(n.to_string()),
        v => Some(v.as_sql(true)),
    }
}

fn int(r: &Row, i: usize) -> i64 {
    opt_text(r, i).and_then(|s| s.parse().ok()).unwrap_or(0)
}

fn params(v: Vec<Value>) -> Params {
    if v.is_empty() {
        Params::Empty
    } else {
        Params::Positional(v)
    }
}

/// Marks a connection busy while a call runs on it, so `cancel` knows what to stop.
struct Busy<'a>(&'a AtomicBool);

impl<'a> Busy<'a> {
    fn on(flag: &'a AtomicBool) -> Busy<'a> {
        flag.store(true, Ordering::SeqCst);
        Busy(flag)
    }
}

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// Stops what connection `id` is running, from a connection of its own.
fn kill(opts: &Opts, id: u32) {
    match Conn::new(opts.clone()) {
        Ok(mut c) => {
            if let Err(e) = c.query_drop(format!("KILL QUERY {id}")) {
                eprintln!("Couldn't stop the query: {e}");
            }
        }
        Err(e) => eprintln!("Couldn't connect to stop the query: {e}"),
    }
}

/// What both connections share.
struct Shared {
    /// For a connection that stops another's query; no read-only setting, which KILL doesn't
    /// need.
    kill_opts: Opts,
    meta_id: u32,
    sql_id: u32,
    meta_busy: AtomicBool,
    sql_busy: AtomicBool,
}

impl Shared {
    fn kill_sql(&self) {
        kill(&self.kill_opts, self.sql_id);
    }
}

/// Where a cursor is.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Table,
    Sql,
}

pub struct MySession {
    shared: Arc<Shared>,
    allow: bool,
    /// The browsing connection and the tables open on it.
    meta: Mutex<Meta>,
    /// To the SQL connection's thread.
    sql: Mutex<mpsc::Sender<Job>>,
    kinds: Mutex<HashMap<u32, Kind>>,
    next: AtomicU32,
}

const READ_ONLY: &str = "SET SESSION TRANSACTION READ ONLY";

impl MySession {
    pub fn open(s: &Settings, allow: bool) -> Result<MySession> {
        let init: &[&str] = if allow { &[] } else { &[READ_ONLY] };
        let (mut meta, ssl) = s.connect(true, init)?;
        let (mut sql, _) = s.connect(false, init)?;
        // A read-only session that the server doesn't make read-only isn't one.
        if !allow {
            for c in [&mut meta, &mut sql] {
                let ro: Option<i64> = c
                    .query_first("SELECT @@SESSION.transaction_read_only")
                    .or_else(|_| c.query_first("SELECT @@SESSION.tx_read_only"))
                    .map_err(|e| plain(&e))?;
                if ro != Some(1) {
                    return Err(
                        "The server didn't make the connection read-only, so Ferry won't use it \
                         without changes allowed."
                            .into(),
                    );
                }
            }
        }
        let shared = Arc::new(Shared {
            kill_opts: s.opts(ssl, false, &[]),
            meta_id: meta.connection_id(),
            sql_id: sql.connection_id(),
            meta_busy: AtomicBool::new(false),
            sql_busy: AtomicBool::new(false),
        });
        let (tx, rx) = mpsc::channel();
        let for_thread = shared.clone();
        std::thread::Builder::new()
            .name("sql".into())
            .spawn(move || SqlThread::new(for_thread).run(sql, rx))
            .map_err(|e| format!("Couldn't start the SQL connection's thread: {e}"))?;
        Ok(MySession {
            shared,
            allow,
            meta: Mutex::new(Meta {
                conn: meta,
                tables: HashMap::new(),
            }),
            sql: Mutex::new(tx),
            kinds: Mutex::default(),
            next: AtomicU32::new(1),
        })
    }

    fn kind(&self, cursor: u32) -> Option<Kind> {
        lock(&self.kinds).get(&cursor).copied()
    }

    /// Asks the SQL connection's thread and waits for its answer.
    fn ask<T>(&self, job: impl FnOnce(mpsc::Sender<Result<T>>) -> Job) -> Result<T> {
        let (tx, rx) = mpsc::channel();
        lock(&self.sql)
            .send(job(tx))
            .map_err(|_| "The SQL connection stopped. Connect again.".to_string())?;
        rx.recv()
            .map_err(|_| "The SQL connection stopped. Connect again.".to_string())?
    }

    fn meta(&self) -> (MutexGuard<'_, Meta>, Busy<'_>) {
        let m = lock(&self.meta);
        (m, Busy::on(&self.shared.meta_busy))
    }
}

impl Drop for MySession {
    fn drop(&mut self) {
        // An unfinished result would otherwise be read to its end first.
        if self.shared.sql_busy.load(Ordering::SeqCst) {
            self.shared.kill_sql();
        }
    }
}

impl Session for MySession {
    fn tree(&self, at: &[String]) -> Result<Vec<Node>> {
        let (mut m, _busy) = self.meta();
        m.tree(at)
    }

    fn structure(&self, table: &TableRef) -> Result<Structure> {
        let (mut m, _busy) = self.meta();
        m.structure(table)
    }

    fn count(&self, table: &TableRef) -> Result<u64> {
        let (mut m, _busy) = self.meta();
        let n: Option<u64> = m
            .conn
            .query_first(format!("SELECT COUNT(*) FROM {}", from(table)))
            .map_err(|e| plain(&e))?;
        Ok(n.unwrap_or(0))
    }

    fn open(&self, query: Query, rows: usize) -> Result<Opened> {
        let started = Instant::now();
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let mut opened = match query {
            Query::Sql { sql, .. } => {
                if sql.trim().is_empty() {
                    return Err("There's no SQL to run.".into());
                }
                if !self.allow {
                    reads(&sql)?;
                }
                lock(&self.kinds).insert(id, Kind::Sql);
                let r = self.ask(|reply| Job::Open {
                    sql,
                    rows,
                    id,
                    reply,
                });
                if r.as_ref().map_or(true, |o| o.cursor.is_none()) {
                    lock(&self.kinds).remove(&id);
                }
                r?
            }
            Query::Table {
                table,
                sort,
                filter,
            } => {
                let (mut m, _busy) = self.meta();
                let o = m.open_table(id, table, sort, filter, rows)?;
                lock(&self.kinds).insert(id, Kind::Table);
                o
            }
        };
        opened.ms = started.elapsed().as_millis() as u64;
        Ok(opened)
    }

    fn fetch(&self, cursor: u32, rows: usize) -> Result<Page> {
        match self.kind(cursor) {
            Some(Kind::Table) => {
                let (mut m, _busy) = self.meta();
                let Meta { conn, tables } = &mut *m;
                let c = tables.get_mut(&cursor).ok_or_else(gone_cursor)?;
                c.fetch(conn, rows)
            }
            Some(Kind::Sql) => self.ask(|reply| Job::Fetch {
                id: cursor,
                rows,
                reply,
            }),
            None => Err(gone_cursor()),
        }
    }

    fn close_cursor(&self, cursor: u32) {
        match lock(&self.kinds).remove(&cursor) {
            Some(Kind::Table) => {
                lock(&self.meta).tables.remove(&cursor);
            }
            Some(Kind::Sql) => {
                let _ = lock(&self.sql).send(Job::Close { id: cursor });
            }
            None => {}
        }
    }

    fn cell(&self, cursor: u32, row: u64, col: usize) -> Result<Full> {
        match self.kind(cursor) {
            Some(Kind::Table) => {
                let (mut m, _busy) = self.meta();
                let Meta { conn, tables } = &mut *m;
                let c = tables.get(&cursor).ok_or_else(gone_cursor)?;
                c.cell(conn, row, col)
            }
            Some(Kind::Sql) => self.ask(|reply| Job::Cell {
                id: cursor,
                row,
                col,
                reply,
            }),
            None => Err(gone_cursor()),
        }
    }

    fn cancel(&self) {
        // Connecting may take a moment: not on the thread that reads Ferry's requests.
        let shared = self.shared.clone();
        std::thread::spawn(move || {
            if shared.sql_busy.load(Ordering::SeqCst) {
                kill(&shared.kill_opts, shared.sql_id);
            }
            if shared.meta_busy.load(Ordering::SeqCst) {
                kill(&shared.kill_opts, shared.meta_id);
            }
        });
    }

    fn apply(&self, cursor: u32, edits: Vec<Edit>, dry_run: bool) -> Result<Applied> {
        if !self.allow {
            return Err("This connection is read-only, so it can't change the database.".into());
        }
        if self.kind(cursor) != Some(Kind::Table) {
            return Err("Only a table's rows can be changed here. Open the table again.".into());
        }
        let (mut m, _busy) = self.meta();
        m.apply(cursor, edits, dry_run)
    }

    fn export(&self, query: Query, format: Format, to: &Path) -> Result<u64> {
        let (sql, table) = match query {
            Query::Sql { sql, .. } => {
                reads(&sql).map_err(|_| "Only a query that reads rows can be exported.")?;
                (sql, vec!["results".to_string()])
            }
            Query::Table {
                table,
                sort,
                filter,
            } => {
                let mut sql = format!("SELECT * FROM {}", from(&table));
                if let Some(f) = filter.filter(|f| !f.trim().is_empty()) {
                    sql += &format!(" WHERE ({f})");
                }
                if let Some(s) = sort {
                    sql += &format!(
                        " ORDER BY {}{}",
                        quote(&s.column),
                        if s.desc { " DESC" } else { "" }
                    );
                }
                (sql, vec![table.schema, table.name])
            }
        };
        let (mut m, _busy) = self.meta();
        let mut result = m.conn.query_iter(&sql).map_err(|e| plain(&e))?;
        let cols: Vec<Column> = result.columns().as_ref().to_vec();
        if cols.is_empty() {
            return Err("Only a query that reads rows can be exported.".into());
        }
        let file = std::fs::File::create(to)
            .map_err(|e| format!("Couldn't write {}: {e}", to.display()))?;
        let names = cols.iter().map(|c| c.name_str().into_owned()).collect();
        let mut w = Writer::new(
            std::io::BufWriter::new(file),
            format,
            Dialect::Mysql,
            names,
            &table,
        )?;
        for row in result.by_ref() {
            let row = row.map_err(|e| plain(&e))?;
            let vals: Vec<Val> = cols
                .iter()
                .enumerate()
                .map(|(i, c)| decode(c, row.as_ref(i).unwrap_or(&Value::NULL)).val())
                .collect();
            w.row(&vals)?;
        }
        w.finish()
    }
}

/// The browsing connection.
struct Meta {
    conn: Conn,
    tables: HashMap<u32, TableCursor>,
}

const SYSTEM: &str = "'mysql', 'information_schema', 'performance_schema', 'sys'";

impl Meta {
    fn rows(&mut self, sql: &str, p: Vec<Value>) -> Result<Vec<Row>> {
        self.conn.exec(sql, params(p)).map_err(|e| plain(&e))
    }

    fn tree(&mut self, at: &[String]) -> Result<Vec<Node>> {
        match at {
            [] => {
                let rows = self.rows(
                    &format!(
                        "SELECT SCHEMA_NAME FROM information_schema.SCHEMATA \
                         ORDER BY SCHEMA_NAME IN ({SYSTEM}), SCHEMA_NAME"
                    ),
                    vec![],
                )?;
                Ok(rows
                    .iter()
                    .map(|r| Node::new(text(r, 0), "schema", "", false))
                    .collect())
            }
            [schema] => {
                let rows = self.rows(
                    "SELECT TABLE_NAME, TABLE_TYPE FROM information_schema.TABLES \
                     WHERE TABLE_SCHEMA = ? ORDER BY TABLE_NAME",
                    vec![schema.as_str().into()],
                )?;
                Ok(rows
                    .iter()
                    .map(|r| {
                        let ty = text(r, 1);
                        let view = ty.contains("VIEW");
                        let detail = match ty.as_str() {
                            "SYSTEM VIEW" => "system",
                            "SEQUENCE" => "sequence",
                            "SYSTEM VERSIONED" => "versioned",
                            _ => "",
                        };
                        Node::new(
                            text(r, 0),
                            if view { "view" } else { "table" },
                            detail,
                            false,
                        )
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
                        let detail = if c.pk > 0 {
                            format!("{} · key", c.decl)
                        } else {
                            c.decl
                        };
                        Node::new(c.name, "column", detail, true)
                    })
                    .collect();
                nodes.extend(
                    self.indexes(&t)?
                        .into_iter()
                        .map(|i| Node::new(i.name, "index", i.columns.join(", "), true)),
                );
                let triggers = self.rows(
                    "SELECT TRIGGER_NAME FROM information_schema.TRIGGERS \
                     WHERE EVENT_OBJECT_SCHEMA = ? AND EVENT_OBJECT_TABLE = ? ORDER BY TRIGGER_NAME",
                    vec![schema.as_str().into(), table.as_str().into()],
                )?;
                nodes.extend(
                    triggers
                        .iter()
                        .map(|r| Node::new(text(r, 0), "trigger", "", true)),
                );
                Ok(nodes)
            }
            _ => Ok(Vec::new()),
        }
    }

    /// The table's kind: "table" or "view"; an error when there's no such table.
    fn kind(&mut self, t: &TableRef) -> Result<String> {
        let rows = self.rows(
            "SELECT TABLE_TYPE FROM information_schema.TABLES WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ?",
            vec![t.schema.as_str().into(), t.name.as_str().into()],
        )?;
        let r = rows
            .first()
            .ok_or_else(|| format!("There's no table called “{}” in {}.", t.name, t.schema))?;
        Ok(if text(r, 0).contains("VIEW") {
            "view"
        } else {
            "table"
        }
        .into())
    }

    fn columns(&mut self, t: &TableRef) -> Result<Vec<ColumnInfo>> {
        let rows = self.rows(
            "SELECT c.COLUMN_NAME, c.COLUMN_TYPE, c.IS_NULLABLE, c.COLUMN_DEFAULT, \
             (SELECT s.SEQ_IN_INDEX FROM information_schema.STATISTICS s \
              WHERE s.TABLE_SCHEMA = c.TABLE_SCHEMA AND s.TABLE_NAME = c.TABLE_NAME \
              AND s.INDEX_NAME = 'PRIMARY' AND s.COLUMN_NAME = c.COLUMN_NAME) \
             FROM information_schema.COLUMNS c WHERE c.TABLE_SCHEMA = ? AND c.TABLE_NAME = ? \
             ORDER BY c.ORDINAL_POSITION",
            vec![t.schema.as_str().into(), t.name.as_str().into()],
        )?;
        Ok(rows
            .iter()
            .map(|r| ColumnInfo {
                name: text(r, 0),
                decl: text(r, 1),
                not_null: text(r, 2) == "NO",
                default: opt_text(r, 3),
                pk: int(r, 4) as u32,
            })
            .collect())
    }

    fn indexes(&mut self, t: &TableRef) -> Result<Vec<IndexInfo>> {
        let rows = self.rows(
            "SELECT INDEX_NAME, NON_UNIQUE, COLUMN_NAME FROM information_schema.STATISTICS \
             WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? ORDER BY INDEX_NAME = 'PRIMARY' DESC, \
             INDEX_NAME, SEQ_IN_INDEX",
            vec![t.schema.as_str().into(), t.name.as_str().into()],
        )?;
        let mut out: Vec<IndexInfo> = Vec::new();
        for r in &rows {
            let name = text(r, 0);
            // A functional index's part has no column (MySQL 8).
            let col = opt_text(r, 2).unwrap_or_else(|| "(expression)".into());
            match out.last_mut() {
                Some(i) if i.name == name => i.columns.push(col),
                _ => {
                    let unique = int(r, 1) == 0;
                    out.push(IndexInfo {
                        origin: if name == "PRIMARY" {
                            "pk"
                        } else if unique {
                            "u"
                        } else {
                            "c"
                        }
                        .into(),
                        name,
                        unique,
                        columns: vec![col],
                    });
                }
            }
        }
        Ok(out)
    }

    fn structure(&mut self, t: &TableRef) -> Result<Structure> {
        let kind = self.kind(t)?;
        let columns = self.columns(t)?;
        let indexes = self.indexes(t)?;
        let rows = self.rows(
            "SELECT CONSTRAINT_NAME, COLUMN_NAME, REFERENCED_TABLE_SCHEMA, REFERENCED_TABLE_NAME, \
             REFERENCED_COLUMN_NAME FROM information_schema.KEY_COLUMN_USAGE \
             WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? AND REFERENCED_TABLE_NAME IS NOT NULL \
             ORDER BY CONSTRAINT_NAME, ORDINAL_POSITION",
            vec![t.schema.as_str().into(), t.name.as_str().into()],
        )?;
        let mut foreign: Vec<(String, ForeignKey)> = Vec::new();
        for r in &rows {
            let name = text(r, 0);
            let (schema, table) = (text(r, 2), text(r, 3));
            match foreign.last_mut() {
                Some((n, f)) if *n == name => {
                    f.from.push(text(r, 1));
                    f.to.push(text(r, 4));
                }
                _ => foreign.push((
                    name,
                    ForeignKey {
                        from: vec![text(r, 1)],
                        table: if schema == t.schema {
                            table
                        } else {
                            format!("{schema}.{table}")
                        },
                        to: vec![text(r, 4)],
                    },
                )),
            }
        }
        let mut create = Vec::new();
        let made: Option<Row> = self
            .conn
            .query_first(format!("SHOW CREATE TABLE {}", from(t)))
            .map_err(|e| plain(&e))?;
        if let Some(sql) = made.as_ref().and_then(|r| opt_text(r, 1)) {
            create.push(sql);
        }
        let triggers = self.rows(
            "SELECT TRIGGER_NAME FROM information_schema.TRIGGERS \
             WHERE EVENT_OBJECT_SCHEMA = ? AND EVENT_OBJECT_TABLE = ? ORDER BY TRIGGER_NAME",
            vec![t.schema.as_str().into(), t.name.as_str().into()],
        )?;
        for r in &triggers {
            let name = format!("{}.{}", quote(&t.schema), quote(&text(r, 0)));
            let made: Option<Row> = self
                .conn
                .query_first(format!("SHOW CREATE TRIGGER {name}"))
                .map_err(|e| plain(&e))?;
            if let Some(sql) = made.as_ref().and_then(|r| opt_text(r, 2)) {
                create.push(sql);
            }
        }
        Ok(Structure {
            kind,
            columns,
            indexes,
            foreign: foreign.into_iter().map(|(_, f)| f).collect(),
            create,
            rowid: false,
        })
    }

    fn open_table(
        &mut self,
        id: u32,
        t: TableRef,
        sort: Option<Sort>,
        filter: Option<String>,
        n: usize,
    ) -> Result<Opened> {
        let view = self.kind(&t)? == "view";
        let cols = self.columns(&t)?;
        if let Some(s) = &sort {
            if !cols.iter().any(|c| c.name == s.column) {
                return Err(format!("There's no column called “{}”.", s.column));
            }
        }
        let mut pk: Vec<&ColumnInfo> = cols.iter().filter(|c| c.pk > 0).collect();
        pk.sort_by_key(|c| c.pk);
        let mut c = TableCursor {
            from: from(&t),
            view,
            key: pk.into_iter().map(|c| c.name.clone()).collect(),
            filter: filter.filter(|f| !f.trim().is_empty()),
            sort,
            decls: cols.into_iter().map(|c| (c.name, c.decl)).collect(),
            cols: Vec::new(),
            key_at: Vec::new(),
            after: None,
            keys: Vec::new(),
            rows: 0,
            done: false,
            kept: Kept::default(),
        };
        let page = c.fetch(&mut self.conn, n)?;
        let columns = c
            .cols
            .iter()
            .map(|col| {
                let name = col.name_str().into_owned();
                let decl = c
                    .decls
                    .get(&name)
                    .cloned()
                    .unwrap_or_else(|| type_name(col));
                ferry_db_protocol::Column {
                    name,
                    decl: Some(decl),
                }
            })
            .collect();
        let paging = Some(if c.by_key() { "key" } else { "offset" }.to_string());
        self.tables.insert(id, c);
        Ok(Opened {
            cursor: Some(id),
            columns,
            page,
            changed: None,
            paging,
            ms: 0,
        })
    }

    fn apply(&mut self, cursor: u32, edits: Vec<Edit>, dry_run: bool) -> Result<Applied> {
        let Meta { conn, tables } = self;
        let c = tables.get(&cursor).ok_or_else(gone_cursor)?;
        if c.view {
            return Err(
                "A view's rows can't be changed. Change the table it shows instead.".into(),
            );
        }
        if c.key.is_empty() {
            return Err(
                "This table has no primary key, so Ferry can't tell its rows apart safely. Change \
                 it with SQL instead."
                    .into(),
            );
        }
        let col = |i: usize| -> Result<String> {
            c.cols
                .get(i)
                .map(|col| quote(&col.name_str()))
                .ok_or_else(|| "That column isn't there any more. Open the table again.".into())
        };
        let shown = |v: &Option<String>| {
            export::literal(&v.clone().map_or(Val::Null, Val::Text), Dialect::Mysql)
        };
        let param = |v: &Option<String>| v.clone().map_or(Value::NULL, Value::from);
        // Each statement, its values, how it's shown, and the row it's for.
        let mut todo: Vec<(String, Vec<Value>, String, String)> = Vec::new();
        let mut new_rows = 0;
        for e in &edits {
            let key_of = |row: u64| {
                c.keys.get(row as usize).ok_or_else(|| {
                    format!(
                        "Row {} isn't loaded any more. Refresh, then make the change again.",
                        row + 1
                    )
                })
            };
            let where_ = |key: &[Value]| {
                let test: Vec<String> = c.key.iter().map(|k| format!("{} = ?", quote(k))).collect();
                let shown: Vec<String> = c
                    .key
                    .iter()
                    .zip(&c.key_at)
                    .zip(key)
                    .map(|((k, &at), v)| {
                        let v = decode(&c.cols[at], v).val();
                        format!("{} = {}", quote(k), export::literal(&v, Dialect::Mysql))
                    })
                    .collect();
                (test.join(" AND "), shown.join(" AND "))
            };
            match e {
                Edit::Update { row, set } => {
                    if set.is_empty() {
                        continue;
                    }
                    let key = key_of(*row)?;
                    let mut sets = Vec::new();
                    let mut shown_sets = Vec::new();
                    let mut vals = Vec::new();
                    for (i, v) in set {
                        let name = col(*i)?;
                        sets.push(format!("{name} = ?"));
                        shown_sets.push(format!("{name} = {}", shown(v)));
                        vals.push(param(v));
                    }
                    let (w, sw) = where_(key);
                    vals.extend(key.iter().cloned());
                    todo.push((
                        format!("UPDATE {} SET {} WHERE {w}", c.from, sets.join(", ")),
                        vals,
                        format!(
                            "UPDATE {} SET {} WHERE {sw};",
                            c.from,
                            shown_sets.join(", ")
                        ),
                        format!("Row {}", row + 1),
                    ));
                }
                Edit::Insert { values } => {
                    new_rows += 1;
                    let mut cols = Vec::new();
                    let mut shown_vals = Vec::new();
                    let mut vals = Vec::new();
                    for (i, v) in values {
                        cols.push(col(*i)?);
                        shown_vals.push(shown(v));
                        vals.push(param(v));
                    }
                    let marks = vec!["?"; vals.len()].join(", ");
                    todo.push((
                        format!(
                            "INSERT INTO {} ({}) VALUES ({marks})",
                            c.from,
                            cols.join(", ")
                        ),
                        vals,
                        format!(
                            "INSERT INTO {} ({}) VALUES ({});",
                            c.from,
                            cols.join(", "),
                            shown_vals.join(", ")
                        ),
                        format!("New row {new_rows}"),
                    ));
                }
                Edit::Delete { row } => {
                    let key = key_of(*row)?;
                    let (w, sw) = where_(key);
                    todo.push((
                        format!("DELETE FROM {} WHERE {w}", c.from),
                        key.clone(),
                        format!("DELETE FROM {} WHERE {sw};", c.from),
                        format!("Row {}", row + 1),
                    ));
                }
            }
        }
        let sql: Vec<String> = todo.iter().map(|t| t.2.clone()).collect();
        if dry_run {
            return Ok(Applied {
                sql,
                changed: 0,
                backup: None,
            });
        }
        let mut tx = conn
            .start_transaction(TxOpts::default())
            .map_err(|e| plain(&e))?;
        let mut changed = 0;
        for (q, vals, _, what) in todo {
            tx.exec_drop(&q, params(vals))
                .map_err(|e| format!("{what}: {}", plain(&e)))?;
            let n = tx.affected_rows();
            if n != 1 {
                // Dropping the transaction rolls it back.
                return Err(if n == 0 {
                    format!(
                        "{what} isn't there any more, so nothing was saved. Refresh to see the \
                         table as it is now."
                    )
                } else {
                    format!("{what} matches {n} rows, so nothing was saved.")
                });
            }
            changed += 1;
        }
        tx.commit().map_err(|e| plain(&e))?;
        Ok(Applied {
            sql,
            changed,
            backup: None,
        })
    }
}

/// A table's rows, a page per query.
struct TableCursor {
    /// `schema`.`table`.
    from: String,
    view: bool,
    /// The primary key's columns, in order; empty when it has none.
    key: Vec<String>,
    filter: Option<String>,
    sort: Option<Sort>,
    /// The type each column was declared with.
    decls: HashMap<String, String>,
    /// The columns, from the first page, and where the key's are among them.
    cols: Vec<Column>,
    key_at: Vec<usize>,
    /// The key of the last row read, for the next page by key.
    after: Option<Vec<Value>>,
    /// The key of each row read, for `cell` and `apply`.
    keys: Vec<Vec<Value>>,
    rows: u64,
    done: bool,
    kept: Kept,
}

impl TableCursor {
    fn by_key(&self) -> bool {
        !self.key.is_empty() && self.sort.is_none()
    }

    fn where_(&self, more: Option<String>) -> String {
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

    /// The query for the next page and its parameters.
    fn page_sql(&self, n: usize) -> (String, Vec<Value>) {
        let keys: Vec<String> = self.key.iter().map(|k| quote(k)).collect();
        let mut p = Vec::new();
        if self.by_key() {
            let after = self.after.as_ref().map(|a| {
                p.extend(a.iter().cloned());
                let marks = vec!["?"; a.len()].join(", ");
                format!("({}) > ({marks})", keys.join(", "))
            });
            p.push(Value::UInt(n as u64));
            let sql = format!(
                "SELECT * FROM {}{} ORDER BY {} LIMIT ?",
                self.from,
                self.where_(after),
                keys.join(", ")
            );
            (sql, p)
        } else {
            let mut order = Vec::new();
            if let Some(s) = &self.sort {
                order.push(format!(
                    "{}{}",
                    quote(&s.column),
                    if s.desc { " DESC" } else { "" }
                ));
            }
            order.extend(keys);
            let order = if order.is_empty() {
                String::new()
            } else {
                format!(" ORDER BY {}", order.join(", "))
            };
            p.push(Value::UInt(n as u64));
            p.push(Value::UInt(self.rows));
            let sql = format!(
                "SELECT * FROM {}{}{order} LIMIT ? OFFSET ?",
                self.from,
                self.where_(None)
            );
            (sql, p)
        }
    }

    fn fetch(&mut self, conn: &mut Conn, n: usize) -> Result<Page> {
        self.kept.clear();
        if self.done {
            return Ok(Page {
                rows: Vec::new(),
                done: true,
            });
        }
        let (sql, p) = self.page_sql(n);
        let mut result = conn.exec_iter(&sql, params(p)).map_err(|e| plain(&e))?;
        if self.cols.is_empty() {
            self.cols = result.columns().as_ref().to_vec();
            self.key_at = self
                .key
                .iter()
                .map(|k| {
                    self.cols
                        .iter()
                        .position(|c| c.name_str() == k.as_str())
                        .ok_or_else(|| format!("The key's column “{k}” isn't in the table's rows."))
                })
                .collect::<Result<_>>()?;
        }
        let mut out = Vec::new();
        for row in result.by_ref() {
            let row = row.map_err(|e| plain(&e))?;
            let at = self.rows + out.len() as u64;
            let mut cells = Vec::with_capacity(self.cols.len());
            for (i, col) in self.cols.iter().enumerate() {
                let v = decode(col, row.as_ref(i).unwrap_or(&Value::NULL));
                let cell = v.cell();
                if self.key.is_empty() {
                    self.kept.keep(at, i, &v, &cell);
                }
                cells.push(cell);
            }
            out.push(cells);
            if !self.key.is_empty() {
                let key: Vec<Value> = self
                    .key_at
                    .iter()
                    .map(|&i| row.as_ref(i).cloned().unwrap_or(Value::NULL))
                    .collect();
                self.keys.push(key.clone());
                self.after = Some(key);
            }
        }
        drop(result);
        self.rows += out.len() as u64;
        self.done = out.len() < n;
        Ok(Page {
            rows: out,
            done: self.done,
        })
    }

    /// The whole value: read again by the row's key, else kept from the last page.
    fn cell(&self, conn: &mut Conn, row: u64, col: usize) -> Result<Full> {
        let Some(key) = self.keys.get(row as usize) else {
            return self.kept.get(row, col);
        };
        let test: Vec<String> = self
            .key
            .iter()
            .map(|k| format!("{} = ?", quote(k)))
            .collect();
        let sql = format!("SELECT * FROM {} WHERE {}", self.from, test.join(" AND "));
        let r: Option<Row> = conn
            .exec_first(&sql, params(key.clone()))
            .map_err(|e| plain(&e))?;
        let r = r.ok_or("That row isn't there any more.")?;
        let c = self
            .cols
            .get(col)
            .ok_or("That column isn't there any more.")?;
        let at = r
            .columns_ref()
            .iter()
            .position(|x| x.name_str() == c.name_str())
            .ok_or("That column isn't there any more.")?;
        Ok(decode(c, r.as_ref(at).unwrap_or(&Value::NULL)).full())
    }
}

/// What the SQL connection's thread is asked to do.
enum Job {
    Open {
        sql: String,
        rows: usize,
        id: u32,
        reply: mpsc::Sender<Result<Opened>>,
    },
    Fetch {
        id: u32,
        rows: usize,
        reply: mpsc::Sender<Result<Page>>,
    },
    Cell {
        id: u32,
        row: u64,
        col: usize,
        reply: mpsc::Sender<Result<Full>>,
    },
    Close {
        id: u32,
    },
}

/// Results no longer being read: their last page's cut values, and why the rest can't be read
/// when they were let go of before the end.
struct Ended {
    id: u32,
    kept: Kept,
    stopped: Option<String>,
}

/// How many ended results keep their values for `cell`.
const ENDED_MAX: usize = 8;

/// How long letting go of unfinished results may read the rest before stopping the query.
const LET_GO: Duration = Duration::from_secs(2);

/// The SQL connection's thread. A result is read from the server as it's paged through, which
/// keeps the connection busy until it's read to its end, so it's read here, between requests.
struct SqlThread {
    shared: Arc<Shared>,
    ended: Vec<Ended>,
}

/// One cursor's results while they're open.
struct Reading {
    cols: Vec<Column>,
    rows: u64,
    kept: Kept,
}

impl SqlThread {
    fn new(shared: Arc<Shared>) -> SqlThread {
        SqlThread {
            shared,
            ended: Vec::new(),
        }
    }

    fn end(&mut self, id: u32, kept: Kept, stopped: Option<String>) {
        self.ended.push(Ended { id, kept, stopped });
        if self.ended.len() > ENDED_MAX {
            self.ended.remove(0);
        }
    }

    fn run(mut self, mut conn: Conn, rx: mpsc::Receiver<Job>) {
        let mut next: Option<Job> = None;
        loop {
            let job = match next.take() {
                Some(j) => j,
                None => match rx.recv() {
                    Ok(j) => j,
                    // The session is gone.
                    Err(_) => return,
                },
            };
            match job {
                Job::Open {
                    sql,
                    rows,
                    id,
                    reply,
                } => next = self.open(&mut conn, &rx, &sql, rows, id, reply),
                other => self.ended_job(other),
            }
        }
    }

    /// A request for results that aren't being read any more.
    fn ended_job(&mut self, job: Job) {
        match job {
            Job::Fetch { id, reply, .. } => {
                let r = match self.ended.iter().find(|e| e.id == id) {
                    Some(Ended {
                        stopped: Some(why), ..
                    }) => Err(why.clone()),
                    Some(_) => Ok(Page {
                        rows: Vec::new(),
                        done: true,
                    }),
                    None => Err(gone_cursor()),
                };
                let _ = reply.send(r);
            }
            Job::Cell {
                id,
                row,
                col,
                reply,
            } => {
                let r = match self.ended.iter().find(|e| e.id == id) {
                    Some(e) => e.kept.get(row, col),
                    None => Err(gone_cursor()),
                };
                let _ = reply.send(r);
            }
            Job::Close { id } => self.ended.retain(|e| e.id != id),
            Job::Open { .. } => {}
        }
    }

    /// Runs `sql` and serves its results until they're read, closed, or another query comes,
    /// which is returned to run next.
    fn open(
        &mut self,
        conn: &mut Conn,
        rx: &mpsc::Receiver<Job>,
        sql: &str,
        n: usize,
        id: u32,
        reply: mpsc::Sender<Result<Opened>>,
    ) -> Option<Job> {
        let shared = self.shared.clone();
        let busy = Busy::on(&shared.sql_busy);
        let mut result = match conn.query_iter(sql) {
            Ok(r) => r,
            Err(e) => {
                let _ = reply.send(Err(plain(&e)));
                return None;
            }
        };
        // Statements that give no rows (a multi-statement's first ones) count what they changed.
        let mut changed = 0;
        loop {
            if !result.columns().as_ref().is_empty() {
                break;
            }
            changed += result.affected_rows();
            // None: no statements are left. Moving past an empty one may meet a failed one.
            let failed = result
                .iter()
                .map(|mut set| set.next().and_then(|r| r.err()));
            match failed {
                None => {
                    drop(result);
                    drop(busy);
                    let _ = reply.send(Ok(Opened {
                        cursor: None,
                        columns: Vec::new(),
                        page: Page {
                            rows: Vec::new(),
                            done: true,
                        },
                        changed: changes_rows(sql).then_some(changed),
                        paging: None,
                        ms: 0,
                    }));
                    return None;
                }
                Some(None) => {}
                Some(Some(e)) => {
                    let _ = reply.send(Err(plain(&e)));
                    return None;
                }
            }
        }
        let mut r = Reading {
            cols: result.columns().as_ref().to_vec(),
            rows: 0,
            kept: Kept::default(),
        };
        let columns = r
            .cols
            .iter()
            .map(|c| ferry_db_protocol::Column {
                name: c.name_str().into_owned(),
                decl: Some(type_name(c)),
            })
            .collect();
        let page = read_page(&mut result, &mut r, n);
        drop(busy);
        let page = match page {
            Ok(p) => p,
            Err(e) => {
                let _ = reply.send(Err(e));
                return None;
            }
        };
        let done = page.done;
        let _ = reply.send(Ok(Opened {
            cursor: Some(id),
            columns,
            page,
            changed: None,
            paging: None,
            ms: 0,
        }));
        if done {
            drop(result);
            self.end(id, r.kept, None);
            return None;
        }
        loop {
            let job = match rx.recv() {
                Ok(j) => j,
                Err(_) => {
                    let_go(&shared, result);
                    return None;
                }
            };
            match job {
                Job::Fetch { id: f, rows, reply } if f == id => {
                    let busy = Busy::on(&shared.sql_busy);
                    let page = read_page(&mut result, &mut r, rows);
                    drop(busy);
                    match page {
                        Ok(p) => {
                            let done = p.done;
                            let _ = reply.send(Ok(p));
                            if done {
                                drop(result);
                                self.end(id, r.kept, None);
                                return None;
                            }
                        }
                        Err(e) => {
                            let _ = reply.send(Err(e.clone()));
                            drop(result);
                            self.end(id, r.kept, Some(e));
                            return None;
                        }
                    }
                }
                Job::Cell {
                    id: c,
                    row,
                    col,
                    reply,
                } if c == id => {
                    let _ = reply.send(r.kept.get(row, col));
                }
                Job::Close { id: c } if c == id => {
                    let_go(&shared, result);
                    return None;
                }
                job @ Job::Open { .. } => {
                    let_go(&shared, result);
                    self.end(
                        id,
                        r.kept,
                        Some(
                            "These results were closed when another query ran. Run it again to \
                             see the rest."
                                .into(),
                        ),
                    );
                    return Some(job);
                }
                other => self.ended_job(other),
            }
        }
    }
}

/// Up to `n` more rows of the results.
fn read_page(
    result: &mut QueryResult<'_, '_, '_, Text>,
    r: &mut Reading,
    n: usize,
) -> Result<Page> {
    r.kept.clear();
    let mut out = Vec::new();
    let mut done = false;
    while out.len() < n {
        match result.next() {
            Some(Ok(row)) => {
                let at = r.rows + out.len() as u64;
                let mut cells = Vec::with_capacity(r.cols.len());
                for (i, col) in r.cols.iter().enumerate() {
                    let v: V = decode(col, row.as_ref(i).unwrap_or(&Value::NULL));
                    let cell = v.cell();
                    r.kept.keep(at, i, &v, &cell);
                    cells.push(cell);
                }
                out.push(cells);
            }
            Some(Err(e)) => return Err(plain(&e)),
            // The end of these results; the connection moved on to any statement after.
            None => {
                done = true;
                break;
            }
        }
    }
    r.rows += out.len() as u64;
    Ok(Page { rows: out, done })
}

/// Lets go of results before their end. The rest must be read off the connection before it can
/// run anything else; when that takes long, the query is stopped. It isn't stopped at once: a
/// query that has just ended would let `KILL QUERY` stop the connection's next one.
fn let_go(shared: &Shared, mut result: QueryResult<'_, '_, '_, Text>) {
    let _busy = Busy::on(&shared.sql_busy);
    let started = Instant::now();
    let mut killed = false;
    for row in result.by_ref() {
        if row.is_err() {
            break;
        }
        if !killed && started.elapsed() > LET_GO {
            shared.kill_sql();
            killed = true;
        }
    }
    // Reads what any later statements give.
    drop(result);
}
