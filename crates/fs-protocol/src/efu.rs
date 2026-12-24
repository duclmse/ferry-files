//! Everything file lists (`.efu`): UTF-8 CSV with a header row naming the
//! columns, usually `Filename,Size,Date Modified,Date Created,Attributes`.
//! Filenames are full paths; dates are Windows FILETIME (100 ns ticks since
//! 1601); attributes are Windows `FILE_ATTRIBUTE_*` bits, so a folder has
//! 0x10. Every column but `Filename` may be missing or empty.

use std::collections::BTreeMap;

const TICKS_PER_SEC: u64 = 10_000_000;
const FILETIME_TO_UNIX_SECS: i64 = 11_644_473_600;

/// The header this module writes, in the column order Everything uses.
pub const HEADER: &str = "Filename,Size,Date Modified,Date Created,Attributes\r\n";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Entry {
    pub path: String,
    pub size: Option<u64>,
    /// Unix seconds.
    pub mtime: Option<i64>,
    /// Unix seconds.
    pub ctime: Option<i64>,
    /// Windows `FILE_ATTRIBUTE_*` bits.
    pub attributes: Option<u32>,
}

impl Entry {
    pub fn is_dir(&self) -> bool {
        self.attributes
            .is_some_and(|a| a & crate::attrib::WINDOWS_DIRECTORY != 0)
    }
}

#[derive(Debug, Default)]
pub struct List {
    pub entries: Vec<Entry>,
    /// Rows left out, with the first reason, so a caller can report them.
    pub skipped: usize,
    pub first_problem: Option<String>,
}

pub fn filetime_to_unix(ticks: u64) -> i64 {
    (ticks / TICKS_PER_SEC) as i64 - FILETIME_TO_UNIX_SECS
}

pub fn unix_to_filetime(secs: i64) -> Option<u64> {
    let since_1601 = secs.checked_add(FILETIME_TO_UNIX_SECS)?;
    u64::try_from(since_1601).ok()?.checked_mul(TICKS_PER_SEC)
}

#[derive(Clone, Copy, PartialEq)]
enum Column {
    Filename,
    Size,
    Modified,
    Created,
    Attributes,
    Other,
}

fn column(name: &str) -> Column {
    match name.trim().to_ascii_lowercase().as_str() {
        "filename" => Column::Filename,
        "size" => Column::Size,
        "date modified" => Column::Modified,
        "date created" => Column::Created,
        "attributes" => Column::Attributes,
        _ => Column::Other,
    }
}

/// Parses a whole list. Fails only when there is no `Filename` column; a
/// row with an unreadable number is skipped and counted instead, so one bad
/// row does not lose the rest of a catalogue.
pub fn parse(text: &str) -> Result<List, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut records = Records::new(text);
    let columns = header(&mut records)?;
    let mut list = List::default();
    for (line, fields) in records {
        match entry(&columns, fields) {
            Ok(Some(e)) => list.entries.push(e),
            Ok(None) => {}
            Err(why) => {
                list.skipped += 1;
                list.first_problem
                    .get_or_insert_with(|| format!("line {line}: {why}"));
            }
        }
    }
    Ok(list)
}

fn header(records: &mut Records<'_>) -> Result<Vec<Column>, String> {
    let Some((_, header)) = records.next() else {
        return Err("empty file".into());
    };
    let columns: Vec<Column> = header.iter().map(|h| column(h)).collect();
    if !columns.contains(&Column::Filename) {
        return Err("no Filename column in the header".into());
    }
    Ok(columns)
}

/// None for a row that names no file, such as a blank line.
fn entry(columns: &[Column], fields: Vec<String>) -> Result<Option<Entry>, String> {
    let mut e = Entry::default();
    for (col, value) in columns.iter().zip(fields) {
        let value = value.trim();
        let number = |what: &str| -> Result<Option<u64>, String> {
            if value.is_empty() {
                return Ok(None);
            }
            value
                .parse::<u64>()
                .map(Some)
                .map_err(|_| format!("{what} is not a number: {value:?}"))
        };
        match col {
            Column::Filename => e.path = value.to_owned(),
            Column::Size => e.size = number("size")?,
            Column::Modified => e.mtime = number("date modified")?.map(filetime_to_unix),
            Column::Created => e.ctime = number("date created")?.map(filetime_to_unix),
            Column::Attributes => {
                e.attributes = number("attributes")?
                    .map(|a| u32::try_from(a).map_err(|_| format!("attributes too large: {a}")))
                    .transpose()?
            }
            Column::Other => {}
        }
    }
    if e.path.is_empty() {
        return Ok(None);
    }
    Ok(Some(e))
}

/// What [`edit`] changes of an entry: a field left `None` stays as it is, and
/// `Some(None)` empties it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Change {
    pub path: Option<String>,
    pub size: Option<Option<u64>>,
    /// Unix seconds.
    pub mtime: Option<Option<i64>>,
    /// Unix seconds.
    pub ctime: Option<Option<i64>>,
    pub attributes: Option<Option<u32>>,
}

impl Change {
    fn all_of(e: &Entry) -> Change {
        Change {
            path: Some(e.path.clone()),
            size: Some(e.size),
            mtime: Some(e.mtime),
            ctime: Some(e.ctime),
            attributes: Some(e.attributes),
        }
    }

    fn apply(&self, e: &mut Entry) {
        if let Some(p) = &self.path {
            e.path.clone_from(p);
        }
        e.size = self.size.unwrap_or(e.size);
        e.mtime = self.mtime.unwrap_or(e.mtime);
        e.ctime = self.ctime.unwrap_or(e.ctime);
        e.attributes = self.attributes.unwrap_or(e.attributes);
    }

    /// Each field it sets, as the file has it.
    fn fields(&self) -> Result<Vec<(Column, String)>, String> {
        let number = |v: Option<u64>| v.map(|v| v.to_string()).unwrap_or_default();
        let ticks = |v: Option<i64>| match v {
            None => Ok(String::new()),
            Some(secs) => unix_to_filetime(secs)
                .map(|t| t.to_string())
                .ok_or("A file list has no dates before 1601.".to_string()),
        };
        let mut out = vec![];
        if let Some(p) = &self.path {
            out.push((Column::Filename, quoted(p)));
        }
        if let Some(v) = self.size {
            out.push((Column::Size, number(v)));
        }
        if let Some(v) = self.mtime {
            out.push((Column::Modified, ticks(v)?));
        }
        if let Some(v) = self.ctime {
            out.push((Column::Created, ticks(v)?));
        }
        if let Some(v) = self.attributes {
            out.push((Column::Attributes, number(v.map(u64::from))));
        }
        Ok(out)
    }
}

fn quoted(path: &str) -> String {
    format!("\"{}\"", path.replace('"', "\"\""))
}

/// Writes `change`'s fields over a row's `fields`, which grow to reach them.
fn set(columns: &[Column], fields: &mut Vec<String>, change: &Change) -> Result<(), String> {
    for (col, value) in change.fields()? {
        // The last of two columns with one name is the one that's read.
        let Some(at) = columns.iter().rposition(|c| *c == col) else {
            if value.is_empty() {
                continue;
            }
            let name = match col {
                Column::Size => "Size",
                Column::Modified => "Date Modified",
                Column::Created => "Date Created",
                Column::Attributes => "Attributes",
                Column::Filename | Column::Other => "Filename",
            };
            return Err(format!("This list has no {name} column."));
        };
        if fields.len() <= at {
            fields.resize(at + 1, String::new());
        }
        fields[at] = value;
    }
    Ok(())
}

/// The list `text` with some of its entries changed (`None`: taken out), by
/// their places in [`parse`]'s `entries`, and `added` at its end. All else
/// keeps its exact bytes: the other fields with their dates' ticks, other
/// columns, line endings, and rows that can't be read.
pub fn edit(
    text: &str,
    changed: &BTreeMap<usize, Option<Change>>,
    added: &[Entry],
) -> Result<String, String> {
    let body = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut out = String::with_capacity(text.len() + 256 * (changed.len() + added.len()));
    out.push_str(&text[..text.len() - body.len()]);
    let mut records = Records::new(body);
    let columns = header(&mut records)?;
    let first = &body[..records.at()];
    let eol = match first.strip_suffix('\n') {
        Some(line) if !line.ends_with('\r') => "\n",
        _ => "\r\n",
    };
    out.push_str(first);

    let mut want = vec![];
    let mut place = 0;
    loop {
        let start = records.at();
        let Some((_, fields)) = records.next() else {
            break;
        };
        let row = &body[start..records.at()];
        let Ok(Some(mut e)) = entry(&columns, fields) else {
            out.push_str(row);
            continue;
        };
        place += 1;
        match changed.get(&(place - 1)) {
            None => out.push_str(row),
            Some(None) => continue,
            Some(Some(change)) => {
                let mut from = 0;
                let mut raw = Vec::with_capacity(columns.len());
                for &end in &records.ends {
                    raw.push(row[from..end].to_string());
                    from = end + 1;
                }
                let last = records.ends.last().copied().unwrap_or(row.len());
                set(&columns, &mut raw, change)?;
                out.push_str(&raw.join(","));
                out.push_str(&row[last..]);
                change.apply(&mut e);
            }
        }
        want.push(e);
    }
    if changed.last_key_value().is_some_and(|(at, _)| *at >= place) {
        return Err("The list has no such row any more.".into());
    }
    for e in added {
        if !out.ends_with('\n') {
            out.push_str(eol);
        }
        let mut raw = vec![String::new(); columns.len()];
        set(&columns, &mut raw, &Change::all_of(e))?;
        out.push_str(&raw.join(","));
        out.push_str(eol);
        want.push(e.clone());
    }
    // A name the format can't hold (one with a space at its end) shows here.
    if parse(&out)?.entries != want {
        return Err("The list wouldn't read back as changed.".into());
    }
    Ok(out)
}

/// Appends one row in [`HEADER`]'s column order.
pub fn write_entry(out: &mut String, e: &Entry) {
    use std::fmt::Write;
    out.push_str(&quoted(&e.path));
    let field = |out: &mut String, v: Option<u64>| {
        out.push(',');
        if let Some(v) = v {
            let _ = write!(out, "{v}");
        }
    };
    field(out, e.size);
    field(out, e.mtime.and_then(unix_to_filetime));
    field(out, e.ctime.and_then(unix_to_filetime));
    field(out, e.attributes.map(u64::from));
    out.push_str("\r\n");
}

/// CSV records with their first line numbers. Quoted fields may hold commas,
/// `""` and line breaks.
struct Records<'a> {
    text: &'a str,
    rest: &'a str,
    line: usize,
    /// Where each field of the last record ends, from the record's start.
    ends: Vec<usize>,
}

impl<'a> Records<'a> {
    fn new(text: &'a str) -> Records<'a> {
        Records {
            text,
            rest: text,
            line: 1,
            ends: vec![],
        }
    }

    /// Where the next record starts.
    fn at(&self) -> usize {
        self.text.len() - self.rest.len()
    }
}

impl Iterator for Records<'_> {
    type Item = (usize, Vec<String>);

    fn next(&mut self) -> Option<Self::Item> {
        if self.rest.is_empty() {
            return None;
        }
        let start_line = self.line;
        self.ends.clear();
        let mut fields = Vec::new();
        let mut field = String::new();
        let mut quoted = false;
        let mut chars = self.rest.char_indices().peekable();
        let mut end = self.rest.len();
        let mut last_end = end;
        while let Some((i, c)) = chars.next() {
            match c {
                '"' if quoted => {
                    if chars.peek().is_some_and(|&(_, n)| n == '"') {
                        chars.next();
                        field.push('"');
                    } else {
                        quoted = false;
                    }
                }
                '"' if field.is_empty() => quoted = true,
                ',' if !quoted => {
                    self.ends.push(i);
                    fields.push(std::mem::take(&mut field));
                }
                '\n' if !quoted => {
                    end = i + 1;
                    last_end = last_end.min(i);
                    break;
                }
                '\r' if !quoted && chars.peek().is_some_and(|&(_, n)| n == '\n') => last_end = i,
                c => {
                    if c == '\n' {
                        self.line += 1;
                    }
                    field.push(c);
                }
            }
        }
        self.line += 1;
        self.rest = &self.rest[end..];
        self.ends.push(last_end);
        fields.push(field);
        Some((start_line, fields))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // As Everything 1.4 writes it: quoted names, FILETIME dates, attribute 16
    // on folders and 32 (archive) on files.
    const SAMPLE: &str = "\u{feff}Filename,Size,Date Modified,Date Created,Attributes\r\n\
\"D:\\Photos\",0,133400000000000000,133300000000000000,16\r\n\
\"D:\\Photos\\beach, 2024.jpg\",2048,133400000000000000,,32\r\n\
\"D:\\Photos\\say \"\"cheese\"\".png\",,,,\r\n";

    #[test]
    fn reads_an_everything_export() {
        let list = parse(SAMPLE).unwrap();
        assert_eq!(list.skipped, 0);
        assert_eq!(list.entries.len(), 3);
        let dir = &list.entries[0];
        assert_eq!(dir.path, r"D:\Photos");
        assert!(dir.is_dir());
        assert_eq!(dir.mtime, Some(filetime_to_unix(133_400_000_000_000_000)));
        let photo = &list.entries[1];
        assert_eq!(photo.path, r"D:\Photos\beach, 2024.jpg");
        assert_eq!(photo.size, Some(2048));
        assert_eq!(photo.ctime, None);
        assert!(!photo.is_dir());
        assert_eq!(list.entries[2].path, r#"D:\Photos\say "cheese".png"#);
        assert_eq!(list.entries[2].size, None);
    }

    #[test]
    fn columns_are_found_by_name_in_any_order() {
        let list = parse("attributes,FILENAME,Extra\n16,/a/b,x\n").unwrap();
        assert_eq!(list.entries[0].path, "/a/b");
        assert!(list.entries[0].is_dir());
    }

    #[test]
    fn a_bad_row_is_skipped_and_reported() {
        let list = parse("Filename,Size\n/a,1\n/b,lots\n/c,3\n").unwrap();
        let paths: Vec<_> = list.entries.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(paths, ["/a", "/c"]);
        assert_eq!(list.skipped, 1);
        assert!(list.first_problem.unwrap().starts_with("line 3:"));
    }

    #[test]
    fn a_quoted_line_break_is_part_of_the_name() {
        let list = parse("Filename,Size\n\"/a\nb\",1\n/c,2\n").unwrap();
        assert_eq!(list.entries[0].path, "/a\nb");
        assert_eq!(list.entries[1].path, "/c");
    }

    #[test]
    fn a_list_without_filenames_is_refused() {
        assert!(parse("Size,Attributes\n1,2\n").is_err());
        assert!(parse("").is_err());
    }

    #[test]
    fn what_is_written_reads_back() {
        let entries = vec![
            Entry {
                path: r#"C:\a "b", c"#.into(),
                size: Some(10),
                mtime: Some(1_700_000_000),
                ctime: Some(1_600_000_000),
                attributes: Some(0x20),
            },
            Entry {
                path: "/x".into(),
                attributes: Some(0x10),
                ..Entry::default()
            },
        ];
        let mut text = HEADER.to_owned();
        for e in &entries {
            write_entry(&mut text, e);
        }
        assert_eq!(parse(&text).unwrap().entries, entries);
    }

    #[test]
    fn an_edit_leaves_all_else_as_it_was() {
        let text = "\u{feff}Filename,Size,Note,Date Modified\n\
\"D:\\a, b\",1, \"n\" ,133400000000000007\n\
/bad,lots,x,\n\
\n\
/short\n\
/gone,5\n\
/last,,,133400000000000009";
        let changed = [
            (
                0,
                Some(Change {
                    size: Some(Some(22)),
                    ..Change::default()
                }),
            ),
            (
                1,
                Some(Change {
                    path: Some("/sh\"o\"rt".into()),
                    mtime: Some(Some(0)),
                    ..Change::default()
                }),
            ),
            (2, None),
        ]
        .into();
        let new = Entry {
            path: "/new".into(),
            size: Some(3),
            ..Entry::default()
        };
        assert_eq!(
            edit(text, &changed, &[new]).unwrap(),
            "\u{feff}Filename,Size,Note,Date Modified\n\
\"D:\\a, b\",22, \"n\" ,133400000000000007\n\
/bad,lots,x,\n\
\n\
\"/sh\"\"o\"\"rt\",,,116444736000000000\n\
/last,,,133400000000000009\n\
\"/new\",3,,\n"
        );
        assert_eq!(edit(text, &BTreeMap::new(), &[]).unwrap(), text);
        assert_eq!(edit(SAMPLE, &BTreeMap::new(), &[]).unwrap(), SAMPLE);
    }

    #[test]
    fn an_edit_keeps_windows_line_ends_and_empties_fields() {
        let changed = [
            (0, None),
            (
                1,
                Some(Change {
                    size: Some(None),
                    attributes: Some(Some(33)),
                    ..Change::default()
                }),
            ),
        ]
        .into();
        assert_eq!(
            edit(SAMPLE, &changed, &[]).unwrap(),
            "\u{feff}Filename,Size,Date Modified,Date Created,Attributes\r\n\
\"D:\\Photos\\beach, 2024.jpg\",,133400000000000000,,33\r\n\
\"D:\\Photos\\say \"\"cheese\"\".png\",,,,\r\n"
        );
    }

    #[test]
    fn an_edit_the_list_cannot_hold_is_refused() {
        let one = |c: Change| edit("Filename,Date Created\n/a,\n", &[(0, Some(c))].into(), &[]);
        let size = Change {
            size: Some(Some(1)),
            ..Change::default()
        };
        assert!(one(size).unwrap_err().contains("no Size column"));
        let old = Change {
            ctime: Some(Some(i64::MIN)),
            ..Change::default()
        };
        assert!(one(old).unwrap_err().contains("1601"));
        for path in ["", "/a "] {
            let renamed = Change {
                path: Some(path.into()),
                ..Change::default()
            };
            assert!(one(renamed).is_err(), "{path:?}");
        }
    }

    #[test]
    fn filetime_round_trips_whole_seconds() {
        assert_eq!(filetime_to_unix(unix_to_filetime(0).unwrap()), 0);
        assert_eq!(unix_to_filetime(-FILETIME_TO_UNIX_SECS - 1), None);
    }
}
