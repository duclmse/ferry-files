//! Everything file lists (`.efu`), read into the same [`Index`] as `index.fsid`: `fs_protocol`
//! reads the CSV. What's kept is what the list says, its Windows attributes as they are.

use super::{
    Build, DIR, Entry, Index, NO_ATTRIBUTES, NO_PARENT, SKIPPED, START, UNKNOWN_SIZE,
    last_separator,
};
use fs_protocol::efu;
use std::collections::HashMap;

/// Whether a file that starts with `start` may be a list: its first line names a Filename
/// column. Asked before reading it whole, as any file can be chosen.
pub fn looks_like(start: &[u8]) -> bool {
    debug_assert!(start.len() <= START);
    let line = start.split(|b| *b == b'\n').next().unwrap_or_default();
    let line = line.strip_prefix(b"\xef\xbb\xbf").unwrap_or(line);
    line.split(|b| *b == b',').any(|c| {
        let c = c.trim_ascii();
        let c = c.strip_prefix(b"\"").unwrap_or(c);
        let c = c.strip_suffix(b"\"").unwrap_or(c);
        c.trim_ascii().eq_ignore_ascii_case(b"filename")
    })
}

/// The rows of the list `bytes` is.
pub fn list(bytes: Vec<u8>) -> Result<efu::List, String> {
    let text = String::from_utf8(bytes)
        .map_err(|_| "That file list isn't UTF-8 text, as .efu files are.".to_string())?;
    let list = efu::parse(&text).map_err(|e| format!("Can't read that file list: {e}."))?;
    if list.entries.len() >= NO_PARENT as usize {
        return Err("That file list has too many files to open.".into());
    }
    Ok(list)
}

pub fn read(bytes: Vec<u8>) -> Result<Index, String> {
    let len = bytes.len();
    index(list(bytes)?, len)
}

/// The rows a list starts with, `bytes` being the first of a longer file.
pub fn read_start(mut bytes: Vec<u8>) -> Result<Index, String> {
    bytes.truncate(bytes.iter().rposition(|b| *b == b'\n').map_or(0, |k| k + 1));
    let len = bytes.len();
    let mut list = list(bytes)?;
    // A name can have a line end in it, and be cut there.
    list.entries.pop();
    index(list, len)
}

/// `list`, from `len` bytes, as an index.
fn index(list: efu::List, len: usize) -> Result<Index, String> {
    let mut out = Build::new()?;
    for e in &list.entries {
        out.tails(shown(&e.path).as_bytes())?;
    }
    let count = list.entries.len() as u32;
    out.entries(count)?;
    let mut tail_off = 0;
    for (i, e) in (0..).zip(&list.entries) {
        let path = shown(&e.path);
        let name_off = match last_separator(path) {
            Some(i) if i + 1 < path.len() => i + 1,
            _ => 0,
        };
        let mut flags = 0;
        if e.is_dir() {
            flags |= DIR;
        }
        if e.attributes.is_none() {
            flags |= NO_ATTRIBUTES;
        }
        let too_long = |_| "A path in that file list is too long.".to_string();
        let made = Entry {
            tail_off,
            tail_len: u32::try_from(path.len()).map_err(too_long)?,
            name_off: u32::try_from(name_off).map_err(too_long)?,
            parent: NO_PARENT,
            archive_len: 0,
            ext: 0,
            size: e.size.unwrap_or(UNKNOWN_SIZE),
            mtime: e.mtime.unwrap_or(0),
            ctime: e.ctime.unwrap_or(0),
            attrib: e.attributes.unwrap_or(0),
            generation: 0,
            flags,
        };
        out.entry(i, &made)?;
        tail_off += path.len() as u64;
    }
    let live = u64::from(count);
    Ok(Index {
        disk: out.finish()?,
        count,
        exts: vec![],
        extra: HashMap::new(),
        meta: list
            .first_problem
            .map(|why| ("first_skipped_row".to_string(), why))
            .into_iter()
            .collect(),
        header: vec![
            ("file_bytes", len as i64),
            ("entries", live as i64),
            (SKIPPED, list.skipped as i64),
        ],
        live,
        source: None,
        kept: Default::default(),
    })
}

/// `D:\Photos\` is `D:\Photos`, and a drive is as the list has it.
fn shown(path: &str) -> &str {
    match trimmed(path) {
        t if t.ends_with(':') => &path[..path.len().min(t.len() + 1)],
        t => t,
    }
}

/// `D:\Photos\` is `D:\Photos`, and `D:\` is `D:`, as fsd names them.
pub fn trimmed(path: &str) -> &str {
    let t = path.trim_end_matches(['/', '\\']);
    if t.is_empty() {
        &path[..path.len().min(1)]
    } else {
        t
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::db::fsid::index::{Reader, tests::open};

    // As Everything writes it.
    const LIST: &str = "\u{feff}Filename,Size,Date Modified,Date Created,Attributes\r\n\
\"D:\\Photos\\\",,133400000000000000,133300000000000000,16\r\n\
\"D:\\Photos\\beach, 2024.JPG\",2048,133400000000000000,,32\r\n\
\"D:\\Photos\\say \"\"cheese\"\".png\",,,,2\r\n\
\"D:\\Photos\\bad.png\",lots,,,\r\n\
\"/home/é/.profile\",7,,,\r\n\
\"C:\\\",,,,1046\r\n";

    pub fn sample() -> Index {
        open(LIST.as_bytes()).unwrap()
    }

    #[test]
    fn a_list_reads_as_an_index() {
        let x = sample();
        let r = &mut Reader::new();
        let rows: Vec<_> = (0..x.count)
            .map(|i| {
                let e = x.get(r, i).unwrap().unwrap();
                let (path, name) = (x.path(r, &e).unwrap(), x.name(r, i, &e).unwrap());
                (path, name, e.attrib, e.flags)
            })
            .collect();
        let row = |p: &str, n: &str, a, f| (p.to_string(), n.to_string(), a, f);
        assert_eq!(
            rows,
            [
                row(r"D:\Photos", "Photos", 16, DIR),
                row(r"D:\Photos\beach, 2024.JPG", "beach, 2024.JPG", 32, 0),
                row(r#"D:\Photos\say "cheese".png"#, r#"say "cheese".png"#, 2, 0),
                row("/home/é/.profile", ".profile", 0, NO_ATTRIBUTES),
                row(r"C:\", r"C:\", 1046, DIR),
            ]
        );
        assert!(x.is_list());
        assert!(x.header.contains(&("skipped_rows", 1)));
        assert!(x.meta[0].1.starts_with("line 5: size"));
    }

    #[test]
    fn only_a_list_is_taken_for_one() {
        assert!(looks_like(b"attributes, \"FileName\" ,Size"));
        assert!(!looks_like(b"Name,Size\nFilename"));
        assert!(!looks_like(b"\0\0\0"));
        assert!(open(b"Filename\n\xff\n").err().unwrap().contains("UTF-8"));
        // An empty list is a list.
        assert_eq!(open(b"Filename,Size\r\n").unwrap().len(), 0);
    }
}
