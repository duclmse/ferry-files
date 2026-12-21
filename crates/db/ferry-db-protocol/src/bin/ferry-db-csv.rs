//! An example database driver for Ferry: a folder of CSV files, browsed as tables. It reads only.
//!
//! Each `.csv` file in the folder is a table named after the file; its first line names the
//! columns. Rows can be sorted but not filtered, and there's no SQL. Put the built executable in
//! Ferry's drivers folder (Settings > Databases) and turn it on there.

use ferry_db_protocol::export::{Dialect, Format, Val, Writer};
use ferry_db_protocol::{
    Applied, Cell, Column, ColumnInfo, Driver, DriverInfo, Edit, Field, Full, Node, Opened, Page,
    Query, Result, Session, Structure, TableRef,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;

fn main() {
    if std::env::args().nth(1).as_deref() != Some("serve") {
        eprintln!("This is a database driver for Ferry. Ferry starts it as `ferry-db-csv serve`.");
        std::process::exit(2);
    }
    if let Err(e) = ferry_db_protocol::serve(Csv) {
        eprintln!("ferry-db-csv: {e}");
        std::process::exit(1);
    }
}

struct Csv;

impl Driver for Csv {
    fn info(&self) -> DriverInfo {
        DriverInfo {
            name: "csv".into(),
            title: "CSV folder".into(),
            fields: vec![Field::new("folder", "Folder", "text", "")],
        }
    }

    fn connect(&self, fields: &HashMap<String, String>, _allow: bool) -> Result<Box<dyn Session>> {
        let folder = fields
            .get("folder")
            .map(|f| f.trim())
            .filter(|f| !f.is_empty())
            .ok_or("Type the folder the CSV files are in.")?;
        let folder = PathBuf::from(folder);
        if !folder.is_dir() {
            return Err(format!("There's no folder at {}.", folder.display()));
        }
        Ok(Box::new(Folder {
            folder,
            cursors: Mutex::default(),
            next: AtomicU32::new(1),
        }))
    }
}

struct Folder {
    folder: PathBuf,
    cursors: Mutex<HashMap<u32, Cursor>>,
    next: AtomicU32,
}

/// A table being browsed: all its rows (an example's shortcut: a real driver would read them as
/// they're fetched) and how many were sent.
struct Cursor {
    rows: Vec<Vec<String>>,
    sent: usize,
}

const SCHEMA: &str = "main";

/// The fields of CSV text, a row at a time: quotes may hold commas, quotes ("") and line breaks.
fn parse(text: &str) -> Vec<Vec<String>> {
    let mut rows = vec![];
    let (mut row, mut field) = (vec![], String::new());
    let (mut quoted, mut any) = (false, false);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        any = true;
        match (quoted, c) {
            (true, '"') if chars.peek() == Some(&'"') => {
                chars.next();
                field.push('"');
            }
            (true, '"') => quoted = false,
            (true, c) => field.push(c),
            (false, '"') if field.is_empty() => quoted = true,
            (false, ',') => row.push(std::mem::take(&mut field)),
            (false, '\r') if chars.peek() == Some(&'\n') => {}
            (false, '\n') => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
                any = false;
            }
            (false, c) => field.push(c),
        }
    }
    if any {
        row.push(field);
        rows.push(row);
    }
    rows
}

/// A field as the grid shows it: whole numbers as numbers, the rest as text.
fn cell(s: &str) -> Cell {
    match s.parse::<i64>() {
        Ok(n) if n.to_string() == s => Cell::int(n),
        _ => Cell::text(s),
    }
}

impl Folder {
    fn file(&self, t: &TableRef) -> Result<PathBuf> {
        if t.schema != SCHEMA || t.name.contains(['/', '\\']) || t.name.starts_with('.') {
            return Err(format!("There's no table called “{}”.", t.name));
        }
        Ok(self.folder.join(format!("{}.csv", t.name)))
    }

    /// The header and the rows.
    fn read(&self, t: &TableRef) -> Result<(Vec<String>, Vec<Vec<String>>)> {
        let path = self.file(t)?;
        let text = std::fs::read_to_string(&path)
            .map_err(|e| format!("Couldn't read {}: {e}", path.display()))?;
        let mut rows = parse(text.strip_prefix('\u{feff}').unwrap_or(&text));
        if rows.is_empty() {
            return Ok((vec![], vec![]));
        }
        let head = rows.remove(0);
        // Short rows are filled out, so every row has every column.
        for r in &mut rows {
            r.resize(head.len().max(r.len()), String::new());
        }
        Ok((head, rows))
    }

    fn tables(&self) -> Result<Vec<String>> {
        let mut names: Vec<String> = std::fs::read_dir(&self.folder)
            .map_err(|e| format!("Couldn't read {}: {e}", self.folder.display()))?
            .flatten()
            .filter_map(|e| {
                let p = e.path();
                let csv = p.extension()?.eq_ignore_ascii_case("csv");
                (csv && p.is_file())
                    .then(|| p.file_stem()?.to_str().map(String::from))
                    .flatten()
            })
            .collect();
        names.sort();
        Ok(names)
    }

    fn rows(&self, query: &Query) -> Result<(Vec<String>, Vec<Vec<String>>)> {
        let Query::Table {
            table,
            sort,
            filter,
        } = query
        else {
            return Err("The CSV driver has no SQL. Open a table to browse its rows.".into());
        };
        if filter.as_deref().is_some_and(|f| !f.trim().is_empty()) {
            return Err("The CSV driver can't filter rows.".into());
        }
        let (head, mut rows) = self.read(table)?;
        if let Some(s) = sort {
            let col = head
                .iter()
                .position(|h| *h == s.column)
                .ok_or_else(|| format!("There's no column called “{}”.", s.column))?;
            // Numbers by value, before text.
            rows.sort_by(|a, b| {
                let (x, y) = (&a[col], &b[col]);
                match (x.parse::<f64>(), y.parse::<f64>()) {
                    (Ok(x), Ok(y)) => x.total_cmp(&y),
                    (Ok(_), Err(_)) => std::cmp::Ordering::Less,
                    (Err(_), Ok(_)) => std::cmp::Ordering::Greater,
                    _ => x.cmp(y),
                }
            });
            if s.desc {
                rows.reverse();
            }
        }
        Ok((head, rows))
    }

    fn page(c: &mut Cursor, rows: usize) -> Page {
        let end = (c.sent + rows).min(c.rows.len());
        let page = c.rows[c.sent..end]
            .iter()
            .map(|r| r.iter().map(|f| cell(f)).collect())
            .collect();
        c.sent = end;
        Page {
            rows: page,
            done: end == c.rows.len(),
        }
    }
}

impl Session for Folder {
    fn tree(&self, at: &[String]) -> Result<Vec<Node>> {
        match at {
            [] => Ok(vec![Node::new(
                SCHEMA,
                "schema",
                self.folder.display().to_string(),
                false,
            )]),
            [s] if s == SCHEMA => Ok(self
                .tables()?
                .into_iter()
                .map(|t| Node::new(t, "table", "", false))
                .collect()),
            [s, t] => {
                let table = TableRef {
                    schema: s.clone(),
                    name: t.clone(),
                };
                Ok(self
                    .read(&table)?
                    .0
                    .into_iter()
                    .map(|c| Node::new(c, "column", "text", true))
                    .collect())
            }
            _ => Ok(vec![]),
        }
    }

    fn structure(&self, table: &TableRef) -> Result<Structure> {
        let (head, _) = self.read(table)?;
        Ok(Structure {
            kind: "table".into(),
            columns: head
                .into_iter()
                .map(|name| ColumnInfo {
                    name,
                    decl: "text".into(),
                    not_null: false,
                    default: None,
                    pk: 0,
                })
                .collect(),
            indexes: vec![],
            foreign: vec![],
            create: vec![],
            rowid: false,
        })
    }

    fn count(&self, table: &TableRef) -> Result<u64> {
        Ok(self.read(table)?.1.len() as u64)
    }

    fn open(&self, query: Query, rows: usize) -> Result<Opened> {
        let started = std::time::Instant::now();
        let (head, all) = self.rows(&query)?;
        let mut c = Cursor { rows: all, sent: 0 };
        let page = Folder::page(&mut c, rows);
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        // Kept until it's closed, for `cell`.
        self.cursors.lock().unwrap().insert(id, c);
        Ok(Opened {
            cursor: Some(id),
            columns: head
                .into_iter()
                .map(|name| Column {
                    name,
                    decl: Some("text".into()),
                })
                .collect(),
            page,
            changed: None,
            paging: Some("offset".into()),
            ms: started.elapsed().as_millis() as u64,
        })
    }

    fn fetch(&self, cursor: u32, rows: usize) -> Result<Page> {
        let mut all = self.cursors.lock().unwrap();
        let Some(c) = all.get_mut(&cursor) else {
            return Ok(Page {
                rows: vec![],
                done: true,
            });
        };
        Ok(Folder::page(c, rows))
    }

    fn close_cursor(&self, cursor: u32) {
        self.cursors.lock().unwrap().remove(&cursor);
    }

    fn cell(&self, cursor: u32, row: u64, col: usize) -> Result<Full> {
        let all = self.cursors.lock().unwrap();
        all.get(&cursor)
            .and_then(|c| c.rows.get(row as usize)?.get(col))
            .map(|f| Full::text(f))
            .ok_or_else(|| "That row isn't open any more. Open the table again.".into())
    }

    // Nothing here runs long enough to need stopping.
    fn cancel(&self) {}

    fn apply(&self, _cursor: u32, _edits: Vec<Edit>, _dry_run: bool) -> Result<Applied> {
        Err("The CSV driver only reads.".into())
    }

    fn export(&self, query: Query, format: Format, to: &Path) -> Result<u64> {
        let (head, rows) = self.rows(&query)?;
        let Query::Table { table, .. } = &query else {
            unreachable!("rows() takes tables only")
        };
        let file = std::fs::File::create(to)
            .map_err(|e| format!("Couldn't write {}: {e}", to.display()))?;
        let mut w = Writer::new(
            std::io::BufWriter::new(file),
            format,
            Dialect::Sqlite,
            head,
            std::slice::from_ref(&table.name),
        )?;
        for r in rows {
            let vals: Vec<Val> = r.into_iter().map(Val::Text).collect();
            w.row(&vals)?;
        }
        w.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_is_read_with_quotes_and_line_breaks() {
        assert_eq!(
            parse("a,b\r\n1,\"x, \"\"y\"\"\nz\"\n2,\n"),
            vec![
                vec!["a".to_string(), "b".into()],
                vec!["1".into(), "x, \"y\"\nz".into()],
                vec!["2".into(), "".into()],
            ]
        );
        assert_eq!(parse("a"), vec![vec!["a".to_string()]]);
        assert!(parse("").is_empty());
        assert_eq!(cell("12"), Cell::int(12));
        assert_eq!(cell("012"), Cell::text("012"));
    }
}
