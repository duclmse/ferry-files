//! The Databases view's backend (docs/DB_BROWSER_PLAN.md): drivers, the sessions open on them,
//! and the commands the view calls. Each driver is a `Driver`; what it opens is a `Session`, so
//! the commands never ask which database they're talking to. There are SQLite (a file) and
//! PostgreSQL (a server). Both open read-only unless the connection allows changes; a database
//! file copied from a phone or server is always read-only.

pub(crate) mod ext;
pub(crate) mod guard;
mod postgres;
pub(crate) mod script;
mod sqlite;
#[cfg(test)]
pub(crate) mod testdb;
mod tunnel;

use crate::{blocking, AppState};
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use tauri::State;

pub(crate) use ferry_db_protocol::{export, Result};
pub(crate) use ferry_db_protocol::{
    Applied, Cell, Column, ColumnInfo, DriverInfo, Edit, Field, ForeignKey, Full, IndexInfo, Node,
    Opened, Page, Query, Sort, Structure, TableRef,
};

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
    /// For a server: connect here instead of its host and port (an SSH tunnel's end).
    pub via: Option<std::net::SocketAddr>,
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

/// The confirmation a statement that destroys data needs.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub(crate) struct Warning {
    /// What it destroys, a sentence each.
    pub what: Vec<String>,
    /// Ferry backs the database up before changing it (SQLite on the computer).
    pub backup: bool,
}

/// The built-in drivers.
fn drivers() -> Vec<Box<dyn Driver>> {
    vec![Box::new(sqlite::Sqlite), Box::new(postgres::Postgres)]
}

/// The driver called `name`: a built-in, or an extension that's on.
fn find_driver(name: &str) -> Result<Box<dyn Driver>> {
    if ext::is_ext(name) {
        return ext::driver(name);
    }
    drivers()
        .into_iter()
        .find(|d| d.info().name == name)
        .ok_or_else(|| format!("Ferry has no driver called “{name}”."))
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

/// An SQLite file on the computer, opened read-only, for a script (`ferry.db`): not one of the
/// view's sessions, and never allowed changes.
pub(crate) fn open_read_only(file: &Path) -> Result<Box<dyn Session>> {
    open_file(file, Opts::default())
}

/// An SQLite file on the computer, for a script, opened as `opts` say (`ferry.db` with
/// `{write = true}` allows changes, with a backup before the first).
pub(crate) fn open_file(file: &Path, opts: Opts) -> Result<Box<dyn Session>> {
    let path = crate::platform::app_path(file);
    sqlite::Sqlite.connect(&HashMap::from([("path".to_string(), path)]), opts)
}

/// The SFTP connection a server is reached through, as `sftp_connect` takes it.
#[derive(serde::Deserialize, Clone, Debug)]
pub(crate) struct Ssh {
    server: String,
    key_file: Option<String>,
    secret: Option<String>,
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

/// Asks for a database file on the computer (with `certificate`, a CA certificate's file; with
/// `folder`, a folder of SQL scripts), as an app path; None when cancelled.
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn db_pick(
    app: tauri::AppHandle,
    certificate: Option<bool>,
    folder: Option<bool>,
) -> Result<Option<String>> {
    use tauri_plugin_dialog::DialogExt;
    let (what, exts): (&str, &[&str]) = if certificate.unwrap_or(false) {
        ("Certificates", &["pem", "crt", "cer"])
    } else {
        ("SQLite databases", &["sqlite", "sqlite3", "db", "db3"])
    };
    blocking(move || {
        let dialog = app.dialog().file();
        let picked = if folder.unwrap_or(false) {
            dialog.blocking_pick_folder()
        } else {
            dialog
                .add_filter(what, exts)
                .add_filter("All files", &["*"])
                .blocking_pick_file()
        };
        Ok(picked
            .and_then(|f| f.into_path().ok())
            .map(|p| crate::platform::app_path(&p)))
    })
    .await
}

/// The built-in drivers, then the extensions that are on (each is asked its form once).
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn db_drivers() -> Result<Vec<DriverInfo>> {
    blocking(|| {
        let all = drivers().into_iter().chain(ext::drivers());
        Ok(all.map(|d| d.info()).collect())
    })
    .await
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
    ssh: Option<Ssh>,
) -> Result<Connected> {
    // An extension's checks read its file, and its form is asked of it.
    let d = blocking(move || find_driver(&driver)).await?;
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
        via: None,
    };
    let info = d.info();
    let keys = |kind: &str| -> Vec<String> {
        info.fields
            .iter()
            .filter(|f| f.kind == kind)
            .map(|f| f.key.clone())
            .collect()
    };
    let (files, secrets) = (keys("file"), keys("secret"));
    let session = blocking(move || {
        for key in secrets {
            fields.remove(&key);
            if let Some(id) = &secret {
                if let Some(s) = crate::servers::secrets::get(id) {
                    fields.insert(key, s);
                }
            }
        }
        for key in files {
            if let Some(path) = fields.get_mut(&key).filter(|p| !p.trim().is_empty()) {
                let local = crate::files::local_copy(&dev, mac, path)?;
                *path = crate::platform::app_path(&local);
            }
        }
        let Some(ssh) = ssh else {
            return d.connect(&fields, opts);
        };
        // The database's host and port, as the SSH server sees them.
        let field = |k: &str| {
            let typed = fields.get(k).map(|v| v.trim()).filter(|v| !v.is_empty());
            let default = info
                .fields
                .iter()
                .find(|f| f.key == k)
                .map(|f| f.default.as_str());
            typed.or(default).map(str::to_string)
        };
        let (Some(host), Some(port)) = (field("host"), field("port")) else {
            return Err(format!("“{}” can't connect through SSH.", info.title));
        };
        let port = port
            .parse::<u16>()
            .map_err(|_| "The port is a number from 1 to 65535.".to_string())?;
        let via = crate::servers::sftp::Address::with_login(&ssh.server, ssh.key_file, ssh.secret)?;
        let t = tunnel::Tunnel::open(&via, &host, port)?;
        // An extension is told the tunnel's end in its fields; Postgres keeps its host for TLS.
        if ext::is_ext(&info.name) {
            fields.insert("host".into(), t.local.ip().to_string());
            fields.insert("port".into(), t.local.port().to_string());
        }
        let opts = Opts {
            via: Some(t.local),
            ..opts
        };
        let s = d.connect(&fields, opts)?;
        Ok(Box::new(tunnel::Tunneled {
            s,
            t: Mutex::new(t),
        }) as Box<dyn Session>)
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

/// Most tables a diagram shows.
const DIAGRAM_MAX: usize = 150;

/// A table as the diagram of foreign keys draws it.
#[derive(Serialize, Clone, Debug)]
pub(crate) struct DiagramTable {
    pub name: String,
    pub columns: Vec<ColumnInfo>,
    pub foreign: Vec<ForeignKey>,
}

#[derive(Serialize, Clone, Debug)]
pub(crate) struct Diagram {
    pub tables: Vec<DiagramTable>,
    /// Tables past DIAGRAM_MAX, left out.
    pub left_out: usize,
}

/// The tables of `schema` (not its views), with their columns and foreign keys.
fn diagram(s: &dyn Session, schema: &str) -> Result<Diagram> {
    let names: Vec<String> = s
        .tree(&[schema.to_string()])?
        .into_iter()
        .filter(|n| n.kind == "table")
        .map(|n| n.name)
        .collect();
    let left_out = names.len().saturating_sub(DIAGRAM_MAX);
    let mut tables = Vec::new();
    for name in names.into_iter().take(DIAGRAM_MAX) {
        let st = s.structure(&TableRef {
            schema: schema.to_string(),
            name: name.clone(),
        })?;
        tables.push(DiagramTable {
            name,
            columns: st.columns,
            foreign: st.foreign,
        });
    }
    Ok(Diagram { tables, left_out })
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn db_diagram(
    state: State<'_, AppState>,
    id: u32,
    schema: String,
) -> Result<Diagram> {
    let s = state.dbs.get(id)?;
    blocking(move || diagram(&*s, &schema)).await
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
    fn a_diagram_has_the_tables_and_their_keys() {
        let t = testdb::sample();
        let s = open_read_only(&t.path).unwrap();
        let d = diagram(&*s, "main").unwrap();
        let names: Vec<&str> = d.tables.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["notes", "tags"], "tables only, not the view");
        assert_eq!(d.left_out, 0);
        let tags = &d.tables[1];
        assert_eq!(tags.foreign.len(), 1);
        assert_eq!(tags.foreign[0].from, ["note_id"]);
        assert_eq!(tags.foreign[0].table, "notes");
        assert!(d.tables[0]
            .columns
            .iter()
            .any(|c| c.name == "id" && c.pk == 1));
    }
}
