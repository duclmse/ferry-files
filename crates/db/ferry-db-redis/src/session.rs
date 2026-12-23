//! A Redis session: one connection runs the typed commands (so SELECT and MULTI carry from one to
//! the next), the other browses the keys and saves edits.

use crate::Settings;
use crate::cmdline::{check, line, split};
use crate::render::{HEAD, V, bytes, collection, items, json, scalar, string_head};
use ferry_db_protocol::export::{Dialect, Format, Val, Writer};
use ferry_db_protocol::{
    Applied, Cell, Column, ColumnInfo, Edit, Full, Node, Opened, Page, Query, Result, Session,
    Structure, TableRef,
};
use redis::{Client, Cmd, Connection, Value};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn sentence(s: &str) -> String {
    let mut out = s.trim().to_string();
    if let Some(first) = out.get(..1) {
        out = first.to_uppercase() + &out[1..];
    }
    if !out.ends_with(['.', '!', '?']) {
        out.push('.');
    }
    out
}

/// Redis's error in plain words where it has a common cause.
pub fn plain(e: &redis::RedisError) -> String {
    if e.is_connection_dropped() || e.is_connection_refusal() {
        return "The connection to the server was lost. Connect again.".into();
    }
    match (e.code(), e.detail()) {
        (Some("UNBLOCKED"), _) => "Stopped.".into(),
        (Some("NOPERM"), Some(d)) => format!("The server's user may not do that: {}", sentence(d)),
        (Some("WRONGPASS"), _) => "The server refused the user or password.".into(),
        (Some("ERR"), Some(d)) => sentence(d),
        (Some(code), Some(d)) => sentence(&format!("{code} {d}")),
        _ => sentence(&e.to_string()),
    }
}

fn gone_cursor() -> String {
    "These results were closed. Run the command again.".into()
}

/// The one table of each database.
const KEYS: &str = "keys";
const COLUMNS: [(&str, &str); 5] = [
    ("key", "key"),
    ("type", "text"),
    ("ttl", "seconds"),
    ("size", "integer"),
    ("value", "value"),
];
const KEY: usize = 0;
const TYPE: usize = 1;
const TTL: usize = 2;
const SIZE: usize = 3;
const VALUE: usize = 4;
/// How many of a collection's items the grid shows.
const PREVIEW: usize = 10;

/// "db3" is database 3.
fn db_of(schema: &str) -> Result<i64> {
    schema
        .strip_prefix("db")
        .and_then(|n| n.parse::<i64>().ok())
        .filter(|n| *n >= 0)
        .ok_or_else(|| {
            format!("There's no database called “{schema}”. They're db0, db1 and so on.")
        })
}

fn table(t: &TableRef) -> Result<i64> {
    let db = db_of(&t.schema)?;
    if t.name != KEYS {
        return Err(format!(
            "There's no table called “{}”: each database has one, “keys”.",
            t.name
        ));
    }
    Ok(db)
}

fn cmd(name: &str) -> Cmd {
    redis::cmd(name)
}

fn text_of(v: &Value) -> String {
    match v {
        Value::SimpleString(s) => s.clone(),
        Value::BulkString(b) => String::from_utf8_lossy(b).into_owned(),
        Value::Okay => "OK".into(),
        // RESP3's INFO.
        Value::VerbatimString { text, .. } => text.clone(),
        other => json(other),
    }
}

fn int_of(v: &Value) -> Option<i64> {
    match v {
        Value::Int(i) => Some(*i),
        Value::BulkString(b) => std::str::from_utf8(b).ok()?.parse().ok(),
        Value::SimpleString(s) => s.parse().ok(),
        _ => None,
    }
}

/// The browsing connection, and the database it has selected.
struct Browse {
    conn: Connection,
    db: Option<i64>,
}

impl Browse {
    fn run(&mut self, c: &Cmd) -> Result<Value> {
        c.query::<Value>(&mut self.conn).map_err(|e| plain(&e))
    }

    fn select(&mut self, db: i64) -> Result<()> {
        if self.db != Some(db) {
            self.db = None;
            self.run(cmd("SELECT").arg(db))?;
            self.db = Some(db);
        }
        Ok(())
    }

    /// The pipeline's replies, an error among them as its text rather than failing them all:
    /// a key may change type between two commands.
    fn pipe(&mut self, p: &mut redis::Pipeline) -> Result<Vec<Value>> {
        if p.is_empty() {
            return Ok(Vec::new());
        }
        let v: Value = p
            .ignore_errors()
            .query(&mut self.conn)
            .map_err(|e| plain(&e))?;
        Ok(items(&v))
    }
}

/// A database's keys, read a SCAN at a time.
struct KeysCursor {
    db: i64,
    pattern: Vec<u8>,
    scan: u64,
    /// SCAN came back to 0: every key was seen.
    finished: bool,
    /// SCAN may give a key twice.
    seen: HashSet<Vec<u8>>,
    /// Keys found but not yet sent.
    pending: VecDeque<Vec<u8>>,
    /// Each row's key, in the order sent, for `cell` and `apply`.
    keys: Vec<Vec<u8>>,
}

/// A command's reply, as rows.
struct RowsCursor {
    rows: Vec<Vec<V>>,
    sent: usize,
}

enum Cursor {
    Keys(KeysCursor),
    Rows(RowsCursor),
}

pub struct RedisSession {
    allow: bool,
    /// For a connection that stops a blocked command.
    client: Client,
    cmd: Mutex<Connection>,
    cmd_id: Option<i64>,
    cmd_busy: Arc<AtomicBool>,
    /// SET takes KEEPTTL (Redis 6 and later), so a value can be typed without losing its TTL.
    keepttl: bool,
    browse: Mutex<Browse>,
    cursors: Mutex<HashMap<u32, Cursor>>,
    next: AtomicU32,
    /// Set by `cancel`: a long walk through the keys stops at its next SCAN.
    stop: AtomicBool,
}

impl RedisSession {
    pub fn open(s: &Settings, allow: bool) -> Result<RedisSession> {
        let (client, mut first) = s.connect()?;
        let browse = client
            .get_connection_with_timeout(std::time::Duration::from_secs(15))
            .map_err(|e| s.connect_error(&e))?;
        // Redis 5 and later; without it, a blocked command can't be stopped.
        let cmd_id = cmd("CLIENT").arg("ID").query::<i64>(&mut first).ok();
        let info = cmd("INFO")
            .arg("server")
            .query::<Value>(&mut first)
            .map(|v| text_of(&v))
            .unwrap_or_default();
        let major = info
            .lines()
            .find_map(|l| l.strip_prefix("redis_version:"))
            .and_then(|v| v.split('.').next()?.trim().parse::<u32>().ok());
        Ok(RedisSession {
            allow,
            client,
            cmd: Mutex::new(first),
            cmd_id,
            cmd_busy: Arc::default(),
            keepttl: major.is_none_or(|m| m >= 6),
            browse: Mutex::new(Browse {
                conn: browse,
                db: None,
            }),
            cursors: Mutex::default(),
            next: AtomicU32::new(1),
            stop: AtomicBool::new(false),
        })
    }

    fn add(&self, c: Cursor) -> u32 {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        lock(&self.cursors).insert(id, c);
        id
    }

    /// Runs a typed command on the command connection.
    fn command(&self, words: &[Vec<u8>]) -> Result<Value> {
        let mut c = Cmd::new();
        for w in words {
            c.arg(w.as_slice());
        }
        let mut conn = lock(&self.cmd);
        self.cmd_busy.store(true, Ordering::SeqCst);
        let r = c.query::<Value>(&mut *conn);
        self.cmd_busy.store(false, Ordering::SeqCst);
        r.map_err(|e| plain(&e))
    }

    fn stopped(&self) -> Result<()> {
        if self.stop.load(Ordering::SeqCst) {
            Err("Stopped.".into())
        } else {
            Ok(())
        }
    }

    /// Up to `n` more of the cursor's keys, past those already sent.
    fn next_keys(&self, b: &mut Browse, c: &mut KeysCursor, n: usize) -> Result<Vec<Vec<u8>>> {
        b.select(c.db)?;
        while c.pending.len() < n && !c.finished {
            self.stopped()?;
            let reply = b.run(
                cmd("SCAN")
                    .arg(c.scan)
                    .arg("MATCH")
                    .arg(c.pattern.as_slice())
                    .arg("COUNT")
                    .arg(n.max(100)),
            )?;
            let parts = items(&reply);
            let (Some(next), Some(found)) = (parts.first().and_then(int_of), parts.get(1)) else {
                return Err("The server's reply to SCAN wasn't as expected.".into());
            };
            for k in items(found) {
                if let Value::BulkString(k) = k
                    && c.seen.insert(k.clone())
                {
                    c.pending.push_back(k);
                }
            }
            c.scan = next as u64;
            c.finished = next == 0;
        }
        let take = n.min(c.pending.len());
        Ok(c.pending.drain(..take).collect())
    }
}

/// The rows for `keys`: key, type, ttl, size and the value's start.
fn describe(b: &mut Browse, keys: &[Vec<u8>]) -> Result<Vec<Vec<Cell>>> {
    let mut p = redis::pipe();
    for k in keys {
        p.cmd("TYPE")
            .arg(k.as_slice())
            .cmd("PTTL")
            .arg(k.as_slice());
    }
    let first = b.pipe(&mut p)?;
    let types: Vec<String> = (0..keys.len())
        .map(|i| first.get(2 * i).map(text_of).unwrap_or_default())
        .collect();
    let mut p = redis::pipe();
    for (k, ty) in keys.iter().zip(&types) {
        let k = k.as_slice();
        match ty.as_str() {
            "string" => p
                .cmd("STRLEN")
                .arg(k)
                .cmd("GETRANGE")
                .arg(k)
                .arg(0)
                .arg(HEAD - 1),
            "hash" => p
                .cmd("HLEN")
                .arg(k)
                .cmd("HSCAN")
                .arg(k)
                .arg(0)
                .arg("COUNT")
                .arg(PREVIEW),
            "list" => p
                .cmd("LLEN")
                .arg(k)
                .cmd("LRANGE")
                .arg(k)
                .arg(0)
                .arg(PREVIEW - 1),
            "set" => p
                .cmd("SCARD")
                .arg(k)
                .cmd("SSCAN")
                .arg(k)
                .arg(0)
                .arg("COUNT")
                .arg(PREVIEW),
            "zset" => p
                .cmd("ZCARD")
                .arg(k)
                .cmd("ZRANGE")
                .arg(k)
                .arg(0)
                .arg(PREVIEW - 1)
                .arg("WITHSCORES"),
            "stream" => p
                .cmd("XLEN")
                .arg(k)
                .cmd("XRANGE")
                .arg(k)
                .arg("-")
                .arg("+")
                .arg("COUNT")
                .arg(PREVIEW),
            // A module's type, or gone: two replies all the same, so the others line up.
            _ => p.cmd("EXISTS").arg(k).cmd("EXISTS").arg(k),
        };
    }
    let second = b.pipe(&mut p)?;
    let mut rows = Vec::with_capacity(keys.len());
    for (i, (k, ty)) in keys.iter().zip(&types).enumerate() {
        let ttl = match first.get(2 * i + 1).and_then(int_of) {
            Some(ms) if ms >= 0 => Cell::int((ms + 999) / 1000),
            _ => Cell::Null,
        };
        let size = second.get(2 * i).and_then(int_of);
        let reply = second.get(2 * i + 1).cloned().unwrap_or(Value::Nil);
        let size_cell = match (ty.as_str(), size) {
            ("string" | "hash" | "list" | "set" | "zset" | "stream", Some(n)) => Cell::int(n),
            _ => Cell::Null,
        };
        let value = match ty.as_str() {
            "string" => match &reply {
                Value::BulkString(head) => string_head(head, size.unwrap_or(0) as usize),
                other => scalar(other).cell(),
            },
            "hash" | "set" => {
                // HSCAN's and SSCAN's reply: the next cursor, then what was found.
                let found = items(&reply).get(1).cloned().unwrap_or(Value::Nil);
                let all = items(&found);
                let per = if ty == "hash" { 2 } else { 1 };
                let shown: Vec<Value> = all.into_iter().take(PREVIEW * per).collect();
                let more = size.unwrap_or(0) as usize > shown.len() / per;
                Cell::text(&collection(ty, &Value::Array(shown), more))
            }
            "list" | "zset" | "stream" => {
                let shown = items(&reply).len();
                let shown =
                    if ty == "zset" && !matches!(items(&reply).first(), Some(Value::Array(_))) {
                        shown / 2
                    } else {
                        shown
                    };
                let more = size.unwrap_or(0) as usize > shown;
                Cell::text(&collection(ty, &reply, more))
            }
            _ => Cell::Null,
        };
        rows.push(vec![bytes(k).cell(), Cell::text(ty), ttl, size_cell, value]);
    }
    Ok(rows)
}

/// A key's whole value: the string, or the collection as JSON.
fn whole(b: &mut Browse, key: &[u8]) -> Result<V> {
    let ty = text_of(&b.run(cmd("TYPE").arg(key))?);
    let reply = match ty.as_str() {
        "string" => return Ok(scalar(&b.run(cmd("GET").arg(key))?)),
        "hash" => b.run(cmd("HGETALL").arg(key))?,
        "list" => b.run(cmd("LRANGE").arg(key).arg(0).arg(-1))?,
        "set" => b.run(cmd("SMEMBERS").arg(key))?,
        "zset" => b.run(cmd("ZRANGE").arg(key).arg(0).arg(-1).arg("WITHSCORES"))?,
        "stream" => b.run(cmd("XRANGE").arg(key).arg("-").arg("+"))?,
        "none" => return Err("That key isn't there any more.".into()),
        other => {
            return Err(format!(
                "A {other} value can't be read here. Use its module's commands in the query box."
            ));
        }
    };
    Ok(V::Text(collection(&ty, &reply, false)))
}

/// Commands whose RESP2 reply is a flat list of field and value, which RESP3 sends as a map.
fn gives_pairs(words: &[Vec<u8>]) -> bool {
    let w = |i: usize| words.get(i).map(|w| w.to_ascii_uppercase());
    match w(0).as_deref() {
        Some(b"HGETALL") => true,
        Some(b"CONFIG") => w(1).as_deref() == Some(b"GET"),
        _ => false,
    }
}

/// A reply as rows: a map's fields, a list's items, or one value.
fn reply_rows(words: &[Vec<u8>], v: &Value) -> (Vec<Column>, Vec<Vec<V>>) {
    match v {
        Value::Array(flat) if gives_pairs(words) && flat.len() % 2 == 0 => {
            rows_of(&Value::Map(crate::render::pairs(v)))
        }
        _ => rows_of(v),
    }
}

fn rows_of(v: &Value) -> (Vec<Column>, Vec<Vec<V>>) {
    let col = |n: &str| Column {
        name: n.into(),
        decl: None,
    };
    match v {
        Value::Map(pairs) => (
            vec![col("field"), col("value")],
            pairs
                .iter()
                .map(|(k, v)| vec![scalar(k), scalar(v)])
                .collect(),
        ),
        Value::Array(_) | Value::Set(_) | Value::Push { .. } => (
            vec![col("#"), col("value")],
            items(v)
                .iter()
                .enumerate()
                .map(|(i, x)| vec![V::Int((i + 1).to_string()), scalar(x)])
                .collect(),
        ),
        Value::Attribute { data, .. } => rows_of(data),
        other => (vec![col("value")], vec![vec![scalar(other)]]),
    }
}

fn page_of(c: &mut RowsCursor, n: usize) -> Page {
    let end = (c.sent + n).min(c.rows.len());
    let rows = c.rows[c.sent..end]
        .iter()
        .map(|r| r.iter().map(V::cell).collect())
        .collect();
    c.sent = end;
    Page {
        rows,
        done: end == c.rows.len(),
    }
}

fn keys_page(page: Vec<Vec<Cell>>, c: &KeysCursor) -> Page {
    Page {
        rows: page,
        done: c.finished && c.pending.is_empty(),
    }
}

impl Session for RedisSession {
    fn tree(&self, at: &[String]) -> Result<Vec<Node>> {
        let mut b = lock(&self.browse);
        match at {
            [] => {
                // Keys in each database that has any, as "db0:keys=5,expires=0,…".
                let info = text_of(&b.run(cmd("INFO").arg("keyspace"))?);
                let mut counts: HashMap<i64, i64> = HashMap::new();
                for l in info.lines() {
                    if let Some((db, rest)) = l.split_once(':') {
                        let n = rest
                            .split(',')
                            .find_map(|p| p.strip_prefix("keys="))
                            .and_then(|n| n.trim().parse().ok());
                        if let (Ok(db), Some(n)) = (db_of(db), n) {
                            counts.insert(db, n);
                        }
                    }
                }
                // How many there are, when the user may ask (managed servers often refuse).
                let many = b
                    .run(cmd("CONFIG").arg("GET").arg("databases"))
                    .ok()
                    .and_then(|v| {
                        crate::render::pairs(&v)
                            .first()
                            .and_then(|(_, n)| int_of(n))
                    });
                let mut dbs: Vec<i64> = match many {
                    Some(n) => (0..n).collect(),
                    None => counts.keys().copied().chain([0]).collect(),
                };
                dbs.sort();
                dbs.dedup();
                Ok(dbs
                    .into_iter()
                    .map(|db| {
                        let detail = match counts.get(&db) {
                            Some(1) => "1 key".to_string(),
                            Some(n) => format!("{n} keys"),
                            None => String::new(),
                        };
                        Node::new(format!("db{db}"), "schema", detail, false)
                    })
                    .collect())
            }
            [schema] => {
                db_of(schema)?;
                Ok(vec![Node::new(KEYS, "table", "", false)])
            }
            [schema, t] => {
                table(&TableRef {
                    schema: schema.clone(),
                    name: t.clone(),
                })?;
                Ok(COLUMNS
                    .iter()
                    .map(|(name, decl)| {
                        let detail = if *name == "key" {
                            format!("{decl} · key")
                        } else {
                            decl.to_string()
                        };
                        Node::new(*name, "column", detail, true)
                    })
                    .collect())
            }
            _ => Ok(Vec::new()),
        }
    }

    fn structure(&self, t: &TableRef) -> Result<Structure> {
        table(t)?;
        Ok(Structure {
            kind: "table".into(),
            columns: COLUMNS
                .iter()
                .map(|(name, decl)| ColumnInfo {
                    name: name.to_string(),
                    decl: decl.to_string(),
                    not_null: *name == "key" || *name == "type",
                    default: None,
                    pk: (*name == "key") as u32,
                })
                .collect(),
            indexes: Vec::new(),
            foreign: Vec::new(),
            create: Vec::new(),
            rowid: false,
        })
    }

    fn count(&self, t: &TableRef) -> Result<u64> {
        let db = table(t)?;
        let mut b = lock(&self.browse);
        b.select(db)?;
        int_of(&b.run(&cmd("DBSIZE"))?)
            .map(|n| n as u64)
            .ok_or_else(|| "The server's reply to DBSIZE wasn't a number.".into())
    }

    fn open(&self, query: Query, rows: usize) -> Result<Opened> {
        let started = Instant::now();
        self.stop.store(false, Ordering::SeqCst);
        let mut opened = match query {
            Query::Sql { sql, .. } => {
                let words = split(&sql)?;
                check(&words, self.allow)?;
                let reply = self.command(&words)?;
                let (columns, all) = reply_rows(&words, &reply);
                let mut c = RowsCursor { rows: all, sent: 0 };
                let page = page_of(&mut c, rows);
                let cursor = self.add(Cursor::Rows(c));
                Opened {
                    cursor: Some(cursor),
                    columns,
                    page,
                    changed: None,
                    paging: None,
                    ms: 0,
                }
            }
            Query::Table {
                table: t,
                sort,
                filter,
            } => {
                let db = table(&t)?;
                if sort.is_some() {
                    return Err(
                        "Redis lists keys in no order, so they can't be sorted. Narrow them down \
                         with a pattern instead (user:*)."
                            .into(),
                    );
                }
                let pattern = filter
                    .map(|f| f.trim().to_string())
                    .filter(|f| !f.is_empty())
                    .unwrap_or_else(|| "*".into());
                let mut c = KeysCursor {
                    db,
                    pattern: pattern.into_bytes(),
                    scan: 0,
                    finished: false,
                    seen: HashSet::new(),
                    pending: VecDeque::new(),
                    keys: Vec::new(),
                };
                let mut b = lock(&self.browse);
                let keys = self.next_keys(&mut b, &mut c, rows)?;
                let page = describe(&mut b, &keys)?;
                drop(b);
                c.keys.extend(keys);
                let page = keys_page(page, &c);
                let cursor = self.add(Cursor::Keys(c));
                Opened {
                    cursor: Some(cursor),
                    columns: COLUMNS
                        .iter()
                        .map(|(name, decl)| Column {
                            name: name.to_string(),
                            decl: Some(decl.to_string()),
                        })
                        .collect(),
                    page,
                    changed: None,
                    paging: Some("key".into()),
                    ms: 0,
                }
            }
        };
        opened.ms = started.elapsed().as_millis() as u64;
        Ok(opened)
    }

    fn fetch(&self, cursor: u32, rows: usize) -> Result<Page> {
        self.stop.store(false, Ordering::SeqCst);
        let mut all = lock(&self.cursors);
        match all.get_mut(&cursor) {
            Some(Cursor::Rows(c)) => Ok(page_of(c, rows)),
            Some(Cursor::Keys(c)) => {
                let mut b = lock(&self.browse);
                let keys = self.next_keys(&mut b, c, rows)?;
                let page = describe(&mut b, &keys)?;
                c.keys.extend(keys);
                Ok(keys_page(page, c))
            }
            None => Err(gone_cursor()),
        }
    }

    fn close_cursor(&self, cursor: u32) {
        lock(&self.cursors).remove(&cursor);
    }

    fn cell(&self, cursor: u32, row: u64, col: usize) -> Result<Full> {
        let all = lock(&self.cursors);
        match all.get(&cursor) {
            Some(Cursor::Rows(c)) => c
                .rows
                .get(row as usize)
                .and_then(|r| r.get(col))
                .map(V::full)
                .ok_or_else(|| "That value isn't in the results.".into()),
            Some(Cursor::Keys(c)) => {
                let key = c
                    .keys
                    .get(row as usize)
                    .ok_or("That row isn't loaded any more.")?;
                match col {
                    KEY => Ok(bytes(key).full()),
                    VALUE => {
                        let mut b = lock(&self.browse);
                        b.select(c.db)?;
                        Ok(whole(&mut b, key)?.full())
                    }
                    _ => Err("Only a key and its value can be shown whole.".into()),
                }
            }
            None => Err(gone_cursor()),
        }
    }

    fn cancel(&self) {
        self.stop.store(true, Ordering::SeqCst);
        if !self.cmd_busy.load(Ordering::SeqCst) {
            return;
        }
        let Some(id) = self.cmd_id else {
            return;
        };
        // Connecting may take a moment: not on the thread that reads Ferry's requests.
        let client = self.client.clone();
        std::thread::spawn(move || {
            let r = client
                .get_connection_with_timeout(std::time::Duration::from_secs(10))
                .and_then(|mut c| {
                    cmd("CLIENT")
                        .arg("UNBLOCK")
                        .arg(id)
                        .arg("ERROR")
                        .query::<Value>(&mut c)
                });
            if let Err(e) = r {
                eprintln!("Couldn't stop the command: {e}");
            }
        });
    }

    fn apply(&self, cursor: u32, edits: Vec<Edit>, dry_run: bool) -> Result<Applied> {
        if !self.allow {
            return Err("This connection is read-only, so it can't change the database.".into());
        }
        let all = lock(&self.cursors);
        let Some(Cursor::Keys(c)) = all.get(&cursor) else {
            return Err(
                "Only the keys table can be changed here. Change what a command shows with \
                 commands."
                    .into(),
            );
        };
        let plan = plan(c, &edits, self.keepttl)?;
        let sql: Vec<String> = plan.commands.iter().map(|w| line(w)).collect();
        if dry_run {
            return Ok(Applied {
                sql,
                changed: 0,
                backup: None,
            });
        }
        let mut b = lock(&self.browse);
        b.select(c.db)?;
        let changed = save(&mut b, &plan)?;
        Ok(Applied {
            sql,
            changed,
            backup: None,
        })
    }

    fn export(&self, query: Query, format: Format, to: &Path) -> Result<u64> {
        self.stop.store(false, Ordering::SeqCst);
        let create = || {
            std::fs::File::create(to)
                .map(std::io::BufWriter::new)
                .map_err(|e| format!("Couldn't write {}: {e}", to.display()))
        };
        match query {
            Query::Sql { sql, .. } => {
                let words = split(&sql)?;
                check(&words, false).map_err(|_| "Only a command that reads can be exported.")?;
                let reply = self.command(&words)?;
                let (columns, all) = reply_rows(&words, &reply);
                let names = columns.into_iter().map(|c| c.name).collect();
                let mut w = Writer::new(
                    create()?,
                    format,
                    Dialect::Sqlite,
                    names,
                    &["results".to_string()],
                )?;
                for r in all {
                    w.row(&r.into_iter().map(V::val).collect::<Vec<_>>())?;
                }
                w.finish()
            }
            Query::Table {
                table: t, filter, ..
            } => {
                let db = table(&t)?;
                let pattern = filter
                    .map(|f| f.trim().to_string())
                    .filter(|f| !f.is_empty())
                    .unwrap_or_else(|| "*".into());
                let mut c = KeysCursor {
                    db,
                    pattern: pattern.into_bytes(),
                    scan: 0,
                    finished: false,
                    seen: HashSet::new(),
                    pending: VecDeque::new(),
                    keys: Vec::new(),
                };
                let mut w = Writer::new(
                    create()?,
                    format,
                    Dialect::Sqlite,
                    COLUMNS.iter().map(|(n, _)| n.to_string()).collect(),
                    &[t.schema.clone(), t.name.clone()],
                )?;
                let mut b = lock(&self.browse);
                loop {
                    let keys = self.next_keys(&mut b, &mut c, 500)?;
                    if keys.is_empty() {
                        break;
                    }
                    let described = describe(&mut b, &keys)?;
                    for (k, row) in keys.iter().zip(described) {
                        let value = match whole(&mut b, k) {
                            Ok(v) => v.val(),
                            // Gone meanwhile, or a module's type.
                            Err(_) => Val::Null,
                        };
                        let cell_val = |c: &Cell| match c {
                            Cell::Null => Val::Null,
                            Cell::Int { v } | Cell::Float { v } => Val::Num(v.clone()),
                            Cell::Text { v, .. } => Val::Text(v.clone()),
                            Cell::Bytes { .. } => Val::Null,
                        };
                        w.row(&[
                            bytes(k).val(),
                            cell_val(&row[TYPE]),
                            cell_val(&row[TTL]),
                            cell_val(&row[SIZE]),
                            value,
                        ])?;
                    }
                }
                w.finish()
            }
        }
    }
}

/// Edits to the keys table, as the commands that make them and what they need first.
#[derive(Debug, Default, PartialEq)]
struct Plan {
    commands: Vec<Vec<Vec<u8>>>,
    /// Keys that must be there, and the row each is for.
    present: Vec<(Vec<u8>, String)>,
    /// Keys that mustn't be there yet.
    absent: Vec<(Vec<u8>, String)>,
    /// Keys whose value is typed, so must be strings.
    strings: Vec<(Vec<u8>, String)>,
}

fn ttl_of(v: &Option<String>) -> Result<Option<u64>> {
    match v.as_deref().map(str::trim) {
        None | Some("") => Ok(None),
        Some(s) => s
            .parse::<u64>()
            .ok()
            .filter(|n| *n > 0)
            .map(Some)
            .ok_or_else(|| "A TTL is a number of seconds, or empty for none.".into()),
    }
}

fn plan(c: &KeysCursor, edits: &[Edit], keepttl: bool) -> Result<Plan> {
    let w = |s: &str| s.as_bytes().to_vec();
    let mut p = Plan::default();
    let mut new_rows = 0;
    for e in edits {
        match e {
            Edit::Update { row, set } => {
                if set.is_empty() {
                    continue;
                }
                let what = format!("Row {}", row + 1);
                let key = c.keys.get(*row as usize).ok_or_else(|| {
                    format!("{what} isn't loaded any more. Refresh, then make the change again.")
                })?;
                p.present.push((key.clone(), what.clone()));
                let mut rename = None;
                for (col, v) in set {
                    match *col {
                        VALUE if !keepttl => {
                            return Err(
                                "This server is older than Redis 6, so setting a value would drop \
                                 its TTL. Change it with SET in the query box instead."
                                    .into(),
                            );
                        }
                        VALUE => {
                            p.strings.push((key.clone(), what.clone()));
                            let v = v.clone().unwrap_or_default();
                            p.commands
                                .push(vec![w("SET"), key.clone(), w(&v), w("KEEPTTL")]);
                        }
                        TTL => match ttl_of(v)? {
                            None => p.commands.push(vec![w("PERSIST"), key.clone()]),
                            Some(n) => {
                                p.commands
                                    .push(vec![w("EXPIRE"), key.clone(), w(&n.to_string())])
                            }
                        },
                        KEY => {
                            let to = v
                                .clone()
                                .filter(|v| !v.is_empty())
                                .ok_or("A key needs a name.")?;
                            if to.as_bytes() != key.as_slice() {
                                rename = Some(to.into_bytes());
                            }
                        }
                        _ => {
                            return Err(
                                "A key's type and size can't be typed: they follow its value."
                                    .into(),
                            );
                        }
                    }
                }
                // Last, so the other changes find the key by its old name.
                if let Some(to) = rename {
                    p.absent.push((to.clone(), what.clone()));
                    p.commands.push(vec![w("RENAMENX"), key.clone(), to]);
                }
            }
            Edit::Insert { values } => {
                new_rows += 1;
                let what = format!("New row {new_rows}");
                let get = |col: usize| {
                    values
                        .iter()
                        .find(|(c, _)| *c == col)
                        .and_then(|(_, v)| v.clone())
                };
                let key = get(KEY)
                    .filter(|k| !k.is_empty())
                    .ok_or_else(|| format!("{what} needs a key."))?;
                if let Some(t) = get(TYPE).filter(|t| !t.trim().is_empty() && t.trim() != "string")
                {
                    return Err(format!(
                        "{what}: only a string can be added here. Add a {t} with a command, as \
                         HSET or RPUSH."
                    ));
                }
                if values.iter().any(|(c, _)| *c == SIZE) {
                    return Err("A key's size can't be typed: it follows its value.".into());
                }
                let mut cmd = vec![
                    w("SET"),
                    w(&key),
                    w(&get(VALUE).unwrap_or_default()),
                    w("NX"),
                ];
                if let Some(n) = ttl_of(&get(TTL))? {
                    cmd.extend([w("EX"), w(&n.to_string())]);
                }
                p.absent.push((w(&key), what));
                p.commands.push(cmd);
            }
            Edit::Delete { row } => {
                let what = format!("Row {}", row + 1);
                let key = c.keys.get(*row as usize).ok_or_else(|| {
                    format!("{what} isn't loaded any more. Refresh, then make the change again.")
                })?;
                p.present.push((key.clone(), what));
                p.commands.push(vec![w("DEL"), key.clone()]);
            }
        }
    }
    Ok(p)
}

/// Makes the plan's changes in one MULTI, after checking what they need under WATCH: a key that
/// changes meanwhile makes the whole of it fail, and nothing is saved.
fn save(b: &mut Browse, p: &Plan) -> Result<u64> {
    let mut watch = cmd("WATCH");
    for (k, _) in p.present.iter().chain(&p.absent) {
        watch.arg(k.as_slice());
    }
    if p.present.is_empty() && p.absent.is_empty() {
        return Ok(0);
    }
    b.run(&watch)?;
    let checked = (|| -> Result<()> {
        for (k, what) in &p.present {
            if int_of(&b.run(cmd("EXISTS").arg(k.as_slice()))?) != Some(1) {
                return Err(format!(
                    "{what} isn't there any more, so nothing was saved. Refresh to see the keys \
                     as they are now."
                ));
            }
        }
        for (k, what) in &p.strings {
            let ty = text_of(&b.run(cmd("TYPE").arg(k.as_slice()))?);
            if ty != "string" {
                return Err(format!(
                    "{what}: only a string's value can be typed here, and this is a {ty}. Change \
                     it with commands in the query box."
                ));
            }
        }
        for (k, what) in &p.absent {
            if int_of(&b.run(cmd("EXISTS").arg(k.as_slice()))?) != Some(0) {
                return Err(format!(
                    "{what}: there's already a key called {}, so nothing was saved.",
                    crate::cmdline::shown(k)
                ));
            }
        }
        Ok(())
    })();
    if let Err(e) = checked {
        let _ = b.run(&cmd("UNWATCH"));
        return Err(e);
    }
    let mut pipe = redis::pipe();
    pipe.atomic();
    for c in &p.commands {
        let mut one = Cmd::new();
        for w in c {
            one.arg(w.as_slice());
        }
        pipe.add_command(one);
    }
    let r: Value = pipe.query(&mut b.conn).map_err(|e| plain(&e))?;
    if r == Value::Nil {
        return Err(
            "A key changed while saving, so nothing was saved. Refresh and try again.".into(),
        );
    }
    Ok(p.commands.len() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cursor(keys: &[&str]) -> KeysCursor {
        KeysCursor {
            db: 0,
            pattern: b"*".to_vec(),
            scan: 0,
            finished: true,
            seen: HashSet::new(),
            pending: VecDeque::new(),
            keys: keys.iter().map(|k| k.as_bytes().to_vec()).collect(),
        }
    }

    fn lines(p: &Plan) -> Vec<String> {
        p.commands.iter().map(|c| line(c)).collect()
    }

    #[test]
    fn edits_become_commands() {
        let c = cursor(&["a", "b c"]);
        let p = plan(
            &c,
            &[
                Edit::Update {
                    row: 1,
                    set: vec![
                        (KEY, Some("d".into())),
                        (VALUE, Some("new value".into())),
                        (TTL, Some("60".into())),
                    ],
                },
                Edit::Update {
                    row: 0,
                    set: vec![(TTL, None)],
                },
                Edit::Insert {
                    values: vec![
                        (KEY, Some("e".into())),
                        (VALUE, Some("v".into())),
                        (TTL, Some("5".into())),
                    ],
                },
                Edit::Delete { row: 0 },
            ],
            true,
        )
        .unwrap();
        assert_eq!(
            lines(&p),
            [
                "SET \"b c\" \"new value\" KEEPTTL",
                "EXPIRE \"b c\" 60",
                "RENAMENX \"b c\" d",
                "PERSIST a",
                "SET e v NX EX 5",
                "DEL a",
            ]
        );
        assert_eq!(p.absent.len(), 2);
        assert_eq!(p.strings.len(), 1);
    }

    #[test]
    fn edits_that_cant_be_made_say_why() {
        let c = cursor(&["a"]);
        let bad = |e: Edit| plan(&c, &[e], true).unwrap_err();
        assert!(
            bad(Edit::Update {
                row: 0,
                set: vec![(SIZE, Some("3".into()))]
            })
            .contains("size")
        );
        assert!(
            bad(Edit::Update {
                row: 0,
                set: vec![(TTL, Some("soon".into()))]
            })
            .contains("seconds")
        );
        assert!(
            bad(Edit::Update {
                row: 5,
                set: vec![(TTL, None)]
            })
            .contains("Row 6")
        );
        assert!(
            bad(Edit::Insert {
                values: vec![(KEY, Some("h".into())), (TYPE, Some("hash".into()))]
            })
            .contains("HSET")
        );
        assert!(bad(Edit::Insert { values: vec![] }).contains("needs a key"));
        let old = plan(
            &c,
            &[Edit::Update {
                row: 0,
                set: vec![(VALUE, Some("v".into()))],
            }],
            false,
        );
        assert!(old.unwrap_err().contains("older than Redis 6"));
    }

    #[test]
    fn databases_are_named_by_number() {
        assert_eq!(db_of("db3"), Ok(3));
        assert!(db_of("main").is_err());
        assert!(
            table(&TableRef {
                schema: "db0".into(),
                name: "other".into()
            })
            .is_err()
        );
    }
}
