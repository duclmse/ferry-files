//! The SDK: what an extension implements, and the loop that serves it on stdin and stdout.

use crate::export::Format;
use crate::wire::{Envelope, Hello, Reply, Request};
use crate::{
    Applied, DriverInfo, Edit, Full, Node, Opened, Page, Query, Result, Structure, TableRef,
    PROTOCOL_VERSION,
};
use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};

/// A database an extension can open.
pub trait Driver: Send + Sync + 'static {
    /// What it is and its connection form. Ferry names the driver after its executable, so
    /// `name` here is only for the driver's own use.
    fn info(&self) -> DriverInfo;
    /// Opens the session. `fields` follow `info().fields`. With `allow` false, make sure nothing
    /// can be changed: open the database read-only, as far as it can be.
    fn connect(&self, fields: &HashMap<String, String>, allow: bool) -> Result<Box<dyn Session>>;
}

/// An open session. Its calls may come from several threads at once: `cancel` in particular
/// arrives while another call is running, and should make that call return soon, with an error.
pub trait Session: Send + Sync {
    /// One level of the tree under `at`: [] for the schemas, [schema] for its tables and
    /// views, [schema, table] for the table's columns, indexes and triggers.
    fn tree(&self, at: &[String]) -> Result<Vec<Node>>;
    fn structure(&self, table: &TableRef) -> Result<Structure>;
    /// The exact number of rows.
    fn count(&self, table: &TableRef) -> Result<u64>;
    /// Runs a query, or starts browsing a table, and returns the first `rows` rows. Cut text and
    /// bytes at `CUT` (`Cell::text` and `Cell::bytes` do).
    fn open(&self, query: Query, rows: usize) -> Result<Opened>;
    fn fetch(&self, cursor: u32, rows: usize) -> Result<Page>;
    fn close_cursor(&self, cursor: u32);
    /// The whole value of a cell that was cut in a page: `row` counts from the cursor's first.
    fn cell(&self, cursor: u32, row: u64, col: usize) -> Result<Full>;
    fn cancel(&self);
    /// Makes staged edits to the table a cursor browses, in one transaction: each must change
    /// exactly one row, or none is made. With `dry_run`, only says the SQL it would run.
    fn apply(&self, cursor: u32, edits: Vec<Edit>, dry_run: bool) -> Result<Applied>;
    /// Writes every row of a query, whole, to the file `to` (`export::Writer` does the
    /// writing); returns how many.
    fn export(&self, query: Query, format: Format, to: &Path) -> Result<u64>;
}

/// Serves `driver` on stdin and stdout until stdin closes. An extension's `main` calls it when
/// started with the argument `serve`.
pub fn serve<D: Driver>(driver: D) -> std::io::Result<()> {
    serve_on(driver, std::io::stdin().lock(), std::io::stdout())
}

type Out = Arc<Mutex<Box<dyn Write + Send>>>;

fn send(out: &Out, id: u64, r: Result<serde_json::Value>) {
    let reply = match r {
        Ok(v) => Reply {
            id,
            ok: Some(v),
            err: None,
        },
        Err(e) => Reply {
            id,
            ok: None,
            err: Some(e),
        },
    };
    let Ok(mut line) = serde_json::to_vec(&reply) else {
        return;
    };
    line.push(b'\n');
    let mut w = out.lock().unwrap_or_else(|e| e.into_inner());
    // Ferry gone: there's nobody to tell.
    let _ = w.write_all(&line).and_then(|()| w.flush());
}

fn json<T: serde::Serialize>(r: Result<T>) -> Result<serde_json::Value> {
    r.and_then(|v| serde_json::to_value(v).map_err(|e| e.to_string()))
}

/// `serve` on any pipes, for tests.
pub fn serve_on<D: Driver>(
    driver: D,
    input: impl BufRead,
    output: impl Write + Send + 'static,
) -> std::io::Result<()> {
    let out: Out = Arc::new(Mutex::new(Box::new(output)));
    let driver = Arc::new(driver);
    let session: Arc<Mutex<Option<Arc<dyn Session>>>> = Arc::default();
    // Set by a `hello` in this protocol's version; until then nothing else is served.
    let mut ready = false;
    for line in input.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let Envelope { id, req } = match serde_json::from_str::<Envelope>(&line) {
            Ok(e) => e,
            Err(e) => {
                let id = serde_json::from_str::<serde_json::Value>(&line)
                    .ok()
                    .and_then(|v| v.get("id")?.as_u64())
                    .unwrap_or(0);
                send(
                    &out,
                    id,
                    Err(format!("The driver couldn't read the request: {e}")),
                );
                continue;
            }
        };
        match req {
            Request::Hello { version } => {
                ready = version == PROTOCOL_VERSION;
                let hello = Hello {
                    version: PROTOCOL_VERSION,
                    info: driver.info(),
                };
                send(&out, id, json(Ok(hello)));
            }
            _ if !ready => send(
                &out,
                id,
                Err(
                    "The driver protocol's versions don't match, so the driver won't serve.".into(),
                ),
            ),
            // At once, on this thread: what it stops is running on another.
            Request::Cancel => {
                let s = session.lock().unwrap_or_else(|e| e.into_inner()).clone();
                if let Some(s) = s {
                    s.cancel();
                }
                send(&out, id, Ok(serde_json::Value::Null));
            }
            req => {
                let (out, driver, session) = (out.clone(), driver.clone(), session.clone());
                std::thread::spawn(move || {
                    let r = run(&*driver, &session, req);
                    send(&out, id, r);
                });
            }
        }
    }
    Ok(())
}

fn run(
    driver: &dyn Driver,
    session: &Mutex<Option<Arc<dyn Session>>>,
    req: Request,
) -> Result<serde_json::Value> {
    if let Request::Connect { fields, allow } = req {
        if session.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
            return Err("This driver's process already has a session open.".into());
        }
        let s = driver.connect(&fields, allow)?;
        *session.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::from(s));
        return Ok(serde_json::Value::Null);
    }
    let s = session
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .ok_or("The driver isn't connected yet.")?;
    match req {
        Request::Tree { at } => json(s.tree(&at)),
        Request::Structure { table } => json(s.structure(&table)),
        Request::Count { table } => json(s.count(&table)),
        Request::Open { query, rows } => json(s.open(query, rows)),
        Request::Fetch { cursor, rows } => json(s.fetch(cursor, rows)),
        Request::CloseCursor { cursor } => {
            s.close_cursor(cursor);
            Ok(serde_json::Value::Null)
        }
        Request::Cell { cursor, row, col } => json(s.cell(cursor, row, col)),
        Request::Apply {
            cursor,
            edits,
            dry_run,
        } => json(s.apply(cursor, edits, dry_run)),
        Request::Export { query, format, to } => json(s.export(query, format, Path::new(&to))),
        Request::Hello { .. } | Request::Connect { .. } | Request::Cancel => {
            Err("That request isn't served here.".into())
        }
    }
}
