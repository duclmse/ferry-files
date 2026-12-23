//! The running fsd's own index as SQLite's virtual table `files`: nothing is copied, each query
//! asks fsd for its rows a page at a time (IPC's `Rows`), with the conditions fsd can check
//! passed on as an fsd search (`fsd::rows::query`). SQLite checks every row again, so fsd may
//! send more than a query wants, never fewer.

use crate::db::fsid::index::folder;
use crate::db::fsid::table::{FILES, create, known};
use ferry_core::fsd::rows::{self, Cond, Row, Rows};
use rusqlite::types::{Null, Value};
use rusqlite::vtab::{
    Context, CreateVTab, Filters, IndexConstraintOp, IndexInfo, VTab, VTabConnection, VTabCursor,
    VTabKind,
};
use rusqlite::{Error, Result, ffi};
use std::borrow::Cow;
use std::collections::VecDeque;
use std::ffi::{CStr, c_int};
use std::marker::PhantomData;

/// Rows asked of fsd at a time.
const PAGE: u32 = 4_000;

/// About how many entries fsd's index holds, for SQLite's plans.
const GUESS: f64 = 2_000_000.;

#[repr(C)]
pub struct LiveFiles {
    /// Base class. Must be first
    base: ffi::sqlite3_vtab,
}

// SAFETY: `repr(C)` with the `sqlite3_vtab` first, as the trait asks.
unsafe impl<'vtab> VTab<'vtab> for LiveFiles {
    type Aux = ();
    type Cursor = LiveCursor<'vtab>;

    fn connect(
        _db: &mut VTabConnection,
        _aux: Option<&()>,
        _module: &[u8],
        _database: &[u8],
        _table: &[u8],
        _args: &[&[u8]],
    ) -> Result<(Cow<'static, CStr>, Self)> {
        let sql = std::ffi::CString::new(create("x", &FILES))?;
        Ok((
            Cow::Owned(sql),
            LiveFiles {
                base: ffi::sqlite3_vtab::default(),
            },
        ))
    }

    /// Passes on every condition fsd can check; the plan with more of them, and with a folder
    /// or path among them, costs less.
    fn best_index(&self, info: &mut IndexInfo) -> Result<bool> {
        let mut kinds = Vec::new();
        let mut used = Vec::new();
        let mut rows = GUESS;
        for (i, c) in info.constraints().enumerate() {
            if !c.is_usable() {
                continue;
            }
            let Some(kind) = Pushed::of(c.column(), c.operator()) else {
                continue;
            };
            // fsd compares names and paths in their case, or in any case; NOCASE could
            // want a row in another case fsd leaves out.
            if kind.text() && info.collation(i)? != "BINARY" {
                continue;
            }
            rows /= match kind {
                Pushed::Folder => 40_000.,
                Pushed::Path => GUESS,
                Pushed::Name => 1_000.,
                Pushed::Like | Pushed::Glob => 20.,
                Pushed::Extension => 50.,
                Pushed::Kind => 2.,
                Pushed::Size(_) => 3.,
            };
            kinds.push(kind.code());
            used.push(i);
        }
        for (n, i) in used.into_iter().enumerate() {
            info.constraint_usage(i).set_argv_index(n as c_int + 1);
        }
        info.set_idx_str(&kinds.join(","));
        let rows = rows.max(1.);
        // Each row crosses from fsd: dearer than reading a table in memory.
        info.set_estimated_cost(rows * 4.);
        info.set_estimated_rows(rows as i64);
        Ok(true)
    }

    fn open(&'vtab mut self) -> Result<LiveCursor<'vtab>> {
        Ok(LiveCursor {
            base: ffi::sqlite3_vtab_cursor::default(),
            fsd: None,
            query: String::new(),
            next: None,
            rows: VecDeque::new(),
            row: None,
            n: 0,
            phantom: PhantomData,
        })
    }
}

impl<'vtab> CreateVTab<'vtab> for LiveFiles {
    const KIND: VTabKind = VTabKind::Default;
}

/// A condition passed on to fsd.
#[derive(Clone, Copy)]
enum Pushed {
    Folder,
    Path,
    Name,
    Like,
    Glob,
    Extension,
    Kind,
    Size(&'static str),
}

impl Pushed {
    const EACH: [Pushed; 12] = [
        Pushed::Folder,
        Pushed::Path,
        Pushed::Name,
        Pushed::Like,
        Pushed::Glob,
        Pushed::Extension,
        Pushed::Kind,
        Pushed::Size("<"),
        Pushed::Size("<="),
        Pushed::Size("="),
        Pushed::Size(">="),
        Pushed::Size(">"),
    ];

    fn of(column: c_int, op: IndexConstraintOp) -> Option<Pushed> {
        use IndexConstraintOp::*;
        let name = FILES.get(usize::try_from(column).ok()?)?.0;
        Some(match (name, op) {
            ("path" | "folder", SQLITE_INDEX_CONSTRAINT_EQ) => Pushed::Folder,
            ("full_path", SQLITE_INDEX_CONSTRAINT_EQ) => Pushed::Path,
            ("name", SQLITE_INDEX_CONSTRAINT_EQ) => Pushed::Name,
            // The folder is the start of the full path: what it starts with, the full path does.
            ("path" | "folder" | "full_path", SQLITE_INDEX_CONSTRAINT_LIKE) => Pushed::Like,
            ("path" | "folder" | "full_path", SQLITE_INDEX_CONSTRAINT_GLOB) => Pushed::Glob,
            ("extension", SQLITE_INDEX_CONSTRAINT_EQ) => Pushed::Extension,
            ("kind", SQLITE_INDEX_CONSTRAINT_EQ) => Pushed::Kind,
            ("size", SQLITE_INDEX_CONSTRAINT_LT) => Pushed::Size("<"),
            ("size", SQLITE_INDEX_CONSTRAINT_LE) => Pushed::Size("<="),
            ("size", SQLITE_INDEX_CONSTRAINT_EQ) => Pushed::Size("="),
            ("size", SQLITE_INDEX_CONSTRAINT_GE) => Pushed::Size(">="),
            ("size", SQLITE_INDEX_CONSTRAINT_GT) => Pushed::Size(">"),
            _ => return None,
        })
    }

    fn text(self) -> bool {
        !matches!(self, Pushed::Size(_))
    }

    fn code(self) -> &'static str {
        match self {
            Pushed::Folder => "folder",
            Pushed::Path => "path",
            Pushed::Name => "name",
            Pushed::Like => "like",
            Pushed::Glob => "glob",
            Pushed::Extension => "extension",
            Pushed::Kind => "kind",
            Pushed::Size("<") => "size<",
            Pushed::Size("<=") => "size<=",
            Pushed::Size("=") => "size=",
            Pushed::Size(">=") => "size>=",
            Pushed::Size(_) => "size>",
        }
    }

    /// The condition for value `v`; None when `v` can't be passed on (SQLite still checks it).
    fn cond(self, v: Value) -> Option<Cond> {
        Some(match (self, v) {
            (Pushed::Size(op), Value::Integer(n)) => Cond::Size(op, n),
            (Pushed::Size(_), _) => return None,
            (k, Value::Text(s)) => match k {
                Pushed::Folder => Cond::Folder(s),
                Pushed::Path => Cond::Path(s),
                Pushed::Name => Cond::Name(s),
                Pushed::Like => Cond::Starts(s.split(['%', '_']).next()?.to_string()),
                Pushed::Glob => Cond::Starts(s.split(['*', '?', '[']).next()?.to_string()),
                Pushed::Extension => Cond::Extension(s),
                Pushed::Kind => Cond::Kind(s),
                Pushed::Size(_) => return None,
            },
            _ => return None,
        })
    }
}

#[repr(C)]
pub struct LiveCursor<'vtab> {
    /// Base class. Must be first
    base: ffi::sqlite3_vtab_cursor,
    /// Opened when first read, and kept for the cursor's next reads.
    fsd: Option<Rows>,
    query: String,
    /// Where fsd's next page starts; None after its last.
    next: Option<u32>,
    rows: VecDeque<Row>,
    row: Option<Row>,
    /// The row's number in this read.
    n: i64,
    phantom: PhantomData<&'vtab LiveFiles>,
}

impl LiveCursor<'_> {
    fn more(&mut self) -> Result<()> {
        let Some(from) = self.next else {
            return Ok(());
        };
        let fsd = match &mut self.fsd {
            Some(f) => f,
            None => self
                .fsd
                .insert(Rows::connect().map_err(Error::ModuleError)?),
        };
        let (rows, next) = fsd
            .page(&self.query, from, PAGE)
            .map_err(Error::ModuleError)?;
        self.rows.extend(rows);
        self.next = next;
        Ok(())
    }
}

// SAFETY: `repr(C)` with the `sqlite3_vtab_cursor` first, as the trait asks.
unsafe impl VTabCursor for LiveCursor<'_> {
    fn filter(&mut self, _: c_int, idx_str: Option<&str>, args: &Filters<'_>) -> Result<()> {
        let mut conds = Vec::new();
        for (i, code) in idx_str.unwrap_or_default().split(',').enumerate() {
            let Some(kind) = Pushed::EACH.into_iter().find(|k| k.code() == code) else {
                continue;
            };
            let v: Value = args.get(i)?;
            // Nothing equals NULL, nor is like it.
            if v == Value::Null {
                self.next = None;
                self.rows.clear();
                self.row = None;
                return Ok(());
            }
            conds.extend(kind.cond(v));
        }
        self.query = rows::query(&conds);
        self.next = Some(0);
        self.rows.clear();
        self.n = 0;
        self.next()
    }

    fn next(&mut self) -> Result<()> {
        while self.rows.is_empty() && self.next.is_some() {
            self.more()?;
        }
        self.row = self.rows.pop_front();
        self.n += 1;
        Ok(())
    }

    fn eof(&self) -> bool {
        self.row.is_none()
    }

    fn column(&self, ctx: &mut Context, i: c_int) -> Result<()> {
        let Some(r) = &self.row else {
            return ctx.set_result(Null);
        };
        match i {
            1 | 14 => ctx.set_result(folder(&r.path)),
            2 => ctx.set_result(&r.name),
            3 => ctx.set_result(&r.extension),
            4 => ctx.set_result(if r.link {
                "link"
            } else if r.dir {
                "folder"
            } else {
                "file"
            }),
            5 => ctx.set_result(i64::try_from(r.size).ok()),
            6 => ctx.set_result(known(r.mtime)),
            7 => ctx.set_result(known(r.ctime)),
            8 => ctx.set_result(r.attrib & fs_attrib::HIDDEN != 0),
            9 => ctx.set_result(&r.archive),
            10 => ctx.set_result(r.attrib),
            13 => ctx.set_result(&r.path),
            // The id is the entry's number in a saved index; fsd's own numbers change as it
            // reuses them, and it keeps no content flag or crawl number in its answers.
            _ => ctx.set_result(Null),
        }
    }

    fn rowid(&self) -> Result<i64> {
        Ok(self.n)
    }
}

/// fsd's attribute bits, as `fs_protocol::attrib` has them.
mod fs_attrib {
    pub const HIDDEN: u32 = 16;
}
