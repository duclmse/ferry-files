//! The file as an SQLite virtual table, and the connections that read it.
//!
//! A column is read when SQLite asks for a value of it, so a query reads the columns it names,
//! and those only where its other conditions hold. A row group whose least and greatest values
//! can't meet a condition is passed over whole.

use crate::file::{ParquetFile, Reading};
use crate::value;
use arrow_array::Array;
use ferry_db_protocol::export::{Dialect, quote_name};
use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use rusqlite::types::{Null, ToSqlOutput, ValueRef};
use rusqlite::vtab::{
    Context, CreateVTab, Filters, IndexConstraintOp, IndexInfo, Module, VTab, VTabConnection,
    VTabCursor, VTabKind,
};
use rusqlite::{Connection, Error, Result, ffi};
use std::borrow::Cow;
use std::cell::RefCell;
use std::cmp::Ordering;
use std::ffi::{CStr, CString, c_int};
use std::marker::PhantomData;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

/// The tables about the file, and their columns.
pub const ABOUT: [(&str, &[(&str, &str)]); 3] = [
    (
        "parquet_columns",
        &[
            ("name", "TEXT"),
            ("type", "TEXT"),
            ("logical_type", "TEXT"),
            ("compression", "TEXT"),
            ("encodings", "TEXT"),
            ("values_stored", "INTEGER"),
            ("compressed_bytes", "INTEGER"),
            ("bytes", "INTEGER"),
        ],
    ),
    (
        "parquet_row_groups",
        &[
            ("row_group", "INTEGER"),
            ("first_row", "INTEGER"),
            ("row_count", "INTEGER"),
            ("compressed_bytes", "INTEGER"),
            ("bytes", "INTEGER"),
        ],
    ),
    ("parquet_metadata", &[("key", "TEXT"), ("value", "TEXT")]),
];

pub fn quote(name: &str) -> String {
    quote_name(name, Dialect::Sqlite)
}

pub fn create<'a>(name: &str, columns: impl Iterator<Item = (&'a str, &'a str)>) -> String {
    let columns: Vec<String> = columns.map(|(n, t)| format!("{} {t}", quote(n))).collect();
    format!("CREATE TABLE {}({})", quote(name), columns.join(", "))
}

/// A connection of its own to the file, for a query that is `sql`, which can only read. `stop`
/// ends a long read.
pub fn connect(file: &Arc<ParquetFile>, stop: &Arc<AtomicBool>, sql: &str) -> Result<Connection> {
    const MODULE: Module<Rows> = Module::read_only_module();
    let mut c = Connection::open_in_memory()?;
    let aux = Aux {
        file: file.clone(),
        stop: stop.clone(),
    };
    c.create_module(c"parquet", &MODULE, Some(aux))?;
    c.execute_batch(&format!(
        "CREATE VIRTUAL TABLE {} USING parquet;",
        quote(&file.table)
    ))?;
    // A file can have thousands of columns and row groups: only a query that names these has them.
    if sql.to_ascii_lowercase().contains("parquet_") {
        about(&mut c, file)?;
    }
    c.authorizer(Some(may))?;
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

fn about(c: &mut Connection, file: &ParquetFile) -> Result<()> {
    let t = c.transaction()?;
    for (name, columns) in ABOUT {
        t.execute_batch(&create(name, columns.iter().copied()))?;
    }
    let meta = file.meta();
    let descr = meta.file_metadata().schema_descr();
    {
        let mut add = t.prepare("INSERT INTO parquet_columns VALUES (?, ?, ?, ?, ?, ?, ?, ?)")?;
        for l in 0..descr.num_columns() {
            let d = descr.column(l);
            let (mut codecs, mut encodings) = (vec![], vec![]);
            let (mut values, mut packed, mut bytes) = (0i64, 0i64, 0i64);
            for g in meta.row_groups() {
                let c = g.column(l);
                // "SNAPPY", and a level where there is one: "ZSTD(ZstdLevel(1))" says no more.
                let codec = c.compression().to_string();
                let codec = codec.split('(').next().unwrap_or_default().to_string();
                if !codecs.contains(&codec) {
                    codecs.push(codec);
                }
                for e in c.encodings() {
                    let e = e.to_string();
                    if !encodings.contains(&e) {
                        encodings.push(e);
                    }
                }
                values = values.saturating_add(c.num_values());
                packed = packed.saturating_add(c.compressed_size());
                bytes = bytes.saturating_add(c.uncompressed_size());
            }
            let logical = match d.logical_type_ref() {
                Some(t) => Some(format!("{t:?}")),
                None => Some(d.converted_type().to_string()).filter(|t| t != "NONE"),
            };
            add.execute((
                d.path().string(),
                d.physical_type().to_string(),
                logical,
                codecs.join(", "),
                encodings.join(", "),
                values,
                packed,
                bytes,
            ))?;
        }
        let mut add = t.prepare("INSERT INTO parquet_row_groups VALUES (?, ?, ?, ?, ?)")?;
        for (i, g) in meta.row_groups().iter().enumerate() {
            add.execute((
                i as i64,
                file.starts[i] as i64 + 1,
                g.num_rows(),
                g.compressed_size(),
                g.total_byte_size(),
            ))?;
        }
        let m = meta.file_metadata();
        let mut add = t.prepare("INSERT INTO parquet_metadata VALUES (?, ?)")?;
        add.execute(("created_by", m.created_by()))?;
        add.execute(("format_version", m.version().to_string()))?;
        add.execute(("rows", file.rows().to_string()))?;
        add.execute(("row_groups", meta.num_row_groups().to_string()))?;
        if file.left_out > 0 {
            add.execute(("columns_not_shown", file.left_out.to_string()))?;
        }
        for kv in m.key_value_metadata().into_iter().flatten() {
            add.execute((&kv.key, &kv.value))?;
        }
    }
    t.commit()
}

#[derive(Clone)]
struct Aux {
    file: Arc<ParquetFile>,
    stop: Arc<AtomicBool>,
}

#[repr(C)]
struct Rows {
    /// Base class. Must be first
    base: ffi::sqlite3_vtab,
    aux: Aux,
}

/// The condition's letter in the plan `best_index` hands `filter`.
fn letter(op: IndexConstraintOp) -> Option<char> {
    Some(match op {
        IndexConstraintOp::SQLITE_INDEX_CONSTRAINT_EQ => '=',
        IndexConstraintOp::SQLITE_INDEX_CONSTRAINT_GT => '>',
        IndexConstraintOp::SQLITE_INDEX_CONSTRAINT_GE => 'g',
        IndexConstraintOp::SQLITE_INDEX_CONSTRAINT_LT => '<',
        IndexConstraintOp::SQLITE_INDEX_CONSTRAINT_LE => 'l',
        _ => return None,
    })
}

// SAFETY: `repr(C)` with the `sqlite3_vtab` first, as the trait asks.
unsafe impl<'vtab> VTab<'vtab> for Rows {
    type Aux = Aux;
    type Cursor = Cursor<'vtab>;

    fn connect(
        _db: &mut VTabConnection,
        aux: Option<&Aux>,
        _module: &[u8],
        _database: &[u8],
        _table: &[u8],
        _args: &[&[u8]],
    ) -> Result<(Cow<'static, CStr>, Self)> {
        let aux = aux
            .cloned()
            .ok_or_else(|| Error::ModuleError("no file".into()))?;
        let columns = aux.file.columns.iter();
        let sql = create("x", columns.map(|c| (c.name.as_str(), c.affinity)));
        Ok((
            Cow::Owned(CString::new(sql)?),
            Rows {
                base: ffi::sqlite3_vtab::default(),
                aux,
            },
        ))
    }

    /// Takes the conditions that may rule row groups out. SQLite checks each row all the same.
    fn best_index(&self, info: &mut IndexInfo) -> Result<bool> {
        let rows = self.aux.file.rows().max(1) as f64;
        let mut plan = String::new();
        let mut taken = vec![];
        let mut left = rows;
        for (i, c) in info.constraints().enumerate() {
            let Some(op) = letter(c.operator()).filter(|_| c.is_usable()) else {
                continue;
            };
            let column = c.column();
            // Bounds are in the bytes' order, so not for COLLATE NOCASE.
            if column >= 0 && info.collation(i)? != "BINARY" {
                continue;
            }
            plan += &format!("{op}{column} ");
            taken.push(i);
            left = if column < 0 && op == '=' {
                1.
            } else {
                (left / 4.).max(1.)
            };
        }
        for (n, i) in taken.into_iter().enumerate() {
            info.constraint_usage(i).set_argv_index(n as c_int + 1);
        }
        let by_number = {
            let mut o = info.order_bys();
            o.next()
                .is_some_and(|o| o.column() < 0 && !o.is_order_by_desc())
                && o.next().is_none()
        };
        info.set_order_by_consumed(by_number);
        info.set_idx_str(&plan);
        info.set_estimated_cost(left);
        info.set_estimated_rows(left as i64);
        Ok(true)
    }

    fn open(&'vtab mut self) -> Result<Cursor<'vtab>> {
        let n = self.aux.file.columns.len();
        Ok(Cursor {
            base: ffi::sqlite3_vtab_cursor::default(),
            aux: self.aux.clone(),
            parts: vec![],
            part: 0,
            row: 0,
            columns: RefCell::new((0..n).map(|_| Reading::default()).collect()),
            phantom: PhantomData,
        })
    }
}

impl CreateVTab<'_> for Rows {
    const KIND: VTabKind = VTabKind::Default;
}

/// Some rows of a row group: from the first to before the second, counted in it.
struct Part {
    group: usize,
    rows: (u64, u64),
}

#[repr(C)]
struct Cursor<'vtab> {
    /// Base class. Must be first
    base: ffi::sqlite3_vtab_cursor,
    aux: Aux,
    parts: Vec<Part>,
    /// Which part it's in, and the row of its row group.
    part: usize,
    row: u64,
    columns: RefCell<Vec<Reading>>,
    phantom: PhantomData<&'vtab Rows>,
}

fn of<'a>(v: &'a ToSqlOutput<'a>) -> ValueRef<'a> {
    match v {
        ToSqlOutput::Borrowed(v) => *v,
        ToSqlOutput::Owned(v) => v.into(),
        _ => ValueRef::Null,
    }
}

/// How `a` compares with `b`, when both are of a kind that says it for sure.
fn compare(a: ValueRef<'_>, b: ValueRef<'_>) -> Option<Ordering> {
    /// Past it a double skips whole numbers.
    const WHOLE: u64 = 1 << 53;
    let real = |i: i64| (i.unsigned_abs() < WHOLE).then_some(i as f64);
    match (a, b) {
        (ValueRef::Integer(a), ValueRef::Integer(b)) => Some(a.cmp(&b)),
        (ValueRef::Real(a), ValueRef::Real(b)) => a.partial_cmp(&b),
        (ValueRef::Integer(a), ValueRef::Real(b)) => real(a)?.partial_cmp(&b),
        (ValueRef::Real(a), ValueRef::Integer(b)) => a.partial_cmp(&real(b)?),
        (ValueRef::Text(a), ValueRef::Text(b)) => Some(a.cmp(b)),
        _ => None,
    }
}

impl Cursor<'_> {
    /// Whether row group `g` may have a row whose column `c` is `op` `v`.
    fn may_have(&self, g: usize, c: usize, op: char, v: ValueRef<'_>) -> bool {
        use arrow_schema::DataType as T;
        let file = &self.aux.file;
        let Some(b) = file.bounds(c) else {
            return true;
        };
        let how = file.columns[c].how;
        let (low, high) = (value::value(&b.0, g, how), value::value(&b.1, g, how));
        let (low, high) = (of(&low), of(&high));
        let dated = matches!(
            b.0.data_type(),
            T::Date32 | T::Timestamp(..) | T::Time32(_) | T::Time64(_)
        );
        // A year past 9999, or before 0, isn't in its place as text.
        let plain = |v: ValueRef<'_>| matches!(v, ValueRef::Text([b'0'..=b'9', ..]));
        if dated && !(plain(low) && plain(high)) {
            return true;
        }
        // NaN is in no bounds, and as text it's more than any number, as SQLite has it. So is a
        // number with too many digits for one.
        let more = matches!(b.0.data_type(), T::Float16 | T::Float32 | T::Float64)
            || file.columns[c].long_numbers;
        let below = |a, b| compare(a, b) == Some(Ordering::Less);
        let not_above = |a, b| matches!(compare(a, b), Some(Ordering::Less | Ordering::Equal));
        !match op {
            '=' => below(v, low) || below(high, v),
            '>' => !more && not_above(high, v),
            'g' => !more && below(high, v),
            '<' => not_above(v, low),
            'l' => below(v, low),
            _ => false,
        }
    }

    /// Past the parts that are over.
    fn settle(&mut self) {
        while let Some(p) = self.parts.get(self.part) {
            if self.row < p.rows.1 {
                return;
            }
            self.part += 1;
            if let Some(p) = self.parts.get(self.part) {
                self.row = p.rows.0;
            }
        }
    }
}

// SAFETY: `repr(C)` with the `sqlite3_vtab_cursor` first, as the trait asks.
unsafe impl VTabCursor for Cursor<'_> {
    fn filter(&mut self, _: c_int, plan: Option<&str>, args: &Filters<'_>) -> Result<()> {
        let file = self.aux.file.clone();
        // The rows asked for by number, from 1: from the first to before the second.
        let (mut from, mut to) = (0u64, file.rows());
        let mut bounds = vec![];
        for (part, v) in plan.unwrap_or_default().split_whitespace().zip(args.iter()) {
            let mut p = part.chars();
            let (Some(op), Ok(c)) = (p.next(), p.as_str().parse::<i32>()) else {
                continue;
            };
            if let Ok(c) = usize::try_from(c) {
                bounds.push((op, c, v));
                continue;
            }
            let ValueRef::Integer(n) = v else {
                continue;
            };
            let at = |n: i64| u64::try_from(n).unwrap_or(0);
            let before = at(n.saturating_sub(1));
            match op {
                '=' if n < 1 => to = 0,
                '=' => (from, to) = (from.max(before), to.min(at(n))),
                '>' => from = from.max(at(n)),
                'g' => from = from.max(before),
                '<' => to = to.min(before),
                'l' => to = to.min(at(n)),
                _ => {}
            }
        }
        self.parts = (0..file.starts.len() - 1)
            .filter_map(|g| {
                let (start, end) = (file.starts[g], file.starts[g + 1]);
                let (a, b) = (from.max(start), to.min(end));
                (a < b).then(|| Part {
                    group: g,
                    rows: (a - start, b - start),
                })
            })
            .collect();
        let mut parts = std::mem::take(&mut self.parts);
        parts.retain(|p| {
            bounds
                .iter()
                .all(|(op, c, v)| self.may_have(p.group, *c, *op, *v))
        });
        self.parts = parts;
        self.part = 0;
        self.row = self.parts.first().map_or(0, |p| p.rows.0);
        self.settle();
        Ok(())
    }

    fn next(&mut self) -> Result<()> {
        self.row += 1;
        self.settle();
        Ok(())
    }

    fn eof(&self) -> bool {
        self.part >= self.parts.len()
    }

    fn column(&self, ctx: &mut Context, i: c_int) -> Result<()> {
        let mut columns = self.columns.borrow_mut();
        let file = &self.aux.file;
        let c = usize::try_from(i).unwrap_or(usize::MAX);
        let (Some(reading), Some(p)) = (columns.get_mut(c), self.parts.get(self.part)) else {
            return ctx.set_result(Null);
        };
        let (values, at) = reading
            .at(file, (c, p.group, self.row), &self.aux.stop)
            .map_err(Error::ModuleError)?;
        ctx.set_result(value::value(values, at, file.columns[c].how))
    }

    fn rowid(&self) -> Result<i64> {
        let g = self.parts.get(self.part).map_or(0, |p| p.group);
        Ok((self.aux.file.starts[g] + self.row) as i64 + 1)
    }
}
