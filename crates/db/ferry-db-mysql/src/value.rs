//! MySQL's values as the grid shows them and as exports write them.

use ferry_db_protocol::export::Val;
use ferry_db_protocol::{Cell, Full};
use mysql::consts::{ColumnFlags, ColumnType};
use mysql::{Column, Value};
use std::collections::HashMap;

/// The character set MySQL gives binary strings, blobs and numbers.
const BINARY: u16 = 63;

/// The most the cut cells of one page may hold for `cell`, in bytes.
const KEEP_MAX: usize = 64 * 1024 * 1024;

/// A value, turned into what the grid shows.
#[derive(Clone, Debug, PartialEq)]
pub enum V {
    Null,
    Int(String),
    /// A number that may not be a whole one: floats and decimals.
    Num(String),
    Text(String),
    Bytes(Vec<u8>),
}

impl V {
    pub fn cell(&self) -> Cell {
        match self {
            V::Null => Cell::Null,
            V::Int(v) => Cell::Int { v: v.clone() },
            V::Num(v) => Cell::Float { v: v.clone() },
            V::Text(s) => Cell::text(s),
            V::Bytes(b) => Cell::bytes(b),
        }
    }

    pub fn full(&self) -> Full {
        match self {
            V::Null => Full::text(""),
            V::Int(s) | V::Num(s) | V::Text(s) => Full::text(s),
            V::Bytes(b) => Full::bytes(b),
        }
    }

    pub fn len(&self) -> usize {
        match self {
            V::Null => 0,
            V::Int(s) | V::Num(s) | V::Text(s) => s.len(),
            V::Bytes(b) => b.len(),
        }
    }

    /// As `export` writes it.
    pub fn val(self) -> Val {
        match self {
            V::Null => Val::Null,
            V::Int(s) | V::Num(s) => Val::Num(s),
            V::Text(s) => Val::Text(s),
            V::Bytes(b) => Val::Bytes(b),
        }
    }
}

/// A float as MySQL's own client writes it, with ".0" on a whole one so it reads as a float.
fn num(s: String) -> String {
    if !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit() || c == b'-') {
        s + ".0"
    } else {
        s
    }
}

fn utf8(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

/// Microseconds as `decimals` digits after the point; all six when the column doesn't fix them
/// (31) and there are any.
fn fraction(us: u32, decimals: u8) -> String {
    let digits = match decimals {
        1..=6 => decimals as usize,
        0 => 0,
        _ if us == 0 => 0,
        _ => 6,
    };
    if digits == 0 {
        return String::new();
    }
    format!(".{:06}", us)[..digits + 1].to_string()
}

/// A value of the column, from either protocol: the text protocol (typed SQL) sends every value
/// as bytes, the binary one (a table's pages) sends numbers and dates typed.
pub fn decode(col: &Column, v: &Value) -> V {
    use ColumnType::*;
    let ty = col.column_type();
    match v {
        Value::NULL => V::Null,
        Value::Int(i) => V::Int(i.to_string()),
        Value::UInt(u) => V::Int(u.to_string()),
        Value::Float(f) => V::Num(num(f.to_string())),
        Value::Double(f) => V::Num(num(f.to_string())),
        Value::Date(y, mo, d, h, mi, s, us) => {
            if matches!(ty, MYSQL_TYPE_DATE | MYSQL_TYPE_NEWDATE) {
                V::Text(format!("{y:04}-{mo:02}-{d:02}"))
            } else {
                V::Text(format!(
                    "{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02}{}",
                    fraction(*us, col.decimals())
                ))
            }
        }
        Value::Time(neg, days, h, mi, s, us) => {
            let hours = *days as u64 * 24 + *h as u64;
            V::Text(format!(
                "{}{hours:02}:{mi:02}:{s:02}{}",
                if *neg { "-" } else { "" },
                fraction(*us, col.decimals())
            ))
        }
        Value::Bytes(b) => match ty {
            MYSQL_TYPE_TINY | MYSQL_TYPE_SHORT | MYSQL_TYPE_LONG | MYSQL_TYPE_LONGLONG
            | MYSQL_TYPE_INT24 | MYSQL_TYPE_YEAR => V::Int(utf8(b)),
            MYSQL_TYPE_DECIMAL | MYSQL_TYPE_NEWDECIMAL => V::Num(utf8(b)),
            MYSQL_TYPE_FLOAT | MYSQL_TYPE_DOUBLE => V::Num(num(utf8(b))),
            // Sent as its bytes, the most significant first, in both protocols.
            MYSQL_TYPE_BIT if b.len() <= 8 => {
                V::Int(b.iter().fold(0u64, |n, x| n << 8 | *x as u64).to_string())
            }
            MYSQL_TYPE_NULL => V::Null,
            MYSQL_TYPE_DATE
            | MYSQL_TYPE_NEWDATE
            | MYSQL_TYPE_TIME
            | MYSQL_TYPE_TIME2
            | MYSQL_TYPE_DATETIME
            | MYSQL_TYPE_DATETIME2
            | MYSQL_TYPE_TIMESTAMP
            | MYSQL_TYPE_TIMESTAMP2
            | MYSQL_TYPE_JSON => V::Text(utf8(b)),
            MYSQL_TYPE_GEOMETRY | MYSQL_TYPE_VECTOR | MYSQL_TYPE_BIT => V::Bytes(b.clone()),
            _ if col.character_set() == BINARY => V::Bytes(b.clone()),
            _ => match String::from_utf8(b.clone()) {
                Ok(s) => V::Text(s),
                Err(e) => V::Bytes(e.into_bytes()),
            },
        },
    }
}

/// The column's type as MySQL names it (without lengths), for the grid's headers.
pub fn type_name(col: &Column) -> String {
    use ColumnType::*;
    let flags = col.flags();
    let binary = col.character_set() == BINARY;
    let name = match col.column_type() {
        MYSQL_TYPE_TINY => "tinyint",
        MYSQL_TYPE_SHORT => "smallint",
        MYSQL_TYPE_INT24 => "mediumint",
        MYSQL_TYPE_LONG => "int",
        MYSQL_TYPE_LONGLONG => "bigint",
        MYSQL_TYPE_FLOAT => "float",
        MYSQL_TYPE_DOUBLE => "double",
        MYSQL_TYPE_DECIMAL | MYSQL_TYPE_NEWDECIMAL => "decimal",
        MYSQL_TYPE_DATE | MYSQL_TYPE_NEWDATE => "date",
        MYSQL_TYPE_TIME | MYSQL_TYPE_TIME2 => "time",
        MYSQL_TYPE_DATETIME | MYSQL_TYPE_DATETIME2 => "datetime",
        MYSQL_TYPE_TIMESTAMP | MYSQL_TYPE_TIMESTAMP2 => "timestamp",
        MYSQL_TYPE_YEAR => "year",
        MYSQL_TYPE_BIT => "bit",
        MYSQL_TYPE_JSON => "json",
        MYSQL_TYPE_GEOMETRY => "geometry",
        MYSQL_TYPE_VECTOR => "vector",
        MYSQL_TYPE_NULL => "null",
        MYSQL_TYPE_ENUM => "enum",
        MYSQL_TYPE_SET => "set",
        _ if flags.contains(ColumnFlags::ENUM_FLAG) => "enum",
        _ if flags.contains(ColumnFlags::SET_FLAG) => "set",
        MYSQL_TYPE_STRING if binary => "binary",
        MYSQL_TYPE_STRING => "char",
        MYSQL_TYPE_VAR_STRING | MYSQL_TYPE_VARCHAR if binary => "varbinary",
        MYSQL_TYPE_VAR_STRING | MYSQL_TYPE_VARCHAR => "varchar",
        MYSQL_TYPE_TINY_BLOB | MYSQL_TYPE_MEDIUM_BLOB | MYSQL_TYPE_LONG_BLOB | MYSQL_TYPE_BLOB
            if binary =>
        {
            "blob"
        }
        MYSQL_TYPE_TINY_BLOB | MYSQL_TYPE_MEDIUM_BLOB | MYSQL_TYPE_LONG_BLOB | MYSQL_TYPE_BLOB => {
            "text"
        }
        _ => "unknown",
    };
    let numeric = matches!(
        col.column_type(),
        MYSQL_TYPE_TINY
            | MYSQL_TYPE_SHORT
            | MYSQL_TYPE_INT24
            | MYSQL_TYPE_LONG
            | MYSQL_TYPE_LONGLONG
            | MYSQL_TYPE_FLOAT
            | MYSQL_TYPE_DOUBLE
            | MYSQL_TYPE_DECIMAL
            | MYSQL_TYPE_NEWDECIMAL
    );
    if numeric && flags.contains(ColumnFlags::UNSIGNED_FLAG) {
        format!("{name} unsigned")
    } else {
        name.to_string()
    }
}

/// The whole values of the cut cells of a cursor's last page, by (row, column).
#[derive(Default)]
pub struct Kept {
    values: HashMap<(u64, usize), V>,
    bytes: usize,
    /// Some were too big to keep.
    full: bool,
}

impl Kept {
    pub fn clear(&mut self) {
        *self = Kept::default();
    }

    /// Keeps `v` when the grid shows less than all of it.
    pub fn keep(&mut self, row: u64, col: usize, v: &V, cell: &Cell) {
        if !cell.is_cut() {
            return;
        }
        if self.bytes + v.len() > KEEP_MAX {
            self.full = true;
            return;
        }
        self.bytes += v.len();
        self.values.insert((row, col), v.clone());
    }

    pub fn get(&self, row: u64, col: usize) -> Result<Full, String> {
        match self.values.get(&(row, col)) {
            Some(v) => Ok(v.full()),
            None if self.full => Err(
                "That value was too big to keep with the results. Run a query for that row alone \
                 to see it whole."
                    .into(),
            ),
            None => Err("That value isn't held any more. Run the query again to see it.".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floats_read_as_floats() {
        assert_eq!(num("2".into()), "2.0");
        assert_eq!(num("-2".into()), "-2.0");
        assert_eq!(num("0.5".into()), "0.5");
        assert_eq!(num("1e300".into()), "1e300");
        assert_eq!(num("inf".into()), "inf");
    }

    #[test]
    fn fractions_follow_the_column() {
        assert_eq!(fraction(120_000, 3), ".120");
        assert_eq!(fraction(5, 6), ".000005");
        assert_eq!(fraction(5, 0), "");
        assert_eq!(fraction(0, 31), "");
        assert_eq!(fraction(5, 31), ".000005");
    }
}
