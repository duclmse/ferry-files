//! CSV, TSV and other delimited text as SQLite's virtual table, named after the file: each query
//! reads the file from its start, a line at a time, so a file of any size is never held whole.
//! The file is never changed.
//!
//! Its first lines say the rest: the separator (`ferry_logic::office::separator`), whether the
//! first record names the columns (none of its fields is a number), how many columns there are,
//! and each column's type, INTEGER or REAL when every value of it read is one (and none starts
//! with a 0, as a code does), else TEXT. An empty field is NULL; a record with more fields than
//! that has the rest left out.

use crate::db::fsid::table::create;
use ferry_core::db::Result as DbResult;
use ferry_core::preview::office::{LineChars, Records, separator};
use rusqlite::types::Null;
use rusqlite::vtab::{
    Context, CreateVTab, Filters, IndexInfo, VTab, VTabConnection, VTabCursor, VTabKind,
};
use rusqlite::{Error, Result, ffi};
use std::borrow::Cow;
use std::ffi::{CStr, c_int};
use std::fs::File;
use std::io::{BufReader, Read};
use std::marker::PhantomData;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Records read to guess the header, the columns and their types.
const SAMPLE: usize = 1000;
/// Bytes read to guess the separator.
const START: u64 = 64 * 1024;
const COLUMNS_MAX: usize = 2000;

type Reader = Records<LineChars<BufReader<File>>>;

/// A file of delimited text, and what its first lines said of it.
pub struct Delimited {
    path: PathBuf,
    sep: char,
    header: bool,
    /// The table's name: the file's, without its extension.
    pub table: String,
    /// Names and types.
    pub columns: Vec<(String, String)>,
}

/// What a column's values read so far could all be.
#[derive(Clone, Copy, PartialEq, PartialOrd)]
enum Ty {
    Integer,
    Real,
    Text,
}

impl Ty {
    fn of(field: &str) -> Option<Ty> {
        let t = field.trim();
        if t.is_empty() {
            return None;
        }
        let digits = t.strip_prefix(['-', '+']).unwrap_or(t);
        // 007 is a code, and as a number would lose its zeros.
        let code = digits.len() > 1 && digits.starts_with('0') && !digits.starts_with("0.");
        Some(if code {
            Ty::Text
        } else if t.parse::<i64>().is_ok() {
            Ty::Integer
        } else if number(t) {
            Ty::Real
        } else {
            Ty::Text
        })
    }

    fn name(self) -> &'static str {
        match self {
            Ty::Integer => "INTEGER",
            Ty::Real => "REAL",
            Ty::Text => "TEXT",
        }
    }
}

/// Whether `t` is a number as SQL writes one: no thousands separator, no `inf` or `NaN`.
fn number(t: &str) -> bool {
    t.chars().any(|c| c.is_ascii_digit())
        && t.chars().all(|c| c.is_ascii_digit() || "+-.eE".contains(c))
        && t.parse::<f64>().is_ok()
}

fn reader(path: &Path, sep: char) -> std::io::Result<Reader> {
    let file = File::open(path)?;
    Ok(Records::of(LineChars::new(BufReader::new(file)), sep))
}

fn failed(path: &Path, e: &std::io::Error) -> String {
    format!(
        "Couldn't read {}: {e}",
        ferry_core::platform::shown_native(path)
    )
}

impl Delimited {
    pub fn open(path: &Path) -> DbResult<Delimited> {
        let ext = path
            .extension()
            .and_then(|x| x.to_str())
            .unwrap_or_default()
            .to_lowercase();
        let mut start = vec![];
        File::open(path)
            .and_then(|f| f.take(START).read_to_end(&mut start))
            .map_err(|e| failed(path, &e))?;
        let sep = separator(&ext, &String::from_utf8_lossy(&start));
        let mut records = reader(path, sep).map_err(|e| failed(path, &e))?;
        let sample: Vec<Vec<String>> = records.by_ref().take(SAMPLE).collect();
        if let Some(e) = &records.source().failed {
            return Err(failed(path, e));
        }
        let first = sample.first().cloned().unwrap_or_default();
        let header = !first.is_empty()
            && first
                .iter()
                .all(|f| !matches!(Ty::of(f), Some(Ty::Integer | Ty::Real)))
            && first.iter().any(|f| !f.trim().is_empty());
        let rows = &sample[usize::from(header && !sample.is_empty())..];
        let n = rows
            .iter()
            .chain(std::iter::once(&first))
            .map(Vec::len)
            .max()
            .unwrap_or(0)
            .clamp(1, COLUMNS_MAX);
        let mut names: Vec<String> = vec![];
        for i in 0..n {
            let given = first.get(i).map(|f| f.trim()).filter(|_| header);
            let base = match given {
                Some(g) if !g.is_empty() => g.to_string(),
                _ => format!("column{}", i + 1),
            };
            // SQLite would refuse two columns of one name.
            let mut name = base.clone();
            let mut k = 2;
            while names.iter().any(|x| x.eq_ignore_ascii_case(&name)) {
                name = format!("{base}_{k}");
                k += 1;
            }
            names.push(name);
        }
        let columns = names
            .into_iter()
            .enumerate()
            .map(|(i, name)| {
                let ty = rows
                    .iter()
                    .filter_map(|r| r.get(i).and_then(|f| Ty::of(f)))
                    .fold(None, |a: Option<Ty>, t| {
                        Some(a.map_or(t, |a| if a > t { a } else { t }))
                    });
                (name, ty.unwrap_or(Ty::Text).name().to_string())
            })
            .collect();
        Ok(Delimited {
            path: path.to_path_buf(),
            sep,
            header,
            table: table_name(path),
            columns,
        })
    }
}

/// The file's name without its extension, as a name SQL takes without quotes.
fn table_name(path: &Path) -> String {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    let mut name: String = stem
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    let name_trimmed = name.trim_matches('_');
    if name_trimmed.is_empty() {
        return "data".into();
    }
    name = name_trimmed.to_string();
    if name.starts_with(|c: char| c.is_ascii_digit()) {
        name.insert(0, 't');
    }
    name
}

#[repr(C)]
pub struct DelimitedTable {
    /// Base class. Must be first
    base: ffi::sqlite3_vtab,
    file: Arc<Delimited>,
}

// SAFETY: `repr(C)` with the `sqlite3_vtab` first, as the trait asks.
unsafe impl<'vtab> VTab<'vtab> for DelimitedTable {
    type Aux = Arc<Delimited>;
    type Cursor = DelimitedCursor<'vtab>;

    fn connect(
        _db: &mut VTabConnection,
        aux: Option<&Arc<Delimited>>,
        _module: &[u8],
        _database: &[u8],
        _table: &[u8],
        _args: &[&[u8]],
    ) -> Result<(Cow<'static, CStr>, Self)> {
        let file = aux
            .cloned()
            .ok_or_else(|| Error::ModuleError("no file".into()))?;
        let sql = std::ffi::CString::new(create("x", &file.columns))?;
        Ok((
            Cow::Owned(sql),
            DelimitedTable {
                base: ffi::sqlite3_vtab::default(),
                file,
            },
        ))
    }

    /// Every query reads the whole file.
    fn best_index(&self, info: &mut IndexInfo) -> Result<bool> {
        let bytes = std::fs::metadata(&self.file.path).map_or(1 << 20, |m| m.len());
        let rows = (bytes / 50).max(1);
        info.set_estimated_cost(rows as f64);
        info.set_estimated_rows(rows as i64);
        Ok(true)
    }

    fn open(&'vtab mut self) -> Result<DelimitedCursor<'vtab>> {
        Ok(DelimitedCursor {
            base: ffi::sqlite3_vtab_cursor::default(),
            file: self.file.clone(),
            types: self
                .file
                .columns
                .iter()
                .map(|(_, t)| match t.as_str() {
                    "INTEGER" => Ty::Integer,
                    "REAL" => Ty::Real,
                    _ => Ty::Text,
                })
                .collect(),
            records: None,
            row: None,
            n: 0,
            phantom: PhantomData,
        })
    }
}

impl CreateVTab<'_> for DelimitedTable {
    const KIND: VTabKind = VTabKind::Default;
}

#[repr(C)]
pub struct DelimitedCursor<'vtab> {
    /// Base class. Must be first
    base: ffi::sqlite3_vtab_cursor,
    file: Arc<Delimited>,
    types: Vec<Ty>,
    records: Option<Reader>,
    row: Option<Vec<String>>,
    /// The record's number, from 1 at the first after the header.
    n: i64,
    phantom: PhantomData<&'vtab DelimitedTable>,
}

// SAFETY: `repr(C)` with the `sqlite3_vtab_cursor` first, as the trait asks.
unsafe impl VTabCursor for DelimitedCursor<'_> {
    fn filter(&mut self, _: c_int, _: Option<&str>, _: &Filters<'_>) -> Result<()> {
        let mut records = reader(&self.file.path, self.file.sep)
            .map_err(|e| Error::ModuleError(failed(&self.file.path, &e)))?;
        if self.file.header {
            records.next();
        }
        self.records = Some(records);
        self.n = 0;
        self.next()
    }

    fn next(&mut self) -> Result<()> {
        let Some(records) = &mut self.records else {
            self.row = None;
            return Ok(());
        };
        self.row = records.next();
        if let Some(e) = &records.source().failed {
            return Err(Error::ModuleError(failed(&self.file.path, e)));
        }
        self.n += 1;
        Ok(())
    }

    fn eof(&self) -> bool {
        self.row.is_none()
    }

    fn column(&self, ctx: &mut Context, i: c_int) -> Result<()> {
        let i = usize::try_from(i).unwrap_or(usize::MAX);
        let Some(field) = self.row.as_ref().and_then(|r| r.get(i)) else {
            return ctx.set_result(Null);
        };
        let t = field.trim();
        if t.is_empty() {
            return ctx.set_result(Null);
        }
        // A value that isn't of its column's type stays text, as SQLite keeps one.
        let ty = self.types.get(i).copied().unwrap_or(Ty::Text);
        if ty == Ty::Integer
            && let Ok(v) = t.parse::<i64>()
        {
            return ctx.set_result(v);
        }
        if ty != Ty::Text
            && number(t)
            && let Ok(v) = t.parse::<f64>()
        {
            return ctx.set_result(v);
        }
        ctx.set_result(field)
    }

    fn rowid(&self) -> Result<i64> {
        Ok(self.n)
    }
}
