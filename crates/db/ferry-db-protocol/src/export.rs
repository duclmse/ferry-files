//! Writing rows out as CSV, JSON or SQL `INSERT` statements, for exporting a table or a query.
//! A driver reads the rows whole (nothing cut) and hands them here one at a time, so a big table
//! isn't held in memory.

use crate::Result;
use base64::Engine;
use serde::{Deserialize, Serialize};
use std::io::Write;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    Csv,
    Json,
    Sql,
}

impl Format {
    pub fn ext(self) -> &'static str {
        match self {
            Format::Csv => "csv",
            Format::Json => "json",
            Format::Sql => "sql",
        }
    }
}

/// How SQL writes bytes: SQLite's X'00ff', Postgres's '\x00ff'. MySQL quotes names with
/// backticks and reads a backslash in a string as an escape, so it's doubled there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Dialect {
    Sqlite,
    Postgres,
    Mysql,
}

/// A whole value.
#[derive(Clone, Debug, PartialEq)]
pub enum Val {
    Null,
    /// A number as the database writes it.
    Num(String),
    Text(String),
    Bytes(Vec<u8>),
}

pub struct Writer<W: Write> {
    w: W,
    format: Format,
    dialect: Dialect,
    columns: Vec<String>,
    /// For SQL: the table the INSERTs go into, quoted.
    table: String,
    rows: u64,
}

fn io(e: std::io::Error) -> String {
    format!("Couldn't write the file: {e}")
}

/// A name as the dialect's SQL writes it.
pub fn quote_name(n: &str, dialect: Dialect) -> String {
    match dialect {
        Dialect::Mysql => format!("`{}`", n.replace('`', "``")),
        Dialect::Sqlite | Dialect::Postgres => format!("\"{}\"", n.replace('"', "\"\"")),
    }
}

fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

fn b64(b: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(b)
}

/// Whether `s` is a number JSON can hold as it's written.
fn json_number(s: &str) -> bool {
    let t = s.strip_prefix('-').unwrap_or(s);
    let (int, frac) = t.split_once('.').map_or((t, None), |(a, b)| (a, Some(b)));
    let digits = |p: &str| !p.is_empty() && p.bytes().all(|c| c.is_ascii_digit());
    digits(int)
        && (int == "0" || !int.starts_with('0'))
        && frac.is_none_or(|f| {
            let f = f.split(['e', 'E']).next().unwrap_or("");
            digits(f)
        })
}

impl<W: Write> Writer<W> {
    /// Starts the file: CSV's header, JSON's opening bracket. `table` names the INSERTs' table
    /// (its schema and name).
    pub fn new(
        mut w: W,
        format: Format,
        dialect: Dialect,
        columns: Vec<String>,
        table: &[String],
    ) -> Result<Writer<W>> {
        match format {
            Format::Csv => {
                let head: Vec<String> = columns.iter().map(|c| csv_field(c)).collect();
                write!(w, "{}\r\n", head.join(",")).map_err(io)?;
            }
            Format::Json => w.write_all(b"[").map_err(io)?,
            Format::Sql => {}
        }
        Ok(Writer {
            w,
            format,
            dialect,
            columns,
            table: table
                .iter()
                .map(|t| quote_name(t, dialect))
                .collect::<Vec<_>>()
                .join("."),
            rows: 0,
        })
    }

    pub fn row(&mut self, vals: &[Val]) -> Result<()> {
        let line = match self.format {
            Format::Csv => {
                let f: Vec<String> = vals
                    .iter()
                    .map(|v| match v {
                        Val::Null => String::new(),
                        Val::Num(s) => s.clone(),
                        Val::Text(s) => csv_field(s),
                        Val::Bytes(b) => b64(b),
                    })
                    .collect();
                format!("{}\r\n", f.join(","))
            }
            Format::Json => {
                let mut o = serde_json::Map::new();
                for (c, v) in self.columns.iter().zip(vals) {
                    let j = match v {
                        Val::Null => serde_json::Value::Null,
                        Val::Num(s) if json_number(s) => serde_json::from_str(s)
                            .unwrap_or_else(|_| serde_json::Value::String(s.clone())),
                        Val::Num(s) | Val::Text(s) => serde_json::Value::String(s.clone()),
                        Val::Bytes(b) => serde_json::Value::String(b64(b)),
                    };
                    o.insert(c.clone(), j);
                }
                let sep = if self.rows == 0 { "\n" } else { ",\n" };
                format!(
                    "{sep}{}",
                    serde_json::to_string(&o).map_err(|e| e.to_string())?
                )
            }
            Format::Sql => {
                let cols: Vec<String> = self
                    .columns
                    .iter()
                    .map(|c| quote_name(c, self.dialect))
                    .collect();
                let vals: Vec<String> = vals.iter().map(|v| literal(v, self.dialect)).collect();
                format!(
                    "INSERT INTO {} ({}) VALUES ({});\n",
                    self.table,
                    cols.join(", "),
                    vals.join(", ")
                )
            }
        };
        self.w.write_all(line.as_bytes()).map_err(io)?;
        self.rows += 1;
        Ok(())
    }

    /// Ends the file; returns how many rows went in.
    pub fn finish(mut self) -> Result<u64> {
        if self.format == Format::Json {
            self.w
                .write_all(if self.rows == 0 { b"]\n" } else { b"\n]\n" })
                .map_err(io)?;
        }
        self.w.flush().map_err(io)?;
        Ok(self.rows)
    }
}

/// A value written as SQL.
pub fn literal(v: &Val, dialect: Dialect) -> String {
    match v {
        Val::Null => "NULL".into(),
        Val::Num(s) if json_number(s) => s.clone(),
        Val::Num(s) | Val::Text(s) if dialect == Dialect::Mysql => {
            format!("'{}'", s.replace('\\', r"\\").replace('\'', "''"))
        }
        Val::Num(s) | Val::Text(s) => format!("'{}'", s.replace('\'', "''")),
        Val::Bytes(b) => {
            let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
            match dialect {
                Dialect::Sqlite | Dialect::Mysql => format!("X'{hex}'"),
                Dialect::Postgres => format!("'\\x{hex}'"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(format: Format, rows: &[Vec<Val>]) -> String {
        let mut out = Vec::new();
        let mut w = Writer::new(
            &mut out,
            format,
            Dialect::Sqlite,
            vec!["id".into(), "say \"hi\"".into(), "data".into()],
            &["main".into(), "notes".into()],
        )
        .unwrap();
        for r in rows {
            w.row(r).unwrap();
        }
        assert_eq!(w.finish().unwrap(), rows.len() as u64);
        String::from_utf8(out).unwrap()
    }

    fn sample() -> Vec<Vec<Val>> {
        vec![
            vec![
                Val::Num("1".into()),
                Val::Text("a, \"b\"\nc".into()),
                Val::Bytes(vec![0, 255]),
            ],
            vec![Val::Num("NaN".into()), Val::Text("it's".into()), Val::Null],
        ]
    }

    #[test]
    fn rows_are_written_as_csv() {
        assert_eq!(
            write(Format::Csv, &sample()),
            "id,\"say \"\"hi\"\"\",data\r\n1,\"a, \"\"b\"\"\nc\",AP8=\r\nNaN,it's,\r\n"
        );
    }

    #[test]
    fn rows_are_written_as_json() {
        let text = write(Format::Json, &sample());
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v[0]["id"], 1);
        assert_eq!(v[0]["say \"hi\""], "a, \"b\"\nc");
        assert_eq!(v[0]["data"], "AP8=");
        assert_eq!(v[1]["id"], "NaN");
        assert!(v[1]["data"].is_null());
        assert_eq!(write(Format::Json, &[]), "[]\n");
    }

    #[test]
    fn rows_are_written_as_sql() {
        assert_eq!(
            write(Format::Sql, &sample()),
            "INSERT INTO \"main\".\"notes\" (\"id\", \"say \"\"hi\"\"\", \"data\") VALUES (1, 'a, \"b\"\nc', X'00ff');\n\
             INSERT INTO \"main\".\"notes\" (\"id\", \"say \"\"hi\"\"\", \"data\") VALUES ('NaN', 'it''s', NULL);\n"
        );
        assert_eq!(
            literal(&Val::Bytes(vec![1, 2]), Dialect::Postgres),
            "'\\x0102'"
        );
        assert_eq!(
            literal(&Val::Text(r"a\'b".into()), Dialect::Mysql),
            r"'a\\''b'"
        );
        assert_eq!(literal(&Val::Bytes(vec![1]), Dialect::Mysql), "X'01'");
        assert_eq!(quote_name("a`b", Dialect::Mysql), "`a``b`");
        assert!(json_number("-12.5e3") && json_number("0.5") && !json_number("012"));
    }
}
