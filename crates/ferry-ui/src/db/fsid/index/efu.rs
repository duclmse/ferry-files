//! Everything file lists (`.efu`), read into the same [`Index`] as `index.fsid`: `fs_protocol`
//! reads the CSV, and names, extensions and hidden files go by fsd's rules for the lists it
//! indexes (`fs-daemon/src/indexer/file_lists.rs`), so both kinds of file answer a query alike.

use super::{Build, DIR, Entry, HIDDEN, Index, LINK, NO_PARENT, START, UNKNOWN_SIZE};
use fs_protocol::{attrib, efu};
use std::collections::HashMap;

const WINDOWS_HIDDEN: u32 = 0x2;
const WINDOWS_REPARSE_POINT: u32 = 0x400;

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

pub fn read(bytes: Vec<u8>) -> Result<Index, String> {
    let len = bytes.len();
    let text = String::from_utf8(bytes)
        .map_err(|_| "That file list isn't UTF-8 text, as .efu files are.".to_string())?;
    let list = efu::parse(&text).map_err(|e| format!("Can't read that file list: {e}."))?;
    drop(text);
    if list.entries.len() >= NO_PARENT as usize {
        return Err("That file list has too many files to open.".into());
    }
    let mut out = Build::new()?;
    for e in &list.entries {
        out.tails(trimmed(&e.path).as_bytes())?;
    }
    let count = list.entries.len() as u32;
    out.entries(count)?;
    let mut tail_off = 0;
    let mut exts: Vec<String> = vec![];
    let mut numbers: HashMap<String, u32> = HashMap::new();
    for (i, e) in (0..).zip(&list.entries) {
        let path = trimmed(&e.path);
        let name_off = match path.rfind(['/', '\\']) {
            Some(i) if i + 1 < path.len() => i + 1,
            _ => 0,
        };
        let name = &path[name_off..];
        let windows = e.attributes.unwrap_or(0);
        let ext = match name.rsplit_once('.') {
            Some((stem, ext)) if !e.is_dir() && !stem.is_empty() => {
                *numbers.entry(ext.to_lowercase()).or_insert_with_key(|x| {
                    exts.push(x.clone());
                    exts.len() as u32
                })
            }
            _ => 0,
        };
        let mut flags = 0;
        for (flag, on) in [
            (DIR, e.is_dir()),
            (
                HIDDEN,
                windows & WINDOWS_HIDDEN != 0 || name.starts_with('.'),
            ),
            (LINK, windows & WINDOWS_REPARSE_POINT != 0),
        ] {
            if on {
                flags |= flag;
            }
        }
        let too_long = |_| "A path in that file list is too long.".to_string();
        let made = Entry {
            tail_off,
            tail_len: u32::try_from(path.len()).map_err(too_long)?,
            name_off: u32::try_from(name_off).map_err(too_long)?,
            parent: NO_PARENT,
            archive_len: 0,
            ext,
            size: e.size.unwrap_or(UNKNOWN_SIZE),
            mtime: e.mtime.unwrap_or(0),
            ctime: e.ctime.unwrap_or(0),
            attrib: attrib::from_windows(windows),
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
        exts,
        extra: HashMap::new(),
        meta: list
            .first_problem
            .map(|why| ("first_skipped_row".to_string(), why))
            .into_iter()
            .collect(),
        header: vec![
            ("file_bytes", len as i64),
            ("entries", live as i64),
            ("skipped_rows", list.skipped as i64),
        ],
        live,
        source: None,
        kept: Default::default(),
    })
}

/// `D:\Photos\` is `D:\Photos`, and `D:\` is `D:`, as fsd names them.
fn trimmed(path: &str) -> &str {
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
                (path, name, x.extension(&e), e.flags)
            })
            .collect();
        let row = |p: &str, n: &str, x, f| (p.to_string(), n.to_string(), x, f);
        assert_eq!(
            rows,
            [
                row(r"D:\Photos", "Photos", None, DIR),
                row(
                    r"D:\Photos\beach, 2024.JPG",
                    "beach, 2024.JPG",
                    Some("jpg"),
                    0
                ),
                row(
                    r#"D:\Photos\say "cheese".png"#,
                    r#"say "cheese".png"#,
                    Some("png"),
                    HIDDEN
                ),
                row("/home/é/.profile", ".profile", None, HIDDEN),
                row("C:", "C:", None, DIR | HIDDEN | LINK),
            ]
        );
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
