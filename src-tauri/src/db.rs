//! The Databases view's backend (docs/DB_BROWSER_PLAN.md): drivers, the sessions open on them,
//! and the commands the view calls. Each driver is a `Driver`; what it opens is a `Session`, so
//! the commands never ask which database they're talking to. There are SQLite (a file) and
//! PostgreSQL (a server). Both open read-only unless the connection allows changes; a database
//! file copied from a phone or server is always read-only.

mod export;
mod guard;
mod postgres;
mod sqlite;
#[cfg(test)]
pub(crate) mod testdb;

use crate::{blocking, AppState};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use tauri::State;

pub(crate) type Result<T> = std::result::Result<T, String>;

/// Where text and blobs are cut in a page, in bytes. `db_cell` gives the whole value.
pub(crate) const CUT: usize = 4096;
/// The most of one value `db_cell` sends: more is cut, and says so.
const FULL_MAX: usize = 16 * 1024 * 1024;

/// What a driver is and the form for connecting with it.
#[derive(Serialize, Clone, Debug)]
pub(crate) struct DriverInfo {
    pub name: &'static str,
    pub title: &'static str,
    pub fields: Vec<Field>,
}

/// One field of a driver's connection form.
#[derive(Serialize, Clone, Debug)]
pub(crate) struct Field {
    pub key: &'static str,
    pub label: &'static str,
    /// "text", "number", "file", "secret" or "choice". A secret is never sent back to the
    /// view: it's kept in the keychain and `db_connect` reads it from there.
    pub kind: &'static str,
    pub default: &'static str,
    /// A choice's values and what each is called.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<(&'static str, &'static str)>,
}

/// Makes a backup of a database file on the computer before it's first changed: it's given the
/// file, and something that writes the backup to the path it's given. Returns the backup's path.
pub(crate) type Backup =
    Arc<dyn Fn(&Path, &mut dyn FnMut(&Path) -> Result<()>) -> Result<String> + Send + Sync>;

/// How a session is opened.
#[derive(Clone, Default)]
pub(crate) struct Opts {
    /// Changes are allowed; otherwise the driver makes sure none can be made.
    pub allow: bool,
    /// For a file on the computer: how to back it up before it's changed.
    pub backup: Option<Backup>,
}

pub(crate) trait Driver: Send + Sync {
    fn info(&self) -> DriverInfo;
    /// Opens a session. `fields` follow `info().fields`; a "file" field holds a path on this
    /// computer.
    fn connect(&self, fields: &HashMap<String, String>, opts: Opts) -> Result<Box<dyn Session>>;
}

/// An open connection. Its calls may come from several threads at once: `cancel` in particular
/// arrives while another call is running, and stops it.
pub(crate) trait Session: Send + Sync {
    /// One level of the tree under `at`: [] for the schemas, [schema] for its tables and
    /// views, [schema, table] for the table's columns, indexes and triggers.
    fn tree(&self, at: &[String]) -> Result<Vec<Node>>;
    fn structure(&self, table: &TableRef) -> Result<Structure>;
    /// The exact number of rows, which may take a while.
    fn count(&self, table: &TableRef) -> Result<u64>;
    /// Runs a query, or starts browsing a table, and returns the first `rows` rows.
    fn open(&self, query: Query, rows: usize) -> Result<Opened>;
    fn fetch(&self, cursor: u32, rows: usize) -> Result<Page>;
    fn close_cursor(&self, cursor: u32);
    /// The whole value of a cell that was cut in a page: `row` counts from the cursor's first.
    fn cell(&self, cursor: u32, row: u64, col: usize) -> Result<Full>;
    fn cancel(&self);
    /// Makes staged edits to the table a cursor browses, in one transaction: each must change
    /// exactly one row, or none is made. With `dry_run`, only says the SQL it would run.
    fn apply(&self, cursor: u32, edits: Vec<Edit>, dry_run: bool) -> Result<Applied>;
    /// Writes every row of a query, whole, to the file `to`; returns how many.
    fn export(&self, query: Query, format: export::Format, to: &Path) -> Result<u64>;
    /// Changes are backed up first (an SQLite file on the computer).
    fn backs_up(&self) -> bool {
        false
    }
    /// The database file on the computer, when the session has one open.
    fn file(&self) -> Option<PathBuf> {
        None
    }
}

/// A staged edit to a table's rows. `row` counts from the cursor's first row; a column is its
/// place in the cursor's columns, and a value is text (the database turns it into the column's
/// type) or None for NULL.
#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "op", rename_all = "snake_case")]
pub(crate) enum Edit {
    Update {
        row: u64,
        set: Vec<(usize, Option<String>)>,
    },
    Insert {
        values: Vec<(usize, Option<String>)>,
    },
    Delete {
        row: u64,
    },
}

/// What `apply` did, or with `dry_run` would do.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub(crate) struct Applied {
    /// The statements, with their values written in.
    pub sql: Vec<String>,
    pub changed: u64,
    /// The backup made first, the first time the session changed the file.
    pub backup: Option<String>,
}

/// The confirmation a statement that destroys data needs.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub(crate) struct Warning {
    /// What it destroys, a sentence each.
    pub what: Vec<String>,
    /// Ferry backs the database up before changing it (SQLite on the computer).
    pub backup: bool,
}

/// A value, as the grid shows it. Numbers are strings, so 64-bit integers reach the UI whole.
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(tag = "t", rename_all = "snake_case")]
pub(crate) enum Cell {
    Null,
    Int {
        v: String,
    },
    Float {
        v: String,
    },
    Text {
        v: String,
        /// The whole length in bytes, when `v` was cut.
        #[serde(skip_serializing_if = "Option::is_none")]
        len: Option<usize>,
    },
    Bytes {
        len: usize,
        /// The kind of file the bytes are, when they start like one.
        #[serde(skip_serializing_if = "Option::is_none")]
        mime: Option<&'static str>,
    },
}

impl Cell {
    pub(crate) fn int(v: i64) -> Cell {
        Cell::Int { v: v.to_string() }
    }

    pub(crate) fn float(v: f64) -> Cell {
        // As SQLite writes them: 2.0 rather than Rust's "2".
        let v = if v.is_finite() && v.fract() == 0.0 && v.abs() < 1e16 {
            format!("{v:.1}")
        } else {
            v.to_string()
        };
        Cell::Float { v }
    }

    /// Text cut at `CUT` bytes, on a character boundary.
    pub(crate) fn text(s: &str) -> Cell {
        if s.len() <= CUT {
            return Cell::Text {
                v: s.to_string(),
                len: None,
            };
        }
        let mut end = CUT;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        Cell::Text {
            v: s[..end].to_string(),
            len: Some(s.len()),
        }
    }

    pub(crate) fn bytes(b: &[u8]) -> Cell {
        Cell::Bytes {
            len: b.len(),
            mime: sniff(b),
        }
    }

    /// Whether the grid shows less than the whole value.
    pub(crate) fn is_cut(&self) -> bool {
        matches!(self, Cell::Text { len: Some(_), .. } | Cell::Bytes { .. })
    }
}

/// A whole value (`db_cell`): text, or bytes in base64, cut only past `FULL_MAX`.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub(crate) struct Full {
    pub text: Option<String>,
    pub base64: Option<String>,
    pub len: usize,
    pub mime: Option<&'static str>,
    /// Longer than `FULL_MAX`, so only its start is here.
    pub cut: bool,
}

impl Full {
    pub(crate) fn text(s: &str) -> Full {
        let mut end = s.len().min(FULL_MAX);
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        Full {
            text: Some(s[..end].to_string()),
            base64: None,
            len: s.len(),
            mime: None,
            cut: end < s.len(),
        }
    }

    pub(crate) fn bytes(b: &[u8]) -> Full {
        use base64::Engine;
        let end = b.len().min(FULL_MAX);
        Full {
            text: None,
            base64: Some(base64::engine::general_purpose::STANDARD.encode(&b[..end])),
            len: b.len(),
            mime: sniff(b),
            cut: end < b.len(),
        }
    }
}

/// What kind of file bytes are, from how they start.
pub(crate) fn sniff(b: &[u8]) -> Option<&'static str> {
    const KINDS: &[(&[u8], &str)] = &[
        (b"\x89PNG\r\n\x1a\n", "image/png"),
        (b"\xff\xd8\xff", "image/jpeg"),
        (b"GIF87a", "image/gif"),
        (b"GIF89a", "image/gif"),
        (b"BM", "image/bmp"),
        (b"%PDF-", "application/pdf"),
        (b"PK\x03\x04", "application/zip"),
        (b"\x1f\x8b", "application/gzip"),
        (b"SQLite format 3\0", "application/vnd.sqlite3"),
    ];
    if b.len() >= 12 && &b[..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        return Some("image/webp");
    }
    KINDS
        .iter()
        .find(|(magic, _)| b.starts_with(magic))
        .map(|(_, mime)| *mime)
}

/// An item in the tree.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub(crate) struct Node {
    pub name: String,
    /// "schema", "table", "view", "column", "index" or "trigger".
    pub kind: &'static str,
    /// A column's type and key, an index's columns.
    pub detail: String,
    /// Has nothing under it.
    pub leaf: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct TableRef {
    pub schema: String,
    pub name: String,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub(crate) struct Structure {
    /// "table" or "view".
    pub kind: &'static str,
    pub columns: Vec<ColumnInfo>,
    pub indexes: Vec<IndexInfo>,
    pub foreign: Vec<ForeignKey>,
    /// The statements that make it, its indexes and triggers.
    pub create: Vec<String>,
    /// SQLite: whether the table has a rowid (it isn't WITHOUT ROWID, and isn't a view).
    pub rowid: bool,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub(crate) struct ColumnInfo {
    pub name: String,
    pub decl: String,
    pub not_null: bool,
    pub default: Option<String>,
    /// Its place in the primary key, from 1; 0 when it isn't in it.
    pub pk: u32,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub(crate) struct IndexInfo {
    pub name: String,
    pub unique: bool,
    pub columns: Vec<String>,
    /// "c" made by CREATE INDEX, "u" for a UNIQUE constraint, "pk" for the primary key.
    pub origin: String,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub(crate) struct ForeignKey {
    pub from: Vec<String>,
    pub table: String,
    pub to: Vec<String>,
}

/// What to open: SQL as typed, or a table's rows.
#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Query {
    Sql {
        sql: String,
        /// The user confirmed what it destroys (`db_guard`); without it, such a statement is
        /// refused.
        #[serde(default)]
        confirmed: bool,
    },
    Table {
        table: TableRef,
        #[serde(default)]
        sort: Option<Sort>,
        /// A WHERE clause, without the WHERE.
        #[serde(default)]
        filter: Option<String>,
    },
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
pub(crate) struct Sort {
    pub column: String,
    #[serde(default)]
    pub desc: bool,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub(crate) struct Column {
    pub name: String,
    /// The type it was declared with, when it comes straight from a table's column.
    pub decl: Option<String>,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub(crate) struct Page {
    pub rows: Vec<Vec<Cell>>,
    /// No rows come after these.
    pub done: bool,
}

/// What `open` did: the cursor to fetch more from, the columns and the first rows, or, for a
/// statement that returns no rows, how many it changed.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub(crate) struct Opened {
    pub cursor: Option<u32>,
    pub columns: Vec<Column>,
    pub page: Page,
    pub changed: Option<u64>,
    /// How the table is paged: "key" (by its key) or "offset"; None for SQL.
    pub paging: Option<&'static str>,
    pub ms: u64,
}

/// The built-in drivers.
fn drivers() -> Vec<Box<dyn Driver>> {
    vec![Box::new(sqlite::Sqlite), Box::new(postgres::Postgres)]
}

/// The open sessions, by id. Each is behind an `Arc`, so a slow call doesn't hold the table and
/// `db_cancel` can reach the session while it works.
#[derive(Default)]
pub(crate) struct Sessions {
    open: Mutex<HashMap<u32, Open>>,
    next: AtomicU32,
}

struct Open {
    s: Arc<dyn Session>,
    allow: bool,
}

impl Sessions {
    fn table(&self) -> std::sync::MutexGuard<'_, HashMap<u32, Open>> {
        self.open.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn get(&self, id: u32) -> Result<Arc<dyn Session>> {
        self.open(id).map(|(s, _)| s)
    }

    /// The session, and whether it allows changes.
    fn open(&self, id: u32) -> Result<(Arc<dyn Session>, bool)> {
        self.table()
            .get(&id)
            .map(|o| (o.s.clone(), o.allow))
            .ok_or_else(|| "That database isn't open any more. Open it again.".to_string())
    }

    fn add(&self, s: Box<dyn Session>, allow: bool) -> u32 {
        let id = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        self.table().insert(
            id,
            Open {
                s: Arc::from(s),
                allow,
            },
        );
        id
    }

    fn remove(&self, id: u32) -> Option<Arc<dyn Session>> {
        self.table().remove(&id).map(|o| o.s)
    }

    /// Whether a session has the database file `f` open (restoring it then is refused).
    pub(crate) fn has_file(&self, f: &Path) -> bool {
        let same = |p: &Path| match (p.canonicalize(), f.canonicalize()) {
            (Ok(a), Ok(b)) => a == b,
            _ => p == f,
        };
        self.table()
            .values()
            .any(|o| o.s.file().is_some_and(|p| same(&p)))
    }
}

/// A session just opened.
#[derive(Serialize, Clone, Debug)]
pub(crate) struct Connected {
    pub id: u32,
    /// Changes are refused.
    pub read_only: bool,
    /// The database is a copy of a file on a phone or server, made for browsing.
    pub copy: bool,
}

/// Asks for a database file on the computer (with `certificate`, a CA certificate's file), as an
/// app path; None when cancelled.
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn db_pick(
    app: tauri::AppHandle,
    certificate: Option<bool>,
) -> Result<Option<String>> {
    use tauri_plugin_dialog::DialogExt;
    let (what, exts): (&str, &[&str]) = if certificate.unwrap_or(false) {
        ("Certificates", &["pem", "crt", "cer"])
    } else {
        ("SQLite databases", &["sqlite", "sqlite3", "db", "db3"])
    };
    blocking(move || {
        Ok(app
            .dialog()
            .file()
            .add_filter(what, exts)
            .add_filter("All files", &["*"])
            .blocking_pick_file()
            .and_then(|f| f.into_path().ok())
            .map(|p| crate::platform::app_path(&p)))
    })
    .await
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) fn db_drivers() -> Vec<DriverInfo> {
    drivers().iter().map(|d| d.info()).collect()
}

/// Opens a session. With `src` other than "mac", a "file" field names a file there: it's copied
/// to the computer first, and the copy is browsed. `secret` names the keychain entry holding the
/// "secret" field (the password), which the view never sends. With `allow`, changes are allowed,
/// except to a copy.
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn db_connect(
    state: State<'_, AppState>,
    driver: String,
    mut fields: HashMap<String, String>,
    src: Option<String>,
    secret: Option<String>,
    allow: Option<bool>,
) -> Result<Connected> {
    let d = drivers()
        .into_iter()
        .find(|d| d.info().name == driver)
        .ok_or_else(|| format!("Ferry has no driver called “{driver}”."))?;
    let mac = src.as_deref().is_none_or(|s| s == "mac");
    let dev = state.source(Some(src.as_deref().unwrap_or("mac")))?;
    // A copy's changes would be lost with it, so it isn't changed (see the plan's phase 3 notes).
    let allow = allow.unwrap_or(false) && mac;
    let opts = Opts {
        allow,
        backup: mac.then(|| {
            let dev = dev.clone();
            let b: Backup = Arc::new(
                move |file: &Path, copy: &mut dyn FnMut(&Path) -> Result<()>| {
                    dev.backup_with(&crate::platform::app_path(file), |dest| {
                        copy(dest).map_err(crate::device::DevError::Msg)
                    })
                    .map(|p| crate::platform::app_path(&p))
                    .map_err(|e| e.to_string())
                },
            );
            b
        }),
    };
    let info = d.info();
    let files: Vec<&'static str> = info
        .fields
        .iter()
        .filter(|f| f.kind == "file")
        .map(|f| f.key)
        .collect();
    let secrets: Vec<&'static str> = info
        .fields
        .iter()
        .filter(|f| f.kind == "secret")
        .map(|f| f.key)
        .collect();
    let session = blocking(move || {
        for key in secrets {
            fields.remove(key);
            if let Some(id) = &secret {
                if let Some(s) = crate::servers::secrets::get(id) {
                    fields.insert(key.to_string(), s);
                }
            }
        }
        for key in files {
            if let Some(path) = fields.get_mut(key).filter(|p| !p.trim().is_empty()) {
                let local = crate::files::local_copy(&dev, mac, path)?;
                *path = crate::platform::app_path(&local);
            }
        }
        d.connect(&fields, opts)
    })
    .await?;
    let id = state.dbs.add(session, allow);
    Ok(Connected {
        id,
        read_only: !allow,
        copy: !mac,
    })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn db_disconnect(state: State<'_, AppState>, id: u32) -> Result<()> {
    if let Some(s) = state.dbs.remove(id) {
        s.cancel();
        // The last call using it drops it; this waits for none.
        blocking(move || {
            drop(s);
            Ok(())
        })
        .await?;
    }
    Ok(())
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn db_tree(
    state: State<'_, AppState>,
    id: u32,
    at: Vec<String>,
) -> Result<Vec<Node>> {
    let s = state.dbs.get(id)?;
    blocking(move || s.tree(&at)).await
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn db_structure(
    state: State<'_, AppState>,
    id: u32,
    table: TableRef,
) -> Result<Structure> {
    let s = state.dbs.get(id)?;
    blocking(move || s.structure(&table)).await
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn db_count(state: State<'_, AppState>, id: u32, table: TableRef) -> Result<u64> {
    let s = state.dbs.get(id)?;
    blocking(move || s.count(&table)).await
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn db_open(
    state: State<'_, AppState>,
    id: u32,
    query: Query,
    rows: usize,
) -> Result<Opened> {
    let (s, allow) = state.dbs.open(id)?;
    if let Query::Sql {
        sql,
        confirmed: false,
    } = &query
    {
        // A read-only session refuses the change anyway, in its own words.
        let w = guard::warnings(sql);
        if allow && !w.is_empty() {
            return Err(format!("{} Confirm it to run it.", w.join(" ")));
        }
    }
    blocking(move || s.open(query, rows.clamp(1, 5000))).await
}

/// What the SQL would destroy, which needs confirming before `db_open` runs it; None when nothing
/// (or when the session allows no changes).
#[tauri::command(rename_all = "snake_case")]
pub(crate) fn db_guard(
    state: State<'_, AppState>,
    id: u32,
    sql: String,
) -> Result<Option<Warning>> {
    let (s, allow) = state.dbs.open(id)?;
    let what = guard::warnings(&sql);
    Ok((allow && !what.is_empty()).then(|| Warning {
        what,
        backup: s.backs_up(),
    }))
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn db_apply(
    state: State<'_, AppState>,
    id: u32,
    cursor: u32,
    edits: Vec<Edit>,
    dry_run: bool,
) -> Result<Applied> {
    let (s, allow) = state.dbs.open(id)?;
    if !allow && !dry_run {
        return Err("This connection is read-only. Allow changes on it first.".into());
    }
    if edits.is_empty() {
        return Err("There are no changes to save.".into());
    }
    blocking(move || s.apply(cursor, edits, dry_run)).await
}

/// What `db_export` wrote.
#[derive(Serialize, Clone, Debug)]
pub(crate) struct Exported {
    pub path: String,
    pub rows: u64,
}

/// Asks where to save, then writes every row of `query` there as `format` (csv, json or sql),
/// through `Device::write_from`, so a file it replaces is backed up. None when cancelled.
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn db_export(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    id: u32,
    query: Query,
    format: export::Format,
    name: String,
) -> Result<Option<Exported>> {
    use tauri_plugin_dialog::DialogExt;
    let s = state.dbs.get(id)?;
    let dev = state.source(Some("mac"))?;
    blocking(move || {
        let ext = format.ext();
        let clean: String = name
            .chars()
            .map(|c| if "/\\:*?\"<>|".contains(c) { '_' } else { c })
            .collect();
        let Some(to) = app
            .dialog()
            .file()
            .set_file_name(format!("{clean}.{ext}"))
            .add_filter(ext.to_uppercase(), &[ext])
            .blocking_save_file()
            .and_then(|f| f.into_path().ok())
        else {
            return Ok(None);
        };
        let path = crate::platform::app_path(&to);
        let tmp = std::env::temp_dir().join(format!(
            "ferry-export-{}-{}.{ext}",
            std::process::id(),
            EXPORTS.fetch_add(1, Ordering::Relaxed)
        ));
        let done = s.export(query, format, &tmp).and_then(|rows| {
            let now = dev.version(&path).map_err(|e| e.to_string())?;
            dev.write_from(&path, &tmp, now.as_deref(), now.is_none())
                .map_err(|e| e.to_string())?;
            Ok(rows)
        });
        let _ = std::fs::remove_file(&tmp);
        Ok(Some(Exported { path, rows: done? }))
    })
    .await
}

static EXPORTS: AtomicU32 = AtomicU32::new(0);

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn db_fetch(
    state: State<'_, AppState>,
    id: u32,
    cursor: u32,
    rows: usize,
) -> Result<Page> {
    let s = state.dbs.get(id)?;
    blocking(move || s.fetch(cursor, rows.clamp(1, 5000))).await
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn db_close(state: State<'_, AppState>, id: u32, cursor: u32) -> Result<()> {
    if let Ok(s) = state.dbs.get(id) {
        blocking(move || {
            s.close_cursor(cursor);
            Ok(())
        })
        .await?;
    }
    Ok(())
}

/// Stops what the session is doing. Not run in `blocking`: it must not wait behind the work.
#[tauri::command(rename_all = "snake_case")]
pub(crate) fn db_cancel(state: State<'_, AppState>, id: u32) {
    if let Ok(s) = state.dbs.get(id) {
        s.cancel();
    }
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn db_cell(
    state: State<'_, AppState>,
    id: u32,
    cursor: u32,
    row: u64,
    col: usize,
) -> Result<Full> {
    let s = state.dbs.get(id)?;
    blocking(move || s.cell(cursor, row, col)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_cut_on_a_character_boundary() {
        let long = testdb::long_text();
        let Cell::Text { v, len } = Cell::text(&long) else {
            panic!("not text")
        };
        assert_eq!(len, Some(long.len()));
        assert!(v.len() <= CUT && v.len() > CUT - 4);
        assert!(long.starts_with(&v));
        assert_eq!(
            Cell::text("short"),
            Cell::Text {
                v: "short".into(),
                len: None
            }
        );
    }

    #[test]
    fn floats_read_as_sqlite_writes_them() {
        assert_eq!(Cell::float(2.0), Cell::Float { v: "2.0".into() });
        assert_eq!(Cell::float(0.5), Cell::Float { v: "0.5".into() });
        assert_eq!(
            Cell::int(i64::MAX),
            Cell::Int {
                v: i64::MAX.to_string()
            }
        );
    }

    #[test]
    fn bytes_are_sniffed() {
        assert_eq!(sniff(&testdb::png()), Some("image/png"));
        assert_eq!(sniff(b"RIFF\0\0\0\0WEBPVP8 "), Some("image/webp"));
        assert_eq!(sniff(&testdb::long_blob()), None);
    }

    #[test]
    fn a_whole_value_is_cut_only_when_huge() {
        let f = Full::text(&testdb::long_text());
        assert!(!f.cut);
        assert_eq!(f.text, Some(testdb::long_text()));
        let big = vec![7u8; FULL_MAX + 1];
        let f = Full::bytes(&big);
        assert!(f.cut);
        assert_eq!(f.len, FULL_MAX + 1);
    }
}
