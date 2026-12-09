//! PostgreSQL, through tokio-postgres with rustls. Each session has a task of its own on Tauri's
//! tokio runtime that owns the `Client` and does the session's requests in turn, sent to it over
//! a channel, so typed SQL's results can be read a page at a time from a portal that lives in the
//! task's transaction.
//!
//! Sessions are read-only unless the connection allows changes. A read-only one tells the server
//! so (`SET SESSION CHARACTERISTICS AS TRANSACTION READ ONLY`), and besides, everything runs in a
//! transaction started `READ ONLY` and ended with ROLLBACK, and typed statements that would end
//! that transaction (COMMIT, ROLLBACK, BEGIN, …) are refused. When changes are allowed, reads still
//! go that way, but a statement that may write (one `guard::reads` doesn't know as a read) and
//! saved grid edits each run in a read-write transaction of their own, committed when they work and
//! rolled back when they don't; the read transaction (and its unread results) is ended first.
//! Only one statement goes in a request (the extended protocol takes no more), so
//! `SELECT 1; COMMIT` is refused by the server. That isn't a security boundary: a function that
//! opens a connection of its own (dblink) isn't stopped. A role that may only read is.
//!
//! A table is paged by its primary key (or, without one, its `ctid`), each page a query of its own
//! in a transaction of its own, so between pages nothing holds the server. Sorted by another
//! column, or a view, it's paged by OFFSET. Typed SQL's rows come from a portal, which keeps its
//! transaction open; while it does, each request runs under a savepoint, so one that fails doesn't
//! end the others' results. Results not read for `IDLE` are let go of.
//!
//! Values come in Postgres's binary format and are turned into text here (`decode`); a type that
//! isn't known is shown as its bytes.

use super::export::{self, Dialect, Format, Val, Writer};
use super::{
    guard, Applied, Cell, Column, ColumnInfo, Driver, DriverInfo, Edit, Field, ForeignKey, Full,
    IndexInfo, Node, Opened, Opts, Page, Query, Result, Session, Sort, Structure, TableRef,
};
use bytes::BytesMut;

/// A statement to run for an edit: its SQL, its values (text, then the key as it came), how it's
/// shown, and the row it's for.
type Statement = (String, Vec<Option<String>>, Vec<RawParam>, String, String);
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::WebPkiServerVerifier;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme};
use std::collections::HashMap;
use std::error::Error as StdError;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot};
use tokio_postgres::error::{ErrorPosition, SqlState};
use tokio_postgres::types::{to_sql_checked, FromSql, IsNull, Kind, ToSql, Type};
use tokio_postgres::{CancelToken, Client, Portal, Row, Transaction};
use tokio_postgres_rustls::MakeRustlsConnect;

/// How long typed SQL's unfinished results are kept without being read.
const IDLE: Duration = Duration::from_secs(10 * 60);
/// How often the session looks for results to let go of, while it holds some.
const TICK: Duration = Duration::from_secs(30);
/// The most bytes of cut values a cursor keeps from its last page, for `cell`.
const KEEP_MAX: usize = 64 * 1024 * 1024;

pub struct Postgres;

impl Driver for Postgres {
    fn info(&self) -> DriverInfo {
        let f = Field::new;
        DriverInfo {
            name: "postgres".into(),
            title: "PostgreSQL".into(),
            fields: vec![
                f("host", "Server", "text", "localhost"),
                f("port", "Port", "number", "5432"),
                f("database", "Database", "text", ""),
                f("user", "User", "text", "postgres"),
                f("password", "Password", "secret", ""),
                Field {
                    choices: [
                        ("auto", "Checked, except on this computer"),
                        ("verify", "Required, certificate checked"),
                        ("require", "Required, certificate not checked"),
                        ("prefer", "When the server offers it"),
                        ("off", "Off"),
                    ]
                    .map(|(v, t)| (v.to_string(), t.to_string()))
                    .into(),
                    ..f("tls", "TLS", "choice", "auto")
                },
                f("ca", "CA certificate", "file", ""),
            ],
        }
    }

    fn connect(&self, fields: &HashMap<String, String>, opts: Opts) -> Result<Box<dyn Session>> {
        let mut s = Settings::from_fields(fields)?;
        s.via = opts.via;
        Ok(Box::new(crate::runtime::block_on(PgSession::open_with(
            s, opts.allow,
        ))?))
    }
}

/// How TLS is used.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Tls {
    /// Required, and the certificate checked against the usual roots and the CA file.
    Verify,
    /// Required, and any certificate accepted (as libpq's `require`).
    Require,
    /// Used when the server offers it, any certificate accepted (as libpq's `prefer`).
    Prefer,
    Off,
}

#[derive(Clone, Debug)]
pub struct Settings {
    host: String,
    port: u16,
    database: String,
    user: String,
    password: String,
    tls: Tls,
    ca: Option<String>,
    /// Where to connect instead of host and port (an SSH tunnel's end). TLS still checks the
    /// certificate against `host`.
    via: Option<std::net::SocketAddr>,
}

impl Settings {
    fn from_fields(f: &HashMap<String, String>) -> Result<Settings> {
        let get = |k: &str| f.get(k).map(|v| v.trim().to_string()).unwrap_or_default();
        let host = Some(get("host"))
            .filter(|h| !h.is_empty())
            .unwrap_or_else(|| "localhost".into());
        let port = match get("port").as_str() {
            "" => 5432,
            p => p
                .parse::<u16>()
                .ok()
                .filter(|&p| p > 0)
                .ok_or("The port is a number from 1 to 65535.")?,
        };
        let user = get("user");
        if user.is_empty() {
            return Err("Type the user to connect as.".into());
        }
        let local = is_local(&host);
        let tls = match get("tls").as_str() {
            "" | "auto" if local => Tls::Prefer,
            "" | "auto" | "verify" => Tls::Verify,
            "require" => Tls::Require,
            "prefer" => Tls::Prefer,
            "off" => Tls::Off,
            t => return Err(format!("“{t}” isn't a TLS setting Ferry knows.")),
        };
        Ok(Settings {
            host,
            port,
            database: get("database"),
            user,
            // Not trimmed: spaces may be part of it.
            password: f.get("password").cloned().unwrap_or_default(),
            tls,
            ca: Some(get("ca")).filter(|c| !c.is_empty()),
            via: None,
        })
    }
}

/// This computer: no network between, so TLS is only used when the server offers it.
fn is_local(host: &str) -> bool {
    host.starts_with('/') || matches!(host, "localhost" | "127.0.0.1" | "::1")
}

type Reply<T> = oneshot::Sender<Result<T>>;

/// What the session's task is asked to do.
enum Req {
    Tree(Vec<String>, Reply<Vec<Node>>),
    Structure(TableRef, Reply<Structure>),
    Count(TableRef, Reply<u64>),
    Open(Query, usize, Reply<Opened>),
    Fetch(u32, usize, Reply<Page>),
    Close(u32),
    Cell(u32, u64, usize, Reply<Full>),
    Apply(u32, Vec<Edit>, bool, Reply<Applied>),
    Export(Query, Format, PathBuf, Reply<u64>),
}

impl Req {
    /// Whether it may change data, so it needs a transaction that can write.
    fn writes(&self) -> bool {
        match self {
            Req::Open(Query::Sql { sql, .. }, _, _) => !guard::reads(sql),
            Req::Apply(_, _, dry_run, _) => !dry_run,
            _ => false,
        }
    }

    fn fail(self, e: String) {
        match self {
            Req::Tree(_, r) => drop(r.send(Err(e))),
            Req::Structure(_, r) => drop(r.send(Err(e))),
            Req::Count(_, r) => drop(r.send(Err(e))),
            Req::Open(_, _, r) => drop(r.send(Err(e))),
            Req::Fetch(_, _, r) => drop(r.send(Err(e))),
            Req::Close(_) => {}
            Req::Cell(_, _, _, r) => drop(r.send(Err(e))),
            Req::Apply(_, _, _, r) => drop(r.send(Err(e))),
            Req::Export(_, _, _, r) => drop(r.send(Err(e))),
        }
    }
}

pub struct PgSession {
    reqs: mpsc::UnboundedSender<Req>,
    cancel: CancelToken,
    tls: MakeRustlsConnect,
}

impl PgSession {
    #[cfg(test)]
    pub async fn open(s: Settings) -> Result<PgSession> {
        PgSession::open_with(s, false).await
    }

    pub async fn open_with(s: Settings, allow: bool) -> Result<PgSession> {
        let mut cfg = tokio_postgres::Config::new();
        cfg.host(&s.host)
            .port(s.via.map_or(s.port, |v| v.port()))
            .user(&s.user)
            .application_name("Ferry Files")
            .connect_timeout(Duration::from_secs(15))
            .ssl_mode(match s.tls {
                Tls::Verify | Tls::Require => tokio_postgres::config::SslMode::Require,
                Tls::Prefer => tokio_postgres::config::SslMode::Prefer,
                Tls::Off => tokio_postgres::config::SslMode::Disable,
            });
        if let Some(v) = s.via {
            cfg.hostaddr(v.ip());
        }
        if !s.database.is_empty() {
            cfg.dbname(&s.database);
        }
        if !s.password.is_empty() {
            cfg.password(&s.password);
        }
        let tls = MakeRustlsConnect::new(tls_config(
            s.tls == Tls::Verify,
            s.ca.as_deref().map(crate::platform::native).as_deref(),
        )?);
        let (client, conn) = cfg
            .connect(tls.clone())
            .await
            .map_err(|e| connect_error(&e, &s))?;
        crate::runtime::spawn(async move {
            let _ = conn.await;
        });
        if !allow {
            client
                .batch_execute("SET SESSION CHARACTERISTICS AS TRANSACTION READ ONLY")
                .await
                .map_err(|e| plain(&e))?;
        }
        let cancel = client.cancel_token();
        let (reqs, rx) = mpsc::unbounded_channel();
        crate::runtime::spawn(serve(client, rx, allow));
        Ok(PgSession { reqs, cancel, tls })
    }

    /// Sends a request to the session's task and waits for its answer. Not for async code: it
    /// blocks the thread (the commands call it in `blocking`).
    fn ask<T>(&self, req: impl FnOnce(Reply<T>) -> Req) -> Result<T> {
        let (tx, rx) = oneshot::channel();
        let gone = || "The connection was closed. Connect again.".to_string();
        self.reqs.send(req(tx)).map_err(|_| gone())?;
        rx.blocking_recv().map_err(|_| gone())?
    }
}

impl Session for PgSession {
    fn tree(&self, at: &[String]) -> Result<Vec<Node>> {
        let at = at.to_vec();
        self.ask(|r| Req::Tree(at, r))
    }

    fn structure(&self, table: &TableRef) -> Result<Structure> {
        let t = table.clone();
        self.ask(|r| Req::Structure(t, r))
    }

    fn count(&self, table: &TableRef) -> Result<u64> {
        let t = table.clone();
        self.ask(|r| Req::Count(t, r))
    }

    fn open(&self, query: Query, rows: usize) -> Result<Opened> {
        self.ask(|r| Req::Open(query, rows, r))
    }

    fn fetch(&self, cursor: u32, rows: usize) -> Result<Page> {
        self.ask(|r| Req::Fetch(cursor, rows, r))
    }

    fn close_cursor(&self, cursor: u32) {
        let _ = self.reqs.send(Req::Close(cursor));
    }

    fn cell(&self, cursor: u32, row: u64, col: usize) -> Result<Full> {
        self.ask(|r| Req::Cell(cursor, row, col, r))
    }

    fn apply(&self, cursor: u32, edits: Vec<Edit>, dry_run: bool) -> Result<Applied> {
        self.ask(|r| Req::Apply(cursor, edits, dry_run, r))
    }

    fn export(&self, query: Query, format: Format, to: &Path) -> Result<u64> {
        let to = to.to_path_buf();
        self.ask(|r| Req::Export(query, format, to, r))
    }

    fn cancel(&self) {
        // Postgres stops whatever the connection is running when this arrives, over a new
        // connection of its own.
        let token = self.cancel.clone();
        let tls = self.tls.clone();
        crate::runtime::spawn(async move {
            let _ = token.cancel_query(tls).await;
        });
    }
}

/// The session's task: does each request in turn until the session is dropped. Every request
/// runs in a read-only transaction, kept open while typed SQL's results are still to be read.
async fn serve(mut client: Client, mut rx: mpsc::UnboundedReceiver<Req>, allow: bool) {
    let mut st = State {
        allow,
        ..State::default()
    };
    let mut waiting = None;
    loop {
        let first = match waiting.take() {
            Some(r) => r,
            None => match rx.recv().await {
                Some(r) => r,
                None => break,
            },
        };
        if allow && first.writes() {
            st.write(&mut client, first).await;
            continue;
        }
        let tx = match client.build_transaction().read_only(true).start().await {
            Ok(tx) => tx,
            Err(e) => {
                first.fail(plain(&e));
                continue;
            }
        };
        let mut req = Some(first);
        loop {
            if let Some(r) = req.take() {
                st.handle(&tx, r).await;
            }
            if !st.holding() {
                break;
            }
            match tokio::time::timeout(TICK, rx.recv()).await {
                // A change can't be made in this transaction: it ends, and the change has one of
                // its own.
                Ok(Some(r)) if allow && r.writes() => {
                    waiting = Some(r);
                    break;
                }
                Ok(Some(r)) => req = Some(r),
                Ok(None) => break,
                Err(_) => st.let_go_idle(),
            }
        }
        st.let_go_all();
        let _ = tx.rollback().await;
    }
}

#[derive(Default)]
struct State {
    cursors: HashMap<u32, Cursor>,
    next: u32,
    /// The connection may change data.
    allow: bool,
    /// The request being handled runs in a transaction of its own that's committed after it.
    writing: bool,
}

enum Cursor {
    Sql(SqlCursor),
    Table(TableCursor),
}

/// Typed SQL's results, read from its portal as they're asked for.
struct SqlCursor {
    /// None once finished, or let go of.
    portal: Option<Portal>,
    types: Vec<Type>,
    rows: u64,
    done: bool,
    /// Why the rest can't be read, when the portal was let go of before the end.
    stopped: Option<String>,
    used: Instant,
    kept: Kept,
}

/// A table's rows, a page per query.
struct TableCursor {
    plan: Plan,
    /// The key of the last row read, for the next page by key.
    after: Option<Vec<RawParam>>,
    rows: u64,
    done: bool,
    /// The key of each row read, for `cell` and `apply` (empty when the plan has no key).
    keys: Vec<Vec<RawParam>>,
    /// The table's oid, and the columns' names and types (the key's first), from the first page.
    oid: u32,
    names: Vec<String>,
    types: Vec<Type>,
    kept: Kept,
}

/// A value, turned into what the grid shows.
#[derive(Clone, Debug, PartialEq)]
enum V {
    Null,
    Int(String),
    /// A number that isn't a whole one (or may not be): floats, numeric, money.
    Num(String),
    Text(String),
    Bytes(Vec<u8>),
}

impl V {
    fn cell(&self) -> Cell {
        match self {
            V::Null => Cell::Null,
            V::Int(v) => Cell::Int { v: v.clone() },
            V::Num(v) => Cell::Float { v: v.clone() },
            V::Text(s) => Cell::text(s),
            V::Bytes(b) => Cell::bytes(b),
        }
    }

    fn full(&self) -> Full {
        match self {
            V::Null => Full::text(""),
            V::Int(s) | V::Num(s) | V::Text(s) => Full::text(s),
            V::Bytes(b) => Full::bytes(b),
        }
    }

    fn len(&self) -> usize {
        match self {
            V::Null => 0,
            V::Int(s) | V::Num(s) | V::Text(s) => s.len(),
            V::Bytes(b) => b.len(),
        }
    }
}

/// The whole values of the cut cells of a cursor's last page, by (row, column).
#[derive(Default)]
struct Kept {
    values: HashMap<(u64, usize), V>,
    bytes: usize,
    /// Some were too big to keep.
    full: bool,
}

impl Kept {
    fn clear(&mut self) {
        *self = Kept::default();
    }

    fn keep(&mut self, row: u64, col: usize, v: V) {
        if self.bytes + v.len() > KEEP_MAX {
            self.full = true;
            return;
        }
        self.bytes += v.len();
        self.values.insert((row, col), v);
    }

    fn get(&self, row: u64, col: usize) -> Result<Full> {
        match self.values.get(&(row, col)) {
            Some(v) => Ok(v.full()),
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
    /// Its key, quoted: the primary key's columns, or `ctid`. Empty for a view.
    key: Vec<String>,
    filter: Option<String>,
    sort: Option<Sort>,
}

/// A parameter for a page's query.
enum Param {
    Key(RawParam),
    Int(i64),
}

impl Plan {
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

    /// The query for the next page and its parameters (the last key, the page size, the offset).
    fn page_sql(&self, after: Option<&[RawParam]>, rows: u64, n: usize) -> (String, Vec<Param>) {
        let keys = self.key.join(", ");
        let select = if keys.is_empty() {
            "*".to_string()
        } else {
            format!("{keys}, *")
        };
        let mut params: Vec<Param> = Vec::new();
        if self.by_key() {
            let after = after.map(|a| {
                params.extend(a.iter().cloned().map(Param::Key));
                let marks = (1..=a.len())
                    .map(|i| format!("${i}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("({keys}) > ({marks})")
            });
            params.push(Param::Int(n as i64));
            let sql = format!(
                "SELECT {select} FROM {}{} ORDER BY {keys} LIMIT ${}",
                self.from,
                self.where_(after),
                params.len()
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
            params.push(Param::Int(n as i64));
            params.push(Param::Int(rows as i64));
            let sql = format!(
                "SELECT {select} FROM {}{}{order} LIMIT $1 OFFSET $2",
                self.from,
                self.where_(None)
            );
            (sql, params)
        }
    }
}

fn param_refs(ps: &[Param]) -> Vec<&(dyn ToSql + Sync)> {
    ps.iter()
        .map(|p| match p {
            Param::Key(k) => k as &(dyn ToSql + Sync),
            Param::Int(i) => i as &(dyn ToSql + Sync),
        })
        .collect()
}

/// A value exactly as the server sent it, in binary.
struct Raw<'a>(Option<&'a [u8]>);

impl<'a> FromSql<'a> for Raw<'a> {
    fn from_sql(
        _: &Type,
        raw: &'a [u8],
    ) -> std::result::Result<Self, Box<dyn StdError + Sync + Send>> {
        Ok(Raw(Some(raw)))
    }

    fn from_sql_null(_: &Type) -> std::result::Result<Self, Box<dyn StdError + Sync + Send>> {
        Ok(Raw(None))
    }

    fn accepts(_: &Type) -> bool {
        true
    }
}

/// A key value sent back as it came: the column it's compared with has the same type, so the
/// bytes mean the same.
#[derive(Clone, Debug, PartialEq)]
struct RawParam(Option<Vec<u8>>);

impl ToSql for RawParam {
    fn to_sql(
        &self,
        _: &Type,
        out: &mut BytesMut,
    ) -> std::result::Result<IsNull, Box<dyn StdError + Sync + Send>> {
        match &self.0 {
            Some(b) => {
                out.extend_from_slice(b);
                Ok(IsNull::No)
            }
            None => Ok(IsNull::Yes),
        }
    }

    fn accepts(_: &Type) -> bool {
        true
    }

    to_sql_checked!();
}

fn raw(r: &Row, i: usize) -> Result<Option<&[u8]>> {
    r.try_get::<_, Raw>(i).map(|v| v.0).map_err(|e| plain(&e))
}

/// A row's cells from column `skip` on, keeping the whole of cut ones.
fn read_row(r: &Row, skip: usize, at: u64, kept: &mut Kept) -> Result<Vec<Cell>> {
    (skip..r.len())
        .map(|i| {
            let v = value(r.columns()[i].type_(), raw(r, i)?);
            let c = v.cell();
            if c.is_cut() {
                kept.keep(at, i - skip, v);
            }
            Ok(c)
        })
        .collect()
}

impl State {
    /// Whether typed SQL's results still need the transaction.
    fn holding(&self) -> bool {
        self.cursors
            .values()
            .any(|c| matches!(c, Cursor::Sql(s) if s.portal.is_some()))
    }

    fn let_go_idle(&mut self) {
        for c in self.cursors.values_mut() {
            if let Cursor::Sql(s) = c {
                if s.used.elapsed() >= IDLE {
                    s.stop("These results were let go of after ten minutes unread, so the server wasn't held. Run the query again for the rest.");
                }
            }
        }
    }

    /// Before the transaction ends: its portals end with it.
    fn let_go_all(&mut self) {
        for c in self.cursors.values_mut() {
            if let Cursor::Sql(s) = c {
                s.stop("These results were let go of. Run the query again for the rest.");
            }
        }
    }

    /// Runs a request that may change data in a read-write transaction of its own: committed
    /// when it works, rolled back when it doesn't.
    async fn write(&mut self, client: &mut Client, req: Req) {
        let tx = match client.transaction().await {
            Ok(tx) => tx,
            Err(e) => return req.fail(plain(&e)),
        };
        /// The answer is sent once the change is committed, so a failed commit isn't reported
        /// as a change made.
        async fn end<T>(tx: Transaction<'_>, r: Reply<T>, v: Result<T>) {
            let v = match v {
                Ok(v) => tx.commit().await.map(|_| v).map_err(|e| plain(&e)),
                Err(e) => {
                    let _ = tx.rollback().await;
                    Err(e)
                }
            };
            let _ = r.send(v);
        }
        self.writing = true;
        match req {
            Req::Open(Query::Sql { sql, .. }, n, r) => {
                let t0 = Instant::now();
                let o = self.open_sql(&tx, &sql, n).await.map(|mut o| {
                    o.ms = t0.elapsed().as_millis() as u64;
                    o
                });
                end(tx, r, o).await
            }
            Req::Apply(c, edits, _, r) => {
                let a = self.apply(&tx, c, edits, false).await;
                end(tx, r, a).await
            }
            other => {
                let _ = tx.rollback().await;
                other.fail("Ferry can't make that change.".into())
            }
        }
        self.writing = false;
    }

    async fn handle(&mut self, tx: &Transaction<'_>, req: Req) {
        // While other results hold the transaction, a request that fails mustn't end it.
        let guard = self.holding();
        if guard {
            if let Err(e) = tx.batch_execute("SAVEPOINT ferry").await {
                req.fail(plain(&e));
                return;
            }
        }
        fn send<T>(r: Reply<T>, v: Result<T>) -> bool {
            let ok = v.is_ok();
            let _ = r.send(v);
            ok
        }
        let ok = match req {
            Req::Tree(at, r) => send(r, self.tree(tx, &at).await),
            Req::Structure(t, r) => send(r, structure(tx, &t).await),
            Req::Count(t, r) => send(r, count(tx, &t).await),
            Req::Open(q, n, r) => {
                let t0 = Instant::now();
                let o = match q {
                    Query::Sql { sql, .. } => self.open_sql(tx, &sql, n).await,
                    Query::Table {
                        table,
                        sort,
                        filter,
                    } => self.open_table(tx, &table, sort, filter, n).await,
                };
                send(
                    r,
                    o.map(|mut o| {
                        o.ms = t0.elapsed().as_millis() as u64;
                        o
                    }),
                )
            }
            Req::Fetch(c, n, r) => send(r, self.fetch(tx, c, n).await),
            Req::Close(c) => {
                self.cursors.remove(&c);
                true
            }
            Req::Cell(c, row, col, r) => send(r, self.cell(tx, c, row, col).await),
            Req::Apply(c, edits, dry_run, r) => send(r, self.apply(tx, c, edits, dry_run).await),
            Req::Export(q, f, to, r) => send(r, export_rows(tx, q, f, &to).await),
        };
        if guard {
            let end = if ok {
                "RELEASE SAVEPOINT ferry"
            } else {
                "ROLLBACK TO SAVEPOINT ferry"
            };
            let _ = tx.batch_execute(end).await;
        }
    }

    async fn tree(&self, tx: &Transaction<'_>, at: &[String]) -> Result<Vec<Node>> {
        match at {
            [] => {
                let rows = tx
                    .query(
                        "SELECT nspname::text FROM pg_namespace WHERE nspname !~ '^pg_(toast|temp_)' \
                         ORDER BY nspname ~ '^pg_' OR nspname = 'information_schema', nspname",
                        &[],
                    )
                    .await
                    .map_err(|e| plain(&e))?;
                Ok(rows
                    .iter()
                    .map(|r| Node {
                        name: r.get(0),
                        kind: "schema".into(),
                        detail: String::new(),
                        leaf: false,
                    })
                    .collect())
            }
            [schema] => {
                let rows = tx
                    .query(
                        "SELECT c.relname::text, c.relkind FROM pg_class c \
                         JOIN pg_namespace n ON n.oid = c.relnamespace \
                         WHERE n.nspname = $1 AND c.relkind IN ('r', 'v', 'm', 'f', 'p') \
                         AND NOT c.relispartition ORDER BY c.relname",
                        &[schema],
                    )
                    .await
                    .map_err(|e| plain(&e))?;
                Ok(rows
                    .iter()
                    .map(|r| {
                        let kind = r.get::<_, i8>(1) as u8;
                        Node {
                            name: r.get(0),
                            kind: if matches!(kind, b'v' | b'm') {
                                "view"
                            } else {
                                "table"
                            }
                            .into(),
                            detail: match kind {
                                b'm' => "materialized",
                                b'f' => "foreign",
                                b'p' => "partitioned",
                                _ => "",
                            }
                            .into(),
                            leaf: false,
                        }
                    })
                    .collect())
            }
            [schema, table] => {
                let t = TableRef {
                    schema: schema.clone(),
                    name: table.clone(),
                };
                let (oid, _) = relation(tx, &t).await?;
                let mut nodes: Vec<Node> = columns(tx, oid)
                    .await?
                    .into_iter()
                    .map(|c| Node {
                        name: c.name,
                        kind: "column".into(),
                        detail: if c.pk > 0 {
                            format!("{} · key", c.decl)
                        } else {
                            c.decl
                        },
                        leaf: true,
                    })
                    .collect();
                nodes.extend(indexes(tx, oid).await?.into_iter().map(|i| Node {
                    name: i.name,
                    kind: "index".into(),
                    detail: i.columns.join(", "),
                    leaf: true,
                }));
                let rows = tx
                    .query(
                        "SELECT tgname::text FROM pg_trigger WHERE tgrelid = $1 AND NOT tgisinternal ORDER BY tgname",
                        &[&oid],
                    )
                    .await
                    .map_err(|e| plain(&e))?;
                nodes.extend(rows.iter().map(|r| Node {
                    name: r.get(0),
                    kind: "trigger".into(),
                    detail: String::new(),
                    leaf: true,
                }));
                Ok(nodes)
            }
            _ => Ok(Vec::new()),
        }
    }

    fn add(&mut self, c: Cursor) -> u32 {
        self.next += 1;
        self.cursors.insert(self.next, c);
        self.next
    }

    async fn open_sql(&mut self, tx: &Transaction<'_>, sql: &str, n: usize) -> Result<Opened> {
        if sql.trim().is_empty() {
            return Err("There's no SQL to run.".into());
        }
        if let Some(w) = ends_transaction(sql) {
            return Err(if self.allow {
                format!("{w} isn't run here: Ferry runs each change in a transaction of its own, and commits it when it works.")
            } else {
                format!("{w} isn't run here: this connection is read-only, and Ferry keeps the transaction it reads in.")
            });
        }
        let stmt = tx.prepare(sql).await.map_err(|e| plain_in(&e, sql))?;
        if !stmt.params().is_empty() {
            return Err(
                "This statement has parameters ($1, …). Put the values in the SQL instead.".into(),
            );
        }
        if stmt.columns().is_empty() {
            let changed = tx
                .execute(&stmt, &[])
                .await
                .map_err(|e| plain_in(&e, sql))?;
            return Ok(Opened {
                cursor: None,
                columns: Vec::new(),
                page: Page {
                    rows: Vec::new(),
                    done: true,
                },
                changed: changes_rows(sql).then_some(changed),
                paging: None,
                ms: 0,
            });
        }
        let columns = stmt
            .columns()
            .iter()
            .map(|c| Column {
                name: c.name().to_string(),
                decl: Some(c.type_().name().to_string()),
            })
            .collect();
        let portal = tx.bind(&stmt, &[]).await.map_err(|e| plain_in(&e, sql))?;
        let mut c = SqlCursor {
            portal: Some(portal),
            types: stmt.columns().iter().map(|c| c.type_().clone()).collect(),
            rows: 0,
            done: false,
            stopped: None,
            used: Instant::now(),
            kept: Kept::default(),
        };
        let page = c.fetch(tx, n).await?;
        if self.writing {
            // The transaction is committed after this, which ends the portal.
            c.stop(
                "The change is made. Only its first rows were kept: run a query to see the rest.",
            );
        }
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

    async fn open_table(
        &mut self,
        tx: &Transaction<'_>,
        t: &TableRef,
        sort: Option<Sort>,
        filter: Option<String>,
        n: usize,
    ) -> Result<Opened> {
        let (oid, kind) = relation(tx, t).await?;
        let cols = columns(tx, oid).await?;
        if let Some(s) = &sort {
            if !cols.iter().any(|c| c.name == s.column) {
                return Err(format!("There's no column called “{}”.", s.column));
            }
        }
        let mut pk: Vec<&ColumnInfo> = cols.iter().filter(|c| c.pk > 0).collect();
        pk.sort_by_key(|c| c.pk);
        let key: Vec<String> = if !pk.is_empty() {
            pk.into_iter().map(|c| quote(&c.name)).collect()
        } else if matches!(kind, b'r' | b'm') {
            // A row's place in the table: unique while it isn't changed.
            vec!["ctid".into()]
        } else {
            Vec::new()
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
            oid,
            names: Vec::new(),
            types: Vec::new(),
            kept: Kept::default(),
        };
        let (page, columns) = c.fetch(tx, n).await?;
        let paging = Some(if c.plan.by_key() { "key" } else { "offset" }.to_string());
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

    async fn fetch(&mut self, tx: &Transaction<'_>, cursor: u32, n: usize) -> Result<Page> {
        match self.cursors.get_mut(&cursor) {
            Some(Cursor::Sql(c)) => c.fetch(tx, n).await,
            Some(Cursor::Table(c)) => c.fetch(tx, n).await.map(|(page, _)| page),
            None => Err(gone_cursor()),
        }
    }

    async fn cell(&self, tx: &Transaction<'_>, cursor: u32, row: u64, col: usize) -> Result<Full> {
        match self.cursors.get(&cursor) {
            Some(Cursor::Sql(c)) => c.kept.get(row, col),
            Some(Cursor::Table(c)) => match c.keys.get(row as usize) {
                Some(key) if !key.is_empty() => {
                    let p = &c.plan;
                    let marks = (1..=key.len())
                        .map(|i| format!("${i}"))
                        .collect::<Vec<_>>()
                        .join(", ");
                    let sql = format!(
                        "SELECT * FROM {} WHERE ({}) = ({marks})",
                        p.from,
                        p.key.join(", ")
                    );
                    let params: Vec<&(dyn ToSql + Sync)> =
                        key.iter().map(|k| k as &(dyn ToSql + Sync)).collect();
                    let r = tx
                        .query_opt(&sql, &params)
                        .await
                        .map_err(|e| plain(&e))?
                        .ok_or("That row isn't there any more.")?;
                    if col >= r.len() {
                        return Err("That column isn't there any more.".into());
                    }
                    Ok(value(r.columns()[col].type_(), raw(&r, col)?).full())
                }
                _ => c.kept.get(row, col),
            },
            None => Err(gone_cursor()),
        }
    }
}

impl State {
    async fn apply(
        &mut self,
        tx: &Transaction<'_>,
        cursor: u32,
        edits: Vec<Edit>,
        dry_run: bool,
    ) -> Result<Applied> {
        let Some(Cursor::Table(c)) = self.cursors.get(&cursor) else {
            return Err("Only a table's rows can be changed here. Open the table again.".into());
        };
        let p = &c.plan;
        if p.key.is_empty() {
            return Err(
                "A view's rows can't be changed. Change the table it shows instead.".into(),
            );
        }
        if p.key == ["ctid"] {
            return Err("This table has no primary key, so Ferry can't tell its rows apart safely. Change it with SQL instead.".into());
        }
        // Each column's type as SQL writes it, without its length (the column checks that).
        let rows = tx
            .query(
                "SELECT attname::text, format_type(atttypid, NULL) FROM pg_attribute \
                 WHERE attrelid = $1 AND attnum > 0 AND NOT attisdropped",
                &[&c.oid],
            )
            .await
            .map_err(|e| plain(&e))?;
        let types: HashMap<String, String> = rows.iter().map(|r| (r.get(0), r.get(1))).collect();
        let nkey = p.key.len();
        let col = |i: usize| -> Result<(String, String)> {
            let name = c
                .names
                .get(i)
                .ok_or("That column isn't there any more. Open the table again.")?;
            let ty = types
                .get(name)
                .ok_or("That column isn't there any more. Open the table again.")?;
            Ok((quote(name), ty.clone()))
        };
        let text = |v: &Option<String>| v.clone().map_or(Val::Null, Val::Text);
        let shown = |v: &Val| export::literal(v, Dialect::Postgres);
        // Each statement, its values (text, then the key as it came), how it's shown, and the
        // row it's for.
        let mut todo: Vec<Statement> = Vec::new();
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
            // The key's test, its marks starting after `from` values; and how it's shown.
            let where_ = |key: &[RawParam], from: usize| {
                let marks: Vec<String> = (1..=nkey).map(|i| format!("${}", from + i)).collect();
                let shown: Vec<String> = p
                    .key
                    .iter()
                    .zip(key)
                    .zip(&c.types)
                    .map(|((k, v), ty)| {
                        let v = value(ty, v.0.as_deref());
                        format!("{k} = {}", shown(&val(v)))
                    })
                    .collect();
                (
                    format!("({}) = ({})", p.key.join(", "), marks.join(", ")),
                    shown.join(" AND "),
                )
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
                    for (n, (i, v)) in set.iter().enumerate() {
                        let (c, ty) = col(*i)?;
                        sets.push(format!("{c} = CAST(${}::text AS {ty})", n + 1));
                        shown_sets.push(format!("{c} = {}", shown(&text(v))));
                        vals.push(v.clone());
                    }
                    let (w, sw) = where_(key, vals.len());
                    todo.push((
                        format!("UPDATE {} SET {} WHERE {w}", p.from, sets.join(", ")),
                        vals,
                        key.clone(),
                        format!(
                            "UPDATE {} SET {} WHERE {sw};",
                            p.from,
                            shown_sets.join(", ")
                        ),
                        format!("Row {}", row + 1),
                    ));
                }
                Edit::Insert { values } => {
                    new_rows += 1;
                    let what = format!("New row {new_rows}");
                    if values.is_empty() {
                        let sql = format!("INSERT INTO {} DEFAULT VALUES", p.from);
                        todo.push((sql.clone(), Vec::new(), Vec::new(), format!("{sql};"), what));
                        continue;
                    }
                    let mut cols = Vec::new();
                    let mut marks = Vec::new();
                    for (n, (i, _)) in values.iter().enumerate() {
                        let (c, ty) = col(*i)?;
                        cols.push(c);
                        marks.push(format!("CAST(${}::text AS {ty})", n + 1));
                    }
                    let vals: Vec<Option<String>> = values.iter().map(|(_, v)| v.clone()).collect();
                    let shown_vals: Vec<String> = vals.iter().map(|v| shown(&text(v))).collect();
                    todo.push((
                        format!(
                            "INSERT INTO {} ({}) VALUES ({})",
                            p.from,
                            cols.join(", "),
                            marks.join(", ")
                        ),
                        vals,
                        Vec::new(),
                        format!(
                            "INSERT INTO {} ({}) VALUES ({});",
                            p.from,
                            cols.join(", "),
                            shown_vals.join(", ")
                        ),
                        what,
                    ));
                }
                Edit::Delete { row } => {
                    let key = key_of(*row)?;
                    let (w, sw) = where_(key, 0);
                    todo.push((
                        format!("DELETE FROM {} WHERE {w}", p.from),
                        Vec::new(),
                        key.clone(),
                        format!("DELETE FROM {} WHERE {sw};", p.from),
                        format!("Row {}", row + 1),
                    ));
                }
            }
        }
        let sql: Vec<String> = todo.iter().map(|t| t.3.clone()).collect();
        if dry_run {
            return Ok(Applied {
                sql,
                changed: 0,
                backup: None,
            });
        }
        let mut changed = 0;
        for (q, vals, key, _, what) in &todo {
            let mut params: Vec<&(dyn ToSql + Sync)> =
                vals.iter().map(|v| v as &(dyn ToSql + Sync)).collect();
            params.extend(key.iter().map(|k| k as &(dyn ToSql + Sync)));
            let n = tx
                .execute(q.as_str(), &params)
                .await
                .map_err(|e| format!("{what}: {}", plain(&e)))?;
            if n != 1 {
                return Err(if n == 0 {
                    format!("{what} isn't there any more, so nothing was saved. Refresh to see the table as it is now.")
                } else {
                    format!("{what} matches {n} rows, so nothing was saved.")
                });
            }
            changed += 1;
        }
        Ok(Applied {
            sql,
            changed,
            backup: None,
        })
    }
}

/// A value as `export` writes it.
fn val(v: V) -> Val {
    match v {
        V::Null => Val::Null,
        V::Int(s) | V::Num(s) => Val::Num(s),
        V::Text(s) => Val::Text(s),
        V::Bytes(b) => Val::Bytes(b),
    }
}

/// Writes a table's rows, or a query's, to `to`, a thousand at a time.
async fn export_rows(tx: &Transaction<'_>, q: Query, format: Format, to: &Path) -> Result<u64> {
    let (sql, table) = match q {
        Query::Sql { sql, .. } => {
            if !guard::reads(&sql) || ends_transaction(&sql).is_some() {
                return Err("Only a query that reads rows can be exported.".into());
            }
            (sql, vec!["results".to_string()])
        }
        Query::Table {
            table,
            sort,
            filter,
        } => {
            let mut sql = format!("SELECT * FROM {}", from(&table));
            if let Some(f) = filter.filter(|f| !f.trim().is_empty()) {
                sql.push_str(&format!(" WHERE ({f})"));
            }
            if let Some(s) = sort {
                sql.push_str(&format!(
                    " ORDER BY {}{}",
                    quote(&s.column),
                    if s.desc { " DESC" } else { "" }
                ));
            }
            (sql, vec![table.schema, table.name])
        }
    };
    let stmt = tx.prepare(&sql).await.map_err(|e| plain_in(&e, &sql))?;
    if stmt.columns().is_empty() || !stmt.params().is_empty() {
        return Err("Only a query that reads rows can be exported.".into());
    }
    let names = stmt
        .columns()
        .iter()
        .map(|c| c.name().to_string())
        .collect();
    let f = std::fs::File::create(to).map_err(|e| format!("Couldn't write the file: {e}"))?;
    let mut out = Writer::new(
        std::io::BufWriter::new(f),
        format,
        Dialect::Postgres,
        names,
        &table,
    )?;
    let portal = tx.bind(&stmt, &[]).await.map_err(|e| plain_in(&e, &sql))?;
    loop {
        let rows = tx
            .query_portal(&portal, 1000)
            .await
            .map_err(|e| plain(&e))?;
        for r in &rows {
            let vals = (0..r.len())
                .map(|i| Ok(val(value(r.columns()[i].type_(), raw(r, i)?))))
                .collect::<Result<Vec<_>>>()?;
            out.row(&vals)?;
        }
        if rows.len() < 1000 {
            break;
        }
    }
    out.finish()
}

impl SqlCursor {
    async fn fetch(&mut self, tx: &Transaction<'_>, n: usize) -> Result<Page> {
        self.used = Instant::now();
        if let Some(why) = &self.stopped {
            return Err(why.clone());
        }
        self.kept.clear();
        let Some(portal) = &self.portal else {
            return Ok(Page {
                rows: Vec::new(),
                done: true,
            });
        };
        let rows = match tx.query_portal(portal, n as i32).await {
            Ok(rows) => rows,
            Err(e) => {
                let e = plain(&e);
                self.portal = None;
                self.stopped = Some(e.clone());
                return Err(e);
            }
        };
        let mut out = Vec::with_capacity(rows.len());
        for r in &rows {
            let at = self.rows + out.len() as u64;
            debug_assert_eq!(r.len(), self.types.len());
            out.push(read_row(r, 0, at, &mut self.kept)?);
        }
        if out.len() < n {
            self.done = true;
            self.portal = None;
        }
        self.rows += out.len() as u64;
        Ok(Page {
            rows: out,
            done: self.done,
        })
    }

    fn stop(&mut self, why: &str) {
        if self.portal.take().is_some() && self.stopped.is_none() {
            self.stopped = Some(why.into());
        }
    }
}

impl TableCursor {
    async fn fetch(&mut self, tx: &Transaction<'_>, n: usize) -> Result<(Page, Vec<Column>)> {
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
        let stmt = tx.prepare(&sql).await.map_err(|e| plain(&e))?;
        let nkey = self.plan.key.len();
        if self.types.is_empty() {
            self.types = stmt.columns().iter().map(|c| c.type_().clone()).collect();
            self.names = stmt
                .columns()
                .iter()
                .skip(nkey)
                .map(|c| c.name().to_string())
                .collect();
        }
        let columns: Vec<Column> = stmt
            .columns()
            .iter()
            .skip(nkey)
            .map(|c| Column {
                name: c.name().to_string(),
                decl: Some(c.type_().name().to_string()),
            })
            .collect();
        let rows = tx
            .query(&stmt, &param_refs(&params))
            .await
            .map_err(|e| plain(&e))?;
        let mut out = Vec::with_capacity(rows.len());
        for r in &rows {
            let at = self.rows + out.len() as u64;
            out.push(read_row(r, nkey, at, &mut self.kept)?);
            if nkey > 0 {
                let key = (0..nkey)
                    .map(|i| Ok(RawParam(raw(r, i)?.map(<[u8]>::to_vec))))
                    .collect::<Result<Vec<_>>>()?;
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

/// A table's oid and kind (`pg_class.relkind`).
async fn relation(tx: &Transaction<'_>, t: &TableRef) -> Result<(u32, u8)> {
    tx.query_opt(
        "SELECT c.oid, c.relkind FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
         WHERE n.nspname = $1 AND c.relname = $2",
        &[&t.schema, &t.name],
    )
    .await
    .map_err(|e| plain(&e))?
    .map(|r| (r.get::<_, u32>(0), r.get::<_, i8>(1) as u8))
    .ok_or_else(|| format!("There's no table or view called “{}” any more.", t.name))
}

async fn columns(tx: &Transaction<'_>, oid: u32) -> Result<Vec<ColumnInfo>> {
    let rows = tx
        .query(
            "SELECT a.attname::text, format_type(a.atttypid, a.atttypmod), a.attnotnull, \
             pg_get_expr(d.adbin, d.adrelid), \
             coalesce((SELECT k.o FROM unnest(i.indkey) WITH ORDINALITY k(n, o) \
                       WHERE k.n = a.attnum), 0)::int4 \
             FROM pg_attribute a \
             LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum \
             LEFT JOIN pg_index i ON i.indrelid = a.attrelid AND i.indisprimary \
             WHERE a.attrelid = $1 AND a.attnum > 0 AND NOT a.attisdropped ORDER BY a.attnum",
            &[&oid],
        )
        .await
        .map_err(|e| plain(&e))?;
    Ok(rows
        .iter()
        .map(|r| ColumnInfo {
            name: r.get(0),
            decl: r.get(1),
            not_null: r.get(2),
            default: r.get(3),
            pk: r.get::<_, i32>(4) as u32,
        })
        .collect())
}

async fn indexes(tx: &Transaction<'_>, oid: u32) -> Result<Vec<IndexInfo>> {
    let rows = tx
        .query(
            "SELECT ic.relname::text, i.indisunique, i.indisprimary, \
             ARRAY(SELECT pg_get_indexdef(i.indexrelid, k, true) \
                   FROM generate_series(1, i.indnkeyatts::int) k ORDER BY k), \
             EXISTS(SELECT 1 FROM pg_constraint con WHERE con.conindid = i.indexrelid \
                    AND con.conrelid = i.indrelid AND con.contype = 'u') \
             FROM pg_index i JOIN pg_class ic ON ic.oid = i.indexrelid \
             WHERE i.indrelid = $1 ORDER BY i.indisprimary DESC, ic.relname",
            &[&oid],
        )
        .await
        .map_err(|e| plain(&e))?;
    Ok(rows
        .iter()
        .map(|r| IndexInfo {
            name: r.get(0),
            unique: r.get(1),
            columns: r.get(3),
            origin: if r.get::<_, bool>(2) {
                "pk"
            } else if r.get::<_, bool>(4) {
                "u"
            } else {
                "c"
            }
            .into(),
        })
        .collect())
}

async fn structure(tx: &Transaction<'_>, t: &TableRef) -> Result<Structure> {
    let (oid, kind) = relation(tx, t).await?;
    let columns = columns(tx, oid).await?;
    let indexes = indexes(tx, oid).await?;
    let err = |e: tokio_postgres::Error| plain(&e);
    let foreign = tx
        .query(
            "SELECT ARRAY(SELECT a.attname::text FROM unnest(con.conkey) WITH ORDINALITY k(n, o) \
                          JOIN pg_attribute a ON a.attrelid = con.conrelid AND a.attnum = k.n ORDER BY k.o), \
             con.confrelid::regclass::text, \
             ARRAY(SELECT a.attname::text FROM unnest(con.confkey) WITH ORDINALITY k(n, o) \
                   JOIN pg_attribute a ON a.attrelid = con.confrelid AND a.attnum = k.n ORDER BY k.o) \
             FROM pg_constraint con WHERE con.conrelid = $1 AND con.contype = 'f' ORDER BY con.conname",
            &[&oid],
        )
        .await
        .map_err(err)?
        .iter()
        .map(|r| ForeignKey {
            from: r.get(0),
            table: r.get(1),
            to: r.get(2),
        })
        .collect();
    let view = matches!(kind, b'v' | b'm');
    let mut create = Vec::new();
    if view {
        let def: String = tx
            .query_one("SELECT pg_get_viewdef($1::oid, true)", &[&oid])
            .await
            .map_err(err)?
            .get(0);
        let what = if kind == b'm' {
            "MATERIALIZED VIEW"
        } else {
            "VIEW"
        };
        create.push(format!(
            "CREATE {what} {} AS\n{}",
            from(t),
            def.trim_end().trim_end_matches(';')
        ));
    } else {
        let mut lines: Vec<String> = columns
            .iter()
            .map(|c| {
                let mut l = format!("    {} {}", quote(&c.name), c.decl);
                if c.not_null {
                    l.push_str(" NOT NULL");
                }
                if let Some(d) = &c.default {
                    let _ = write!(l, " DEFAULT {d}");
                }
                l
            })
            .collect();
        let cons = tx
            .query(
                "SELECT conname::text, pg_get_constraintdef(oid, true) FROM pg_constraint \
                 WHERE conrelid = $1 AND contype IN ('p', 'u', 'f', 'c', 'x') \
                 ORDER BY contype <> 'p', contype, conname",
                &[&oid],
            )
            .await
            .map_err(err)?;
        lines.extend(cons.iter().map(|r| {
            format!(
                "    CONSTRAINT {} {}",
                quote(&r.get::<_, String>(0)),
                r.get::<_, String>(1)
            )
        }));
        let what = match kind {
            b'f' => "FOREIGN TABLE",
            _ => "TABLE",
        };
        create.push(format!(
            "CREATE {what} {} (\n{}\n)",
            from(t),
            lines.join(",\n")
        ));
    }
    let more = tx
        .query(
            "SELECT pg_get_indexdef(i.indexrelid) FROM pg_index i \
             JOIN pg_class ic ON ic.oid = i.indexrelid \
             WHERE i.indrelid = $1 AND NOT EXISTS (SELECT 1 FROM pg_constraint c \
                 WHERE c.conindid = i.indexrelid AND c.conrelid = i.indrelid) \
             ORDER BY ic.relname",
            &[&oid],
        )
        .await
        .map_err(err)?;
    create.extend(more.iter().map(|r| r.get::<_, String>(0)));
    let triggers = tx
        .query(
            "SELECT pg_get_triggerdef(oid, true) FROM pg_trigger \
             WHERE tgrelid = $1 AND NOT tgisinternal ORDER BY tgname",
            &[&oid],
        )
        .await
        .map_err(err)?;
    create.extend(triggers.iter().map(|r| r.get::<_, String>(0)));
    Ok(Structure {
        kind: if view { "view" } else { "table" }.into(),
        columns,
        indexes,
        foreign,
        create,
        rowid: false,
    })
}

async fn count(tx: &Transaction<'_>, t: &TableRef) -> Result<u64> {
    let r = tx
        .query_one(&format!("SELECT count(*) FROM {}", from(t)), &[])
        .await
        .map_err(|e| plain(&e))?;
    Ok(r.get::<_, i64>(0) as u64)
}

/// The first words of `sql`, upper-cased, past comments.
fn first_words(sql: &str, n: usize) -> Vec<String> {
    let mut s = sql;
    loop {
        s = s.trim_start();
        if let Some(rest) = s.strip_prefix("--") {
            s = rest.find('\n').map_or("", |i| &rest[i..]);
        } else if let Some(rest) = s.strip_prefix("/*") {
            s = rest.find("*/").map_or("", |i| &rest[i + 2..]);
        } else {
            break;
        }
    }
    s.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|w| !w.is_empty())
        .take(n)
        .map(str::to_ascii_uppercase)
        .collect()
}

/// The statement ends or starts a transaction: refused, since the session keeps its own.
fn ends_transaction(sql: &str) -> Option<String> {
    let w = first_words(sql, 2);
    match w.first().map(String::as_str)? {
        "PREPARE" if w.get(1).is_some_and(|x| x == "TRANSACTION") => {
            Some("PREPARE TRANSACTION".into())
        }
        "COMMIT" if w.get(1).is_some_and(|x| x == "PREPARED") => Some("COMMIT PREPARED".into()),
        "ROLLBACK" if w.get(1).is_some_and(|x| x == "PREPARED") => Some("ROLLBACK PREPARED".into()),
        x @ ("BEGIN" | "START" | "COMMIT" | "END" | "ROLLBACK" | "ABORT" | "SAVEPOINT"
        | "RELEASE") => Some(x.to_string()),
        _ => None,
    }
}

/// The statement changes rows, so the number it touched is worth showing.
fn changes_rows(sql: &str) -> bool {
    matches!(
        first_words(sql, 1).first().map(String::as_str),
        Some("INSERT" | "UPDATE" | "DELETE" | "MERGE")
    )
}

// Type oids, from pg_type.dat.
const BOOL: u32 = 16;
const BYTEA: u32 = 17;
const CHAR: u32 = 18;
const NAME: u32 = 19;
const INT8: u32 = 20;
const INT2: u32 = 21;
const INT4: u32 = 23;
const TEXT: u32 = 25;
const OID: u32 = 26;
const TID: u32 = 27;
const XID: u32 = 28;
const CID: u32 = 29;
const JSON: u32 = 114;
const XML: u32 = 142;
const POINT: u32 = 600;
const CIDR: u32 = 650;
const FLOAT4: u32 = 700;
const FLOAT8: u32 = 701;
const UNKNOWN: u32 = 705;
const MACADDR8: u32 = 774;
const MONEY: u32 = 790;
const MACADDR: u32 = 829;
const INET: u32 = 869;
const BPCHAR: u32 = 1042;
const VARCHAR: u32 = 1043;
const DATE: u32 = 1082;
const TIME: u32 = 1083;
const TIMESTAMP: u32 = 1114;
const TIMESTAMPTZ: u32 = 1184;
const INTERVAL: u32 = 1186;
const TIMETZ: u32 = 1266;
const NUMERIC: u32 = 1700;
const RECORD: u32 = 2249;
const VOID: u32 = 2278;
const UUID: u32 = 2950;
const PG_LSN: u32 = 3220;
const JSONB: u32 = 3802;

fn value(ty: &Type, raw: Option<&[u8]>) -> V {
    match raw {
        None => V::Null,
        Some(b) => decode(ty, b).unwrap_or_else(|| V::Bytes(b.to_vec())),
    }
}

fn be<const N: usize>(b: &[u8]) -> Option<[u8; N]> {
    b.try_into().ok()
}

/// A value of type `ty` in Postgres's binary format, as text the way Postgres writes it. None
/// when the type isn't one known here, or the bytes aren't what it should be.
fn decode(ty: &Type, b: &[u8]) -> Option<V> {
    let text = |b: &[u8]| String::from_utf8(b.to_vec()).ok();
    Some(match ty.oid() {
        BOOL => V::Text(if *b.first()? != 0 { "true" } else { "false" }.into()),
        INT2 => V::Int(i16::from_be_bytes(be(b)?).to_string()),
        INT4 => V::Int(i32::from_be_bytes(be(b)?).to_string()),
        INT8 => V::Int(i64::from_be_bytes(be(b)?).to_string()),
        OID | XID | CID => V::Int(u32::from_be_bytes(be(b)?).to_string()),
        FLOAT4 => V::Num(float(f32::from_be_bytes(be(b)?) as f64, || {
            f32::from_be_bytes(be(b).unwrap_or_default()).to_string()
        })),
        FLOAT8 => {
            let f = f64::from_be_bytes(be(b)?);
            V::Num(float(f, || f.to_string()))
        }
        NUMERIC => V::Num(numeric(b)?),
        MONEY => {
            let c = i64::from_be_bytes(be(b)?);
            let sign = if c < 0 { "-" } else { "" };
            let c = c.unsigned_abs();
            V::Num(format!("{sign}{}.{:02}", c / 100, c % 100))
        }
        TEXT | VARCHAR | BPCHAR | NAME | UNKNOWN | JSON | XML => V::Text(text(b)?),
        JSONB => V::Text(text(b.strip_prefix(&[1])?)?),
        CHAR => V::Text(text(b)?),
        BYTEA => V::Bytes(b.to_vec()),
        UUID => {
            let h = hex(b);
            if h.len() != 32 {
                return None;
            }
            V::Text(format!(
                "{}-{}-{}-{}-{}",
                &h[..8],
                &h[8..12],
                &h[12..16],
                &h[16..20],
                &h[20..]
            ))
        }
        DATE => V::Text(date(i32::from_be_bytes(be(b)?))),
        TIME => V::Text(time(i64::from_be_bytes(be(b)?))),
        TIMETZ => {
            let us = i64::from_be_bytes(be(&b[..8.min(b.len())])?);
            // Seconds west of UTC.
            let zone = -i32::from_be_bytes(be(b.get(8..12)?)?);
            V::Text(format!("{}{}", time(us), offset(zone)))
        }
        TIMESTAMP => V::Text(timestamp(i64::from_be_bytes(be(b)?), "")),
        TIMESTAMPTZ => V::Text(timestamp(i64::from_be_bytes(be(b)?), "+00")),
        INTERVAL => V::Text(interval(
            i64::from_be_bytes(be(b.get(..8)?)?),
            i32::from_be_bytes(be(b.get(8..12)?)?),
            i32::from_be_bytes(be(b.get(12..16)?)?),
        )),
        INET | CIDR => V::Text(inet(b, ty.oid() == CIDR)?),
        MACADDR | MACADDR8 => {
            if b.len() != 6 && b.len() != 8 {
                return None;
            }
            V::Text(
                b.iter()
                    .map(|x| format!("{x:02x}"))
                    .collect::<Vec<_>>()
                    .join(":"),
            )
        }
        TID => {
            let block = u32::from_be_bytes(be(b.get(..4)?)?);
            let off = u16::from_be_bytes(be(b.get(4..6)?)?);
            V::Text(format!("({block},{off})"))
        }
        POINT => {
            let x = f64::from_be_bytes(be(b.get(..8)?)?);
            let y = f64::from_be_bytes(be(b.get(8..16)?)?);
            V::Text(format!("({x},{y})"))
        }
        PG_LSN => {
            let l = u64::from_be_bytes(be(b)?);
            V::Text(format!("{:X}/{:X}", l >> 32, l & 0xffff_ffff))
        }
        VOID => V::Text(String::new()),
        RECORD => V::Text(record(b, None)?),
        _ => match ty.kind() {
            Kind::Domain(inner) => return decode(inner, b),
            Kind::Enum(_) => V::Text(text(b)?),
            Kind::Array(elem) => V::Text(array(elem, b)?),
            Kind::Composite(fields) => {
                let types: Vec<Type> = fields.iter().map(|f| f.type_().clone()).collect();
                V::Text(record(b, Some(&types))?)
            }
            // Another type: many (citext, …) are sent as their text. Anything else is bytes.
            Kind::Simple => {
                let s = std::str::from_utf8(b).ok()?;
                if s.chars()
                    .any(|c| c.is_control() && !matches!(c, '\t' | '\n' | '\r'))
                {
                    return None;
                }
                V::Text(s.to_string())
            }
            _ => return None,
        },
    })
}

/// A float as Postgres writes it: NaN, Infinity, -Infinity, or the shortest form that reads back.
fn float(f: f64, shortest: impl FnOnce() -> String) -> String {
    if f.is_nan() {
        "NaN".into()
    } else if f.is_infinite() {
        if f > 0.0 { "Infinity" } else { "-Infinity" }.into()
    } else {
        shortest()
    }
}

fn hex(b: &[u8]) -> String {
    b.iter()
        .fold(String::with_capacity(b.len() * 2), |mut s, x| {
            let _ = write!(s, "{x:02x}");
            s
        })
}

/// numeric: its digits in base 10000, a weight (the power of 10000 of the first), a sign and
/// the number of decimal digits after the point.
fn numeric(b: &[u8]) -> Option<String> {
    let u16_at = |i: usize| Some(u16::from_be_bytes(be(b.get(i..i + 2)?)?));
    let ndigits = u16_at(0)? as usize;
    let weight = u16_at(2)? as i16 as i32;
    let sign = u16_at(4)?;
    let dscale = u16_at(6)? as usize;
    match sign {
        0xC000 => return Some("NaN".into()),
        0xD000 => return Some("Infinity".into()),
        0xF000 => return Some("-Infinity".into()),
        _ => {}
    }
    let digits = (0..ndigits)
        .map(|i| u16_at(8 + i * 2))
        .collect::<Option<Vec<u16>>>()?;
    let digit = |k: i32| {
        if k >= 0 {
            digits.get(k as usize).copied().unwrap_or(0)
        } else {
            0
        }
    };
    let mut s = String::new();
    if sign == 0x4000 {
        s.push('-');
    }
    if weight < 0 {
        s.push('0');
    } else {
        for k in 0..=weight {
            if k == 0 {
                let _ = write!(s, "{}", digit(k));
            } else {
                let _ = write!(s, "{:04}", digit(k));
            }
        }
    }
    if dscale > 0 {
        let mut frac = String::new();
        let mut k = weight + 1;
        while frac.len() < dscale {
            let _ = write!(frac, "{:04}", digit(k));
            k += 1;
        }
        frac.truncate(dscale);
        s.push('.');
        s.push_str(&frac);
    }
    Some(s)
}

/// Days since 1970-01-01 as a year, month and day (Howard Hinnant's `civil_from_days`).
fn civil(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

/// Days between 1970-01-01 and Postgres's epoch, 2000-01-01.
const EPOCH_DAYS: i64 = 10_957;
const DAY_US: i64 = 86_400_000_000;

/// A date as "YYYY-MM-DD", and the years before 1 as "… BC". The day after is the time's part.
fn ymd(days: i64) -> (String, bool) {
    let (y, m, d) = civil(days + EPOCH_DAYS);
    if y > 0 {
        (format!("{y:04}-{m:02}-{d:02}"), false)
    } else {
        (format!("{:04}-{m:02}-{d:02}", 1 - y), true)
    }
}

fn date(days: i32) -> String {
    match days {
        i32::MAX => "infinity".into(),
        i32::MIN => "-infinity".into(),
        d => {
            let (s, bc) = ymd(d as i64);
            if bc {
                format!("{s} BC")
            } else {
                s
            }
        }
    }
}

/// Microseconds as "HH:MM:SS", with the fraction when there is one.
fn time(us: i64) -> String {
    let secs = us.div_euclid(1_000_000);
    let frac = us.rem_euclid(1_000_000);
    let mut s = format!("{:02}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60);
    if frac != 0 {
        let f = format!("{frac:06}");
        s.push('.');
        s.push_str(f.trim_end_matches('0'));
    }
    s
}

/// A UTC offset in seconds as "+HH", "+HH:MM" or "+HH:MM:SS".
fn offset(secs: i32) -> String {
    let sign = if secs < 0 { '-' } else { '+' };
    let a = secs.unsigned_abs();
    let mut s = format!("{sign}{:02}", a / 3600);
    if !a.is_multiple_of(3600) {
        let _ = write!(s, ":{:02}", a / 60 % 60);
        if !a.is_multiple_of(60) {
            let _ = write!(s, ":{:02}", a % 60);
        }
    }
    s
}

fn timestamp(us: i64, zone: &str) -> String {
    match us {
        i64::MAX => "infinity".into(),
        i64::MIN => "-infinity".into(),
        us => {
            let (d, bc) = ymd(us.div_euclid(DAY_US));
            let t = time(us.rem_euclid(DAY_US));
            format!("{d} {t}{zone}{}", if bc { " BC" } else { "" })
        }
    }
}

/// An interval as Postgres writes it by default: "1 year 2 mons 3 days 04:05:06".
fn interval(us: i64, days: i32, months: i32) -> String {
    let mut parts: Vec<String> = Vec::new();
    let unit = |n: i64, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    let (y, m) = (months / 12, months % 12);
    if y != 0 {
        parts.push(unit(y.into(), "year", "years"));
    }
    if m != 0 {
        parts.push(unit(m.into(), "mon", "mons"));
    }
    if days != 0 {
        parts.push(unit(days.into(), "day", "days"));
    }
    if us != 0 || parts.is_empty() {
        let sign = if us < 0 { "-" } else { "" };
        parts.push(format!("{sign}{}", time(us.unsigned_abs() as i64)));
    }
    parts.join(" ")
}

/// inet and cidr: a family, the prefix's bits, whether it's cidr, the address's length, then it.
fn inet(b: &[u8], cidr: bool) -> Option<String> {
    let (family, bits, n) = (*b.first()?, *b.get(1)?, *b.get(3)? as usize);
    let addr = b.get(4..4 + n)?;
    let (s, full) = match family {
        2 => (
            std::net::Ipv4Addr::from(<[u8; 4]>::try_from(addr).ok()?).to_string(),
            32,
        ),
        3 => (
            std::net::Ipv6Addr::from(<[u8; 16]>::try_from(addr).ok()?).to_string(),
            128,
        ),
        _ => return None,
    };
    Some(if cidr || bits != full {
        format!("{s}/{bits}")
    } else {
        s
    })
}

/// An element of an array or a field of a row as text, for inside `{…}` or `(…)`.
fn element_text(ty: &Type, b: Option<&[u8]>) -> Option<String> {
    Some(match value(ty, b) {
        V::Null => return None,
        V::Int(s) | V::Num(s) | V::Text(s) => s,
        V::Bytes(b) => format!("\\x{}", hex(&b)),
    })
}

/// `s` quoted as inside an array or a row, when it must be.
fn quoted(s: &str, special: &[char]) -> String {
    if s.is_empty()
        || s.eq_ignore_ascii_case("NULL")
        || s.chars().any(|c| c.is_whitespace() || special.contains(&c))
    {
        format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        s.to_string()
    }
}

/// An array: its dimensions, then each element, as "{1,2,NULL}" (nested for more dimensions).
fn array(elem: &Type, b: &[u8]) -> Option<String> {
    let i32_at = |i: usize| Some(i32::from_be_bytes(be(b.get(i..i + 4)?)?));
    let ndim = i32_at(0)?;
    if ndim == 0 {
        return Some("{}".into());
    }
    if !(1..=6).contains(&ndim) {
        return None;
    }
    let dims = (0..ndim as usize)
        .map(|d| Some(i32_at(12 + d * 8)?.max(0) as usize))
        .collect::<Option<Vec<_>>>()?;
    let mut at = 12 + ndim as usize * 8;
    let total: usize = dims.iter().product();
    let mut items = Vec::with_capacity(total);
    for _ in 0..total {
        let len = i32_at(at)?;
        at += 4;
        if len < 0 {
            items.push("NULL".to_string());
        } else {
            let v = b.get(at..at + len as usize)?;
            at += len as usize;
            let s = element_text(elem, Some(v))?;
            items.push(quoted(&s, &['{', '}', ',', '"', '\\']));
        }
    }
    fn nest(dims: &[usize], items: &mut std::slice::Iter<'_, String>) -> String {
        let parts: Vec<String> = (0..dims[0])
            .map(|_| match dims.len() {
                1 => items.next().cloned().unwrap_or_default(),
                _ => nest(&dims[1..], items),
            })
            .collect();
        format!("{{{}}}", parts.join(","))
    }
    Some(nest(&dims, &mut items.iter()))
}

/// A row value: its fields, each with its type's oid, as "(1,abc,)".
fn record(b: &[u8], types: Option<&[Type]>) -> Option<String> {
    let i32_at = |i: usize| Some(i32::from_be_bytes(be(b.get(i..i + 4)?)?));
    let n = i32_at(0)?.max(0) as usize;
    let mut at = 4;
    let mut parts = Vec::with_capacity(n);
    for i in 0..n {
        let oid = i32_at(at)? as u32;
        let len = i32_at(at + 4)?;
        at += 8;
        let ty = types
            .and_then(|t| t.get(i).cloned())
            .or_else(|| Type::from_oid(oid))
            .unwrap_or(Type::BYTEA);
        if len < 0 {
            parts.push(String::new());
        } else {
            let v = b.get(at..at + len as usize)?;
            at += len as usize;
            let s = element_text(&ty, Some(v))?;
            parts.push(quoted(&s, &['(', ')', ',', '"', '\\']));
        }
    }
    Some(format!("({})", parts.join(",")))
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

/// The server's message as a sentence: Postgres writes them in lower case without a full stop.
fn sentence(s: &str) -> String {
    let mut c = s.chars();
    let mut out: String = match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    };
    if !out.ends_with(['.', '!', '?']) {
        out.push('.');
    }
    out
}

/// Postgres's error in plain words where it has a common cause.
fn plain(e: &tokio_postgres::Error) -> String {
    if let Some(db) = e.as_db_error() {
        let code = db.code();
        if *code == SqlState::QUERY_CANCELED {
            return "Stopped.".into();
        }
        if *code == SqlState::READ_ONLY_SQL_TRANSACTION {
            return "This connection is read-only, so it can't change the database.".into();
        }
        if *code == SqlState::INVALID_PASSWORD
            || *code == SqlState::INVALID_AUTHORIZATION_SPECIFICATION
        {
            return format!(
                "The server refused the user or password: {}",
                sentence(db.message())
            );
        }
        let mut s = sentence(db.message());
        if let Some(d) = db.detail() {
            let _ = write!(s, "\n{}", sentence(d));
        }
        if let Some(h) = db.hint() {
            let _ = write!(s, "\n{}", sentence(h));
        }
        return s;
    }
    if e.is_closed() {
        return "The connection to the server was lost. Connect again.".into();
    }
    sentence(&e.to_string())
}

/// As `plain`, naming the line of `sql` the error is on.
fn plain_in(e: &tokio_postgres::Error, sql: &str) -> String {
    match e.as_db_error().and_then(|d| d.position()) {
        Some(ErrorPosition::Original(p)) => {
            let line = sql
                .chars()
                .take((*p as usize).saturating_sub(1))
                .filter(|&c| c == '\n')
                .count()
                + 1;
            format!("Line {line}: {}", plain(e))
        }
        _ => plain(e),
    }
}

/// Why connecting failed, in words that say what to check.
fn connect_error(e: &tokio_postgres::Error, s: &Settings) -> String {
    if e.as_db_error().is_some() {
        return plain(e);
    }
    let mut why = e.to_string();
    let mut src = e.source();
    while let Some(x) = src {
        let _ = write!(why, ": {x}");
        src = x.source();
    }
    let at = if s.host.starts_with('/') {
        s.host.clone()
    } else {
        format!("{}:{}", s.host, s.port)
    };
    if why.contains("invalid peer certificate") {
        return format!(
            "The server's certificate isn't trusted ({why}). Choose the CA certificate it was made with, or, if you know this server, set TLS to “Required, certificate not checked”."
        );
    }
    if why.contains("server does not support TLS") {
        return format!(
            "{at} doesn't offer TLS. Set TLS to Off only if the network between you is trusted."
        );
    }
    if why.contains("Connection refused") {
        return format!("Nothing answered at {at}. Check the server and port, and that Postgres is running there.");
    }
    if why.contains("timed out") || why.contains("timeout") {
        return format!(
            "{at} didn't answer in time. Check the address, and that a firewall lets you through."
        );
    }
    format!("Can't connect to {at}: {why}")
}

/// Checks the certificate as usual, or (when `check` is off) accepts any, still checking the
/// handshake's signatures with it.
#[derive(Debug)]
struct Unchecked(Arc<WebPkiServerVerifier>);

impl ServerCertVerifier for Unchecked {
    fn verify_server_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        self.0.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        self.0.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.supported_verify_schemes()
    }
}

/// rustls (ring) trusting the usual roots and those in the CA file.
fn tls_config(check: bool, ca: Option<&Path>) -> Result<ClientConfig> {
    let mut roots = RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    if let Some(p) = ca {
        let bad = |e: &dyn std::fmt::Display| {
            format!(
                "Can't read the CA certificate {}: {e}. It should be a PEM file (-----BEGIN CERTIFICATE-----).",
                p.display()
            )
        };
        let mut n = 0;
        for c in CertificateDer::pem_file_iter(p).map_err(|e| bad(&e))? {
            roots.add(c.map_err(|e| bad(&e))?).map_err(|e| bad(&e))?;
            n += 1;
        }
        if n == 0 {
            return Err(bad(&"there's no certificate in it"));
        }
    }
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let builder = ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?;
    Ok(if check {
        builder.with_root_certificates(roots).with_no_client_auth()
    } else {
        let normal = WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider)
            .build()
            .map_err(|e| e.to_string())?;
        builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(Unchecked(normal)))
            .with_no_client_auth()
    })
}

#[cfg(test)]
mod tests;
