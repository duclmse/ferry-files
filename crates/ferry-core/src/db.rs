//! The Databases view's backend (docs/DB_BROWSER_PLAN.md): drivers and the sessions open on them.
//! Each driver is a `Driver`; what it opens is a `Session`, so the UI's commands never ask which
//! database they're talking to. There are SQLite (a file) and
//! PostgreSQL (a server). Both open read-only unless the connection allows changes; a database
//! file copied from a phone or server is always read-only.

pub mod ext;
pub mod guard;
pub mod postgres;
pub mod script;
pub mod sqlite;
/// A sample database for tests, the app's too (feature `test-support`).
#[cfg(any(test, feature = "test-support"))]
pub mod testdb;
pub mod tunnel;

use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

pub use ferry_db_protocol::{export, Result};
pub use ferry_db_protocol::{
    Applied, Cell, Column, ColumnInfo, DriverInfo, Edit, Field, ForeignKey, Full, IndexInfo, Node,
    Opened, Page, Query, Sort, Structure, TableRef,
};

/// Makes a backup of a database file on the computer before it's first changed: it's given the
/// file, and something that writes the backup to the path it's given. Returns the backup's path.
pub type Backup =
    Arc<dyn Fn(&Path, &mut dyn FnMut(&Path) -> Result<()>) -> Result<String> + Send + Sync>;

/// How a session is opened.
#[derive(Clone, Default)]
pub struct Opts {
    /// Changes are allowed; otherwise the driver makes sure none can be made.
    pub allow: bool,
    /// For a file on the computer: how to back it up before it's changed.
    pub backup: Option<Backup>,
    /// For a server: connect here instead of its host and port (an SSH tunnel's end).
    pub via: Option<std::net::SocketAddr>,
}

pub trait Driver: Send + Sync {
    fn info(&self) -> DriverInfo;
    /// Opens a session. `fields` follow `info().fields`; a "file" field holds a path on this
    /// computer.
    fn connect(&self, fields: &HashMap<String, String>, opts: Opts) -> Result<Box<dyn Session>>;
}

/// An open connection. Its calls may come from several threads at once: `cancel` in particular
/// arrives while another call is running, and stops it.
pub trait Session: Send + Sync {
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
pub struct Warning {
    /// What it destroys, a sentence each.
    pub what: Vec<String>,
    /// Ferry backs the database up before changing it (SQLite on the computer).
    pub backup: bool,
}

/// The built-in drivers.
pub fn drivers() -> Vec<Box<dyn Driver>> {
    vec![Box::new(sqlite::Sqlite), Box::new(postgres::Postgres)]
}

/// The driver called `name`: a built-in, or an extension that's on.
pub fn find_driver(name: &str) -> Result<Box<dyn Driver>> {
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
pub struct Sessions {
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

    pub fn get(&self, id: u32) -> Result<Arc<dyn Session>> {
        self.open(id).map(|(s, _)| s)
    }

    /// The session, and whether it allows changes.
    pub fn open(&self, id: u32) -> Result<(Arc<dyn Session>, bool)> {
        self.table()
            .get(&id)
            .map(|o| (o.s.clone(), o.allow))
            .ok_or_else(|| "That database isn't open any more. Open it again.".to_string())
    }

    pub fn add(&self, s: Box<dyn Session>, allow: bool) -> u32 {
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

    pub fn remove(&self, id: u32) -> Option<Arc<dyn Session>> {
        self.table().remove(&id).map(|o| o.s)
    }

    /// Whether a session has the database file `f` open (restoring it then is refused).
    pub fn has_file(&self, f: &Path) -> bool {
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
pub fn open_read_only(file: &Path) -> Result<Box<dyn Session>> {
    open_file(file, Opts::default())
}

/// An SQLite file on the computer, for a script, opened as `opts` say (`ferry.db` with
/// `{write = true}` allows changes, with a backup before the first).
pub fn open_file(file: &Path, opts: Opts) -> Result<Box<dyn Session>> {
    let path = crate::platform::app_path(file);
    sqlite::Sqlite.connect(&HashMap::from([("path".to_string(), path)]), opts)
}

/// The SFTP connection a server is reached through, as `sftp_connect` takes it.
#[derive(serde::Deserialize, Clone, Debug)]
pub struct Ssh {
    pub server: String,
    pub key_file: Option<String>,
    pub secret: Option<String>,
}

/// A session just opened.
#[derive(Serialize, Clone, Debug)]
pub struct Connected {
    pub id: u32,
    /// Changes are refused.
    pub read_only: bool,
    /// The database is a copy of a file on a phone or server, made for browsing.
    pub copy: bool,
}

/// Most tables a diagram shows.
const DIAGRAM_MAX: usize = 150;

/// A table as the diagram of foreign keys draws it.
#[derive(Serialize, Clone, Debug)]
pub struct DiagramTable {
    pub name: String,
    pub columns: Vec<ColumnInfo>,
    pub foreign: Vec<ForeignKey>,
}

#[derive(Serialize, Clone, Debug)]
pub struct Diagram {
    pub tables: Vec<DiagramTable>,
    /// Tables past DIAGRAM_MAX, left out.
    pub left_out: usize,
}

/// The tables of `schema` (not its views), with their columns and foreign keys.
pub fn diagram(s: &dyn Session, schema: &str) -> Result<Diagram> {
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
