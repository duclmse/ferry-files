//! The values a driver gives and takes. They're what Ferry's commands send to its view, too, so
//! their JSON is what `src/api.rs` reads.

use serde::{Deserialize, Serialize};

/// Where text and blobs are cut in a page, in bytes. `Session::cell` gives the whole value.
pub const CUT: usize = 4096;
/// The most of one value `Session::cell` sends: more is cut, and says so.
pub const FULL_MAX: usize = 16 * 1024 * 1024;

/// What a driver is and the form for connecting with it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct DriverInfo {
    pub name: String,
    pub title: String,
    pub fields: Vec<Field>,
}

/// One field of a driver's connection form.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Field {
    pub key: String,
    pub label: String,
    /// "text", "number", "file", "secret" or "choice". A secret is never sent back to Ferry's
    /// view: it's kept in the keychain and read from there when connecting. A file is a path on
    /// the computer, as the computer writes it.
    pub kind: String,
    #[serde(default)]
    pub default: String,
    /// A choice's values and what each is called.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<(String, String)>,
}

impl Field {
    pub fn new(key: &str, label: &str, kind: &str, default: &str) -> Field {
        Field {
            key: key.into(),
            label: label.into(),
            kind: kind.into(),
            default: default.into(),
            choices: vec![],
        }
    }
}

/// A staged edit to a table's rows. `row` counts from the cursor's first row; a column is its
/// place in the cursor's columns, and a value is text (the database turns it into the column's
/// type) or None for NULL.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Edit {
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
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Applied {
    /// The statements, with their values written in.
    pub sql: Vec<String>,
    pub changed: u64,
    /// The backup made first, the first time the session changed the file.
    #[serde(default)]
    pub backup: Option<String>,
}

/// A value, as the grid shows it. Numbers are strings, so 64-bit integers reach the UI whole.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Cell {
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
        #[serde(default, skip_serializing_if = "Option::is_none")]
        len: Option<usize>,
    },
    Bytes {
        len: usize,
        /// The kind of file the bytes are, when they start like one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mime: Option<String>,
    },
}

impl Cell {
    pub fn int(v: i64) -> Cell {
        Cell::Int { v: v.to_string() }
    }

    pub fn float(v: f64) -> Cell {
        // As SQLite writes them: 2.0 rather than Rust's "2".
        let v = if v.is_finite() && v.fract() == 0.0 && v.abs() < 1e16 {
            format!("{v:.1}")
        } else {
            v.to_string()
        };
        Cell::Float { v }
    }

    /// Text cut at `CUT` bytes, on a character boundary.
    pub fn text(s: &str) -> Cell {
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

    pub fn bytes(b: &[u8]) -> Cell {
        Cell::Bytes {
            len: b.len(),
            mime: sniff(b).map(Into::into),
        }
    }

    /// Whether the grid shows less than the whole value.
    pub fn is_cut(&self) -> bool {
        matches!(self, Cell::Text { len: Some(_), .. } | Cell::Bytes { .. })
    }
}

/// A whole value (`Session::cell`): text or bytes, cut only past `FULL_MAX`. Its JSON gives the
/// bytes in base64, as `base64`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Full {
    pub text: Option<String>,
    #[serde(rename = "base64", with = "in_base64", default)]
    pub bytes: Option<Vec<u8>>,
    pub len: usize,
    pub mime: Option<String>,
    /// Longer than `FULL_MAX`, so only its start is here.
    pub cut: bool,
}

impl Full {
    pub fn text(s: &str) -> Full {
        let mut end = s.len().min(FULL_MAX);
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        Full {
            text: Some(s[..end].to_string()),
            bytes: None,
            len: s.len(),
            mime: None,
            cut: end < s.len(),
        }
    }

    pub fn bytes(b: &[u8]) -> Full {
        let end = b.len().min(FULL_MAX);
        Full {
            text: None,
            bytes: Some(b[..end].to_vec()),
            len: b.len(),
            mime: sniff(b).map(Into::into),
            cut: end < b.len(),
        }
    }
}

mod in_base64 {
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(b: &Option<Vec<u8>>, s: S) -> Result<S::Ok, S::Error> {
        match b {
            Some(b) => s.serialize_some(&STANDARD.encode(b)),
            None => s.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Vec<u8>>, D::Error> {
        Option::<String>::deserialize(d)?
            .map(|t| STANDARD.decode(t).map_err(serde::de::Error::custom))
            .transpose()
    }
}

/// What kind of file bytes are, from how they start.
pub fn sniff(b: &[u8]) -> Option<&'static str> {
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
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Node {
    pub name: String,
    /// "schema", "table", "view", "column", "index" or "trigger".
    pub kind: String,
    /// A column's type and key, an index's columns.
    #[serde(default)]
    pub detail: String,
    /// Has nothing under it.
    pub leaf: bool,
}

impl Node {
    pub fn new(name: impl Into<String>, kind: &str, detail: impl Into<String>, leaf: bool) -> Node {
        Node {
            name: name.into(),
            kind: kind.into(),
            detail: detail.into(),
            leaf,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Hash)]
pub struct TableRef {
    pub schema: String,
    pub name: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Structure {
    /// "table" or "view".
    pub kind: String,
    pub columns: Vec<ColumnInfo>,
    #[serde(default)]
    pub indexes: Vec<IndexInfo>,
    #[serde(default)]
    pub foreign: Vec<ForeignKey>,
    /// The statements that make it, its indexes and triggers.
    #[serde(default)]
    pub create: Vec<String>,
    /// SQLite: whether the table has a rowid (it isn't WITHOUT ROWID, and isn't a view).
    #[serde(default)]
    pub rowid: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ColumnInfo {
    pub name: String,
    pub decl: String,
    #[serde(default)]
    pub not_null: bool,
    #[serde(default)]
    pub default: Option<String>,
    /// Its place in the primary key, from 1; 0 when it isn't in it.
    #[serde(default)]
    pub pk: u32,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct IndexInfo {
    pub name: String,
    pub unique: bool,
    pub columns: Vec<String>,
    /// "c" made by CREATE INDEX, "u" for a UNIQUE constraint, "pk" for the primary key.
    pub origin: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ForeignKey {
    pub from: Vec<String>,
    pub table: String,
    pub to: Vec<String>,
}

/// What to open: SQL as typed, or a table's rows.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Query {
    Sql {
        sql: String,
        /// The user confirmed what it destroys (`db_guard`); without it, Ferry refuses such a
        /// statement before it reaches the driver.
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

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Sort {
    pub column: String,
    #[serde(default)]
    pub desc: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Column {
    pub name: String,
    /// The type it was declared with, when it comes straight from a table's column.
    #[serde(default)]
    pub decl: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Page {
    pub rows: Vec<Vec<Cell>>,
    /// No rows come after these.
    pub done: bool,
}

/// What `open` did: the cursor to fetch more from, the columns and the first rows, or, for a
/// statement that returns no rows, how many it changed.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Opened {
    pub cursor: Option<u32>,
    pub columns: Vec<Column>,
    pub page: Page,
    #[serde(default)]
    pub changed: Option<u64>,
    /// How the table is paged: "key" (by its key) or "offset"; None for SQL.
    #[serde(default)]
    pub paging: Option<String>,
    #[serde(default)]
    pub ms: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn long_text() -> String {
        "é".repeat(CUT)
    }

    #[test]
    fn text_is_cut_on_a_character_boundary() {
        let long = long_text();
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
        assert_eq!(sniff(b"\x89PNG\r\n\x1a\n...."), Some("image/png"));
        assert_eq!(sniff(b"RIFF\0\0\0\0WEBPVP8 "), Some("image/webp"));
        assert_eq!(sniff(&[0, 1, 2, 3]), None);
    }

    #[test]
    fn a_whole_value_is_cut_only_when_huge() {
        let f = Full::text(&long_text());
        assert!(!f.cut);
        assert_eq!(f.text, Some(long_text()));
        let big = vec![7u8; FULL_MAX + 1];
        let f = Full::bytes(&big);
        assert!(f.cut);
        assert_eq!(f.len, FULL_MAX + 1);
    }

    #[test]
    fn values_read_back_as_written() {
        let cells = vec![
            Cell::Null,
            Cell::int(-3),
            Cell::float(1.5),
            Cell::text("hi"),
            Cell::bytes(b"%PDF-1.7"),
        ];
        let json = serde_json::to_string(&cells).unwrap();
        assert_eq!(serde_json::from_str::<Vec<Cell>>(&json).unwrap(), cells);
        // What the view reads: a cut text's length, and no `len` when it's whole.
        assert_eq!(
            serde_json::to_string(&Cell::text("a")).unwrap(),
            r#"{"t":"text","v":"a"}"#
        );
    }
}
