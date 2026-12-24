//! The index as SQLite's virtual table `files`, a range of its unpacked copy at a time, and the connections
//! that read it.

use crate::db::fsid::delimited::{Delimited, DelimitedTable};
use crate::db::fsid::editing::{Stage, lock};
use crate::db::fsid::index::{self, Entry, Find, Index, Reader, folder};
#[cfg(feature = "fsd")]
use crate::db::fsid::live::LiveFiles;
#[cfg(feature = "fsd")]
use ferry_core::fsd::rows::Rows as Fsd;
use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use rusqlite::types::{Null, Value, ValueRef};
use rusqlite::vtab::{
    Context, CreateVTab, Filters, IndexConstraintOp, IndexInfo, Inserts, Module, UpdateVTab,
    Updates, VTab, VTabConnection, VTabCursor, VTabKind, Values,
};
use rusqlite::{Connection, Error, Result, ffi};
use std::borrow::Cow;
use std::cell::{OnceCell, RefCell};
use std::ffi::{CStr, c_int};
use std::marker::PhantomData;
use std::sync::{Arc, Mutex};

/// An index's `files` columns and their types, in order: `FilesCursor::file` and the live index's
/// cursor go by it. A HIDDEN one is there for queries that name it, and `*` leaves it out.
pub const FILES: [(&str, &str); 15] = [
    ("id", "INTEGER"),
    ("path", "TEXT"),
    ("name", "TEXT"),
    ("extension", "TEXT"),
    ("kind", "TEXT"),
    ("size", "INTEGER"),
    ("modified", "TEXT"),
    ("changed", "TEXT"),
    ("hidden", "INTEGER"),
    ("archive", "TEXT"),
    ("attributes", "INTEGER"),
    ("content_indexed", "INTEGER"),
    ("generation", "INTEGER"),
    ("full_path", "TEXT HIDDEN"),
    ("folder", "TEXT HIDDEN"),
];
/// A file list's `files` columns: what an `.efu` file has, under its own names.
/// `listed` and `editing` go by it.
pub const LISTED: [(&str, &str); 5] = [
    ("Filename", "TEXT"),
    ("Size", "INTEGER"),
    ("Date Modified", "TEXT"),
    ("Date Created", "TEXT"),
    ("Attributes", "INTEGER"),
];
pub const META: [(&str, &str); 2] = [("key", "TEXT"), ("value", "TEXT")];
pub const HEADER: [(&str, &str); 2] = [("name", "TEXT"), ("value", "INTEGER")];
pub const EXTENSIONS: [(&str, &str); 3] = [
    ("extension", "TEXT"),
    ("files", "INTEGER"),
    ("bytes", "INTEGER"),
];
pub const EXTENSIONS_SQL: &str = "CREATE VIEW extensions AS
SELECT extension, count(*) AS files, sum(size) AS bytes
FROM files WHERE kind = 'file' GROUP BY extension ORDER BY files DESC";

/// The statement that makes a table with these columns.
pub fn create<N: AsRef<str>, T: AsRef<str>>(name: &str, columns: &[(N, T)]) -> String {
    let columns: Vec<String> = columns
        .iter()
        .map(|(n, t)| format!("{} {}", quote(n.as_ref()), t.as_ref()))
        .collect();
    format!("CREATE TABLE {}({})", quote(name), columns.join(", "))
}

/// `name` as SQL names it: as it is when it can be, else in double quotes.
pub fn quote(name: &str) -> String {
    let plain = name
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        // SAFETY: SQLite reads `len` bytes of `name`, which outlives the call.
        && unsafe { ffi::sqlite3_keyword_check(name.as_ptr().cast(), name.len() as c_int) } == 0;
    if plain {
        name.into()
    } else {
        format!("\"{}\"", name.replace('"', "\"\""))
    }
}

/// A table or view a session shows.
#[derive(Clone)]
pub struct Table {
    pub name: String,
    pub kind: &'static str,
    pub columns: Vec<(String, String)>,
    /// The SQL that makes it, shown as its structure.
    pub create: String,
    /// The column that names a row, if one does.
    pub key: Option<&'static str>,
}

impl Table {
    fn of(name: &str, kind: &'static str, columns: &[(&str, &str)], create: String) -> Table {
        Table {
            name: name.into(),
            kind,
            columns: columns
                .iter()
                .filter(|(_, t)| !t.ends_with(" HIDDEN"))
                .map(|(n, t)| (n.to_string(), t.to_string()))
                .collect(),
            create,
            key: None,
        }
    }
}

/// What a session reads: a saved index, the running fsd's, or a file of delimited text.
#[derive(Clone)]
pub enum Source {
    File(Arc<Index>),
    #[cfg(feature = "fsd")]
    Live,
    Delimited(Arc<Delimited>),
}

impl Source {
    pub fn tables(&self) -> Vec<Table> {
        if let Source::Delimited(d) = self {
            return vec![Table {
                name: d.table.clone(),
                kind: "table",
                columns: d.columns.clone(),
                create: create(&d.table, &d.columns),
                key: None,
            }];
        }
        let columns = self.files();
        let mut files = Table::of("files", "table", columns, create("files", columns));
        let mut out = vec![];
        if self.is_list() {
            out.push(files);
        } else {
            files.key = Some("id");
            out.push(files);
            out.push(Table::of(
                "extensions",
                "view",
                &EXTENSIONS,
                EXTENSIONS_SQL.into(),
            ));
        }
        out.push(Table::of("meta", "table", &META, create("meta", &META)));
        out.push(Table::of(
            "header",
            "table",
            &HEADER,
            create("header", &HEADER),
        ));
        out
    }

    /// An Everything file list, which has columns of its own.
    fn is_list(&self) -> bool {
        matches!(self, Source::File(x) if x.is_list())
    }

    fn files(&self) -> &'static [(&'static str, &'static str)] {
        match self {
            Source::File(index) => columns(index),
            _ => &FILES,
        }
    }
}

/// Where a statement puts its changes to a list's `files`.
pub type Staging = Arc<Mutex<Stage>>;

/// A connection of its own to the index, which reaches no file. Nothing in it can be changed but
/// a list's `files`, given a `stage` to put the changes in.
pub fn connect(source: &Source, stage: Option<Staging>) -> Result<Connection> {
    let mut c = Connection::open_in_memory()?;
    if let Source::Delimited(d) = source {
        const MODULE: Module<DelimitedTable> = Module::read_only_module();
        c.create_module(c"delimited", &MODULE, Some(d.clone()))?;
        c.execute_batch(&format!(
            "CREATE VIRTUAL TABLE {} USING delimited;",
            quote(&d.table)
        ))?;
        c.authorizer(Some(may))?;
        return Ok(c);
    }
    let (meta, header) = match source {
        Source::File(index) => {
            const READ: Module<Files> = Module::read_only_module();
            const CHANGE: Module<Files> = Module::update_module();
            let module = if stage.is_some() { &CHANGE } else { &READ };
            let reads = Reads {
                index: index.clone(),
                stage: stage.clone(),
            };
            c.create_module(c"fsid", module, Some(reads))?;
            c.execute_batch("CREATE VIRTUAL TABLE files USING fsid;")?;
            (index.meta.clone(), index.header.clone())
        }
        Source::Delimited(_) => (vec![], vec![]),
        #[cfg(feature = "fsd")]
        Source::Live => {
            const MODULE: Module<LiveFiles> = Module::read_only_module();
            c.create_module(c"fsd_live", &MODULE, None)?;
            c.execute_batch("CREATE VIRTUAL TABLE files USING fsd_live;")?;
            let header = Fsd::connect()
                .and_then(|mut f| f.stats())
                .map_err(Error::ModuleError)?;
            (
                vec![("source".into(), "Ferry Service (live)".into())],
                header
                    .into_iter()
                    .map(|(k, v)| (k, i64::try_from(v).unwrap_or(i64::MAX)))
                    .collect(),
            )
        }
    };
    if !source.is_list() {
        c.execute_batch(EXTENSIONS_SQL)?;
    }
    c.execute_batch(&format!(
        "{}; {};",
        create("meta", &META),
        create("header", &HEADER)
    ))?;
    for m in &meta {
        c.execute("INSERT INTO meta VALUES (?1, ?2)", (&m.0, &m.1))?;
    }
    for h in &header {
        c.execute("INSERT INTO header VALUES (?1, ?2)", (h.0, h.1))?;
    }
    if stage.is_some() {
        c.authorizer(Some(may_change))?;
    } else {
        c.authorizer(Some(may))?;
    }
    Ok(c)
}

/// What typed SQL may do: read. ATTACH and VACUUM INTO would write files elsewhere.
fn may(c: AuthContext<'_>) -> Authorization {
    let ok = match c.action {
        AuthAction::Select | AuthAction::Read { .. } | AuthAction::Recursive => true,
        AuthAction::Function { function_name } => {
            !function_name.eq_ignore_ascii_case("load_extension")
        }
        AuthAction::Pragma { pragma_name, .. } => ["table_info", "table_xinfo", "table_list"]
            .iter()
            .any(|p| pragma_name.eq_ignore_ascii_case(p)),
        _ => false,
    };
    if ok {
        Authorization::Allow
    } else {
        Authorization::Deny
    }
}

/// `may`, and changing the rows of `files`.
fn may_change(c: AuthContext<'_>) -> Authorization {
    match c.action {
        AuthAction::Insert { table_name: t }
        | AuthAction::Delete { table_name: t }
        | AuthAction::Update { table_name: t, .. }
            if t.eq_ignore_ascii_case("files") =>
        {
            Authorization::Allow
        }
        _ => may(c),
    }
}

/// The columns `index`'s `files` has.
fn columns(index: &Index) -> &'static [(&'static str, &'static str)] {
    if index.is_list() { &LISTED } else { &FILES }
}

#[derive(Clone)]
struct Reads {
    index: Arc<Index>,
    stage: Option<Staging>,
}

#[repr(C)]
struct Files {
    /// Base class. Must be first
    base: ffi::sqlite3_vtab,
    index: Arc<Index>,
    stage: Option<Staging>,
}

// SAFETY: `repr(C)` with the `sqlite3_vtab` first, as the trait asks.
unsafe impl<'vtab> VTab<'vtab> for Files {
    type Aux = Reads;
    type Cursor = FilesCursor<'vtab>;

    fn connect(
        _db: &mut VTabConnection,
        aux: Option<&Reads>,
        _module: &[u8],
        _database: &[u8],
        _table: &[u8],
        _args: &[&[u8]],
    ) -> Result<(Cow<'static, CStr>, Self)> {
        let Reads { index, stage } = aux
            .cloned()
            .ok_or_else(|| rusqlite::Error::ModuleError("no index".into()))?;
        let sql = std::ffi::CString::new(create("x", columns(&index)))?;
        Ok((
            Cow::Owned(sql),
            Files {
                base: ffi::sqlite3_vtab::default(),
                index,
                stage,
            },
        ))
    }

    /// By the condition that leaves the fewest entries to read, or all of them.
    fn best_index(&self, info: &mut IndexInfo) -> Result<bool> {
        let all = self.index.len() as f64;
        let columns = columns(&self.index);
        let mut best = (By::All, 0, all);
        for (i, c) in info.constraints().enumerate() {
            let Some(by) = By::of(columns, c.column(), c.operator()).filter(|_| c.is_usable())
            else {
                continue;
            };
            // Paths are compared as they are, so not for COLLATE NOCASE.
            if matches!(by, By::Folder | By::Path) && info.collation(i)? != "BINARY" {
                continue;
            }
            let rows = match by {
                By::Id | By::Path => 1.,
                By::Folder => 50.,
                By::Like | By::Glob => all / 10.,
                By::All => all,
            };
            if rows < best.2 {
                best = (by, i, rows);
            }
        }
        let (by, i, rows) = best;
        if by != By::All {
            info.constraint_usage(i).set_argv_index(1);
        }
        info.set_idx_num(by as c_int);
        // Finding a path reads the folders on the way to it.
        let way = if matches!(by, By::Id | By::All) {
            0.
        } else {
            200.
        };
        info.set_estimated_cost(rows + way);
        info.set_estimated_rows(rows as i64);
        Ok(true)
    }

    fn open(&'vtab mut self) -> Result<FilesCursor<'vtab>> {
        Ok(FilesCursor {
            base: ffi::sqlite3_vtab_cursor::default(),
            index: self.index.clone(),
            reader: RefCell::new(Reader::new()),
            rows: Rows::All(0..0),
            row: None,
            path: OnceCell::new(),
            phantom: PhantomData,
        })
    }
}

impl<'vtab> CreateVTab<'vtab> for Files {
    const KIND: VTabKind = VTabKind::Default;
}

impl Files {
    fn staged<T>(&self, f: impl FnOnce(&mut Stage) -> std::result::Result<T, String>) -> Result<T> {
        let stage = self
            .stage
            .as_ref()
            .ok_or_else(|| Error::ModuleError("This can only be read here.".into()))?;
        f(&mut lock(stage)).map_err(Error::ModuleError)
    }
}

/// The columns' values SQLite gives a change, after the row's old and new numbers.
fn given(args: &Values<'_>) -> Result<Vec<(usize, Value)>> {
    (0..LISTED.len())
        .map(|i| Ok((i, args.get(i + 2)?)))
        .collect()
}

/// Staged only: `ListFile::save` writes them all once the statement has run.
impl<'vtab> UpdateVTab<'vtab> for Files {
    fn delete(&mut self, row: ValueRef<'_>) -> Result<()> {
        let row = row.as_i64()?;
        self.staged(|s| s.delete(row))
    }

    fn insert(&mut self, args: &Inserts<'_>) -> Result<i64> {
        if args.get::<Option<i64>>(1)?.is_some() {
            return Err(Error::ModuleError("A row's number can't be chosen.".into()));
        }
        let set = given(args)?;
        self.staged(|s| s.insert(set))
    }

    fn update(&mut self, args: &Updates<'_>) -> Result<()> {
        let row = args.get::<i64>(0)?;
        if args.get::<i64>(1)? != row {
            return Err(Error::ModuleError(
                "A row's number can't be changed.".into(),
            ));
        }
        let set = given(args)?;
        self.staged(|s| s.update(row, set))
    }
}

/// How the rows of a query are found. SQLite checks each one again, so more may be found than it
/// wants, and never fewer.
#[derive(Clone, Copy, PartialEq)]
enum By {
    All,
    Id,
    Folder,
    Path,
    Like,
    Glob,
}

impl By {
    const EACH: [By; 6] = [By::All, By::Id, By::Folder, By::Path, By::Like, By::Glob];

    /// For a condition on column `column` of `columns`; -1 is the rowid, which is the id.
    fn of(columns: &[(&str, &str)], column: c_int, op: IndexConstraintOp) -> Option<By> {
        use IndexConstraintOp::*;
        let name = match usize::try_from(column) {
            Ok(i) => columns.get(i)?.0,
            Err(_) => "id",
        };
        Some(match (name, op) {
            ("id", SQLITE_INDEX_CONSTRAINT_EQ) => By::Id,
            ("path" | "folder", SQLITE_INDEX_CONSTRAINT_EQ) => By::Folder,
            ("full_path" | "Filename", SQLITE_INDEX_CONSTRAINT_EQ) => By::Path,
            // The folder is the start of the full path: what it starts with, the full path does.
            ("path" | "folder" | "full_path" | "Filename", SQLITE_INDEX_CONSTRAINT_LIKE) => {
                By::Like
            }
            ("path" | "folder" | "full_path" | "Filename", SQLITE_INDEX_CONSTRAINT_GLOB) => {
                By::Glob
            }
            _ => return None,
        })
    }
}

enum Rows {
    All(std::ops::Range<u32>),
    Found(std::vec::IntoIter<u32>),
}

impl Iterator for Rows {
    type Item = u32;

    fn next(&mut self) -> Option<u32> {
        match self {
            Rows::All(r) => r.next(),
            Rows::Found(r) => r.next(),
        }
    }
}

#[repr(C)]
struct FilesCursor<'vtab> {
    /// Base class. Must be first
    base: ffi::sqlite3_vtab_cursor,
    index: Arc<Index>,
    reader: RefCell<Reader>,
    /// Those after the row.
    rows: Rows,
    row: Option<(u32, Entry)>,
    /// The row's path, once a column needed it.
    path: OnceCell<String>,
    phantom: PhantomData<&'vtab Files>,
}

impl FilesCursor<'_> {
    fn path(&self, e: &Entry) -> Result<&str> {
        if let Some(p) = self.path.get() {
            return Ok(p);
        }
        let p = self
            .index
            .path(&mut self.reader.borrow_mut(), e)
            .map_err(Error::ModuleError)?;
        Ok(self.path.get_or_init(|| p))
    }

    fn find(&mut self, by: By, v: Value) -> Result<Rows> {
        let count = self.index.len() as u32;
        let all = Rows::All(0..count);
        // Nothing equals NULL, nor is like it.
        if v == Value::Null {
            return Ok(Rows::All(0..0));
        }
        let (path, find) = match (by, &v) {
            (By::Id, Value::Integer(i)) => {
                return Ok(match u32::try_from(*i) {
                    Ok(i) if i < count => Rows::All(i..i + 1),
                    _ => Rows::All(0..0),
                });
            }
            (By::Folder, Value::Text(s)) => (s.as_str(), Find::In),
            (By::Path, Value::Text(s)) => (s.as_str(), Find::At),
            // Up to the first wildcard.
            (By::Like, Value::Text(s)) => (
                s.split(['%', '_']).next().unwrap_or_default(),
                Find::Start { nocase: true },
            ),
            (By::Glob, Value::Text(s)) => (
                s.split(['*', '?', '[']).next().unwrap_or_default(),
                Find::Start { nocase: false },
            ),
            _ => return Ok(all),
        };
        if path.is_empty() {
            return Ok(all);
        }
        let found = self
            .index
            .find(self.reader.get_mut(), path, find)
            .map_err(Error::ModuleError)?;
        Ok(found.map_or(all, |f| Rows::Found(f.into_iter())))
    }
}

// SAFETY: `repr(C)` with the `sqlite3_vtab_cursor` first, as the trait asks.
unsafe impl VTabCursor for FilesCursor<'_> {
    fn filter(&mut self, idx_num: c_int, _: Option<&str>, args: &Filters<'_>) -> Result<()> {
        let by = By::EACH
            .into_iter()
            .find(|b| *b as c_int == idx_num)
            .unwrap_or(By::All);
        self.rows = if by == By::All {
            Rows::All(0..self.index.len() as u32)
        } else {
            self.find(by, args.get(0)?)?
        };
        self.next()
    }

    /// Moves on to an entry that wasn't removed.
    fn next(&mut self) -> Result<()> {
        self.path = OnceCell::new();
        self.row = None;
        for i in self.rows.by_ref() {
            let got = self
                .index
                .get(self.reader.get_mut(), i)
                .map_err(Error::ModuleError)?;
            if let Some(e) = got {
                self.row = Some((i, e));
                break;
            }
        }
        Ok(())
    }

    fn eof(&self) -> bool {
        self.row.is_none()
    }

    fn column(&self, ctx: &mut Context, i: c_int) -> Result<()> {
        match &self.row {
            None => ctx.set_result(Null),
            Some((_, e)) if self.index.is_list() && i == 0 => ctx.set_result(self.path(e)?),
            Some((_, e)) if self.index.is_list() => ctx.set_result(listed(e, i)),
            Some((at, e)) => self.file(ctx, *at, e, i),
        }
    }

    fn rowid(&self) -> Result<i64> {
        Ok(self.row.as_ref().map_or(0, |(i, _)| i64::from(*i)))
    }
}

/// Column `i` of `LISTED` for a list's entry, but for its path.
pub fn listed(e: &Entry, i: c_int) -> Value {
    match i {
        1 => i64::try_from(e.size).ok().into(),
        2 => known(e.mtime).into(),
        3 => known(e.ctime).into(),
        4 => (e.flags & index::NO_ATTRIBUTES == 0)
            .then_some(i64::from(e.attrib))
            .into(),
        _ => Value::Null,
    }
}

impl FilesCursor<'_> {
    /// Column `i` of `FILES` for `e`, entry number `at`.
    fn file(&self, ctx: &mut Context, at: u32, e: &Entry, i: c_int) -> Result<()> {
        let has = |flag: u8| e.flags & flag != 0;
        match i {
            0 => ctx.set_result(at),
            1 | 14 => ctx.set_result(folder(self.path(e)?)),
            2 => {
                let name = self.index.name(&mut self.reader.borrow_mut(), at, e);
                ctx.set_result(name.map_err(Error::ModuleError)?)
            }
            3 => ctx.set_result(self.index.extension(e)),
            4 => ctx.set_result(if has(index::LINK) {
                "link"
            } else if has(index::DIR) {
                "folder"
            } else {
                "file"
            }),
            5 => ctx.set_result(i64::try_from(e.size).ok()),
            6 => ctx.set_result(known(e.mtime)),
            7 => ctx.set_result(known(e.ctime)),
            8 => ctx.set_result(has(index::HIDDEN)),
            9 => ctx.set_result(self.index.archive(at, e, self.path(e)?)),
            10 => ctx.set_result(e.attrib),
            11 => ctx.set_result(has(index::CONTENT)),
            12 => ctx.set_result(e.generation),
            13 => ctx.set_result(self.path(e)?),
            _ => ctx.set_result(Null),
        }
    }
}

/// A file's time, unless it's 0: fsd writes that for one it doesn't know.
pub fn known(secs: i64) -> Option<String> {
    (secs != 0).then(|| utc(secs)).flatten()
}

/// Unix seconds as SQLite's `datetime` writes them, which its date functions read back. None
/// outside the years 0 to 9999, which they don't read.
pub fn utc(secs: i64) -> Option<String> {
    let (days, s) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    if !(-719_528..=2_932_896).contains(&days) {
        return None;
    }
    // Howard Hinnant's civil_from_days: years start in March, in eras of 400 years.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    Some(format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}",
        s / 3600,
        s / 60 % 60,
        s % 60
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_written_as_sqlite_does() {
        let c = Connection::open_in_memory().unwrap();
        for s in [
            0,
            -1,
            951_782_400,
            1_765_856_793,
            4_107_542_399,
            -62_167_219_200,
            253_402_300_799,
        ] {
            let theirs: String = c
                .query_row("SELECT datetime(?1, 'unixepoch')", [s], |r| r.get(0))
                .unwrap();
            assert_eq!(utc(s), Some(theirs));
        }
        assert_eq!(utc(253_402_300_800), None);
        assert_eq!(utc(i64::MIN), None);
    }
}
