//! A folder's files: reading it (through ferry-core's `Device`, as the Tauri app does), sorting
//! it and the words shown for each file. Nothing here touches GPUI, so it's tested on its own.

use ferry_core::device::Device;
pub use ferry_core::device::Entry;
use std::cmp::Ordering;

/// What a folder's files are sorted by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortKey {
    Name,
    Kind,
    Date,
    Size,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sort {
    pub key: SortKey,
    pub down: bool,
}

impl Default for Sort {
    fn default() -> Self {
        Sort {
            key: SortKey::Name,
            down: false,
        }
    }
}

impl Sort {
    /// The sort after the column `key` is clicked: the other way round if it was already sorted
    /// by it, else by it, newest and largest first for dates and sizes.
    /// The sort by `key` picked from a menu: the same way round if it's sorted by it already,
    /// else as a first click on its column would.
    pub fn by(self, key: SortKey) -> Sort {
        if self.key == key {
            self
        } else {
            Sort {
                key,
                down: matches!(key, SortKey::Date | SortKey::Size),
            }
        }
    }

    pub fn clicked(self, key: SortKey) -> Sort {
        if self.key == key {
            Sort {
                key,
                down: !self.down,
            }
        } else {
            self.by(key)
        }
    }
}

/// The files in the folder `path` (an app path: see `ferry_core::platform`) on `dev`, unsorted,
/// without hidden ones (a leading dot, or marked hidden by the system).
pub fn read(dev: &Device, path: &str) -> Result<Vec<Entry>, String> {
    read_with(dev, path, false)
}

/// As `read`, with the hidden files too when `hidden`.
pub fn read_with(dev: &Device, path: &str, hidden: bool) -> Result<Vec<Entry>, String> {
    let mut list = dev.listdir(path).map_err(|e| e.to_string())?;
    list.retain(|e| hidden || !e.is_hidden());
    Ok(list)
}

/// Up to `count` of the folder's items from `offset`, and how many it has in all, sorted as
/// `sort` where the device can sort (an Everything or fsd server); other devices give the whole
/// folder at offset 0. The hidden files are dropped after, so a page can come back shorter.
pub fn read_page(
    dev: &Device,
    path: &str,
    hidden: bool,
    offset: u64,
    count: u64,
    sort: Sort,
) -> Result<Page, String> {
    let key = match sort.key {
        SortKey::Name => "name",
        SortKey::Kind => "kind",
        SortKey::Date => "date",
        SortKey::Size => "size",
    };
    let (mut list, total) = dev
        .listdir_page(path, offset, count, (key, !sort.down))
        .map_err(|e| e.to_string())?;
    let read = list.len() as u64;
    list.retain(|e| hidden || !e.is_hidden());
    Ok(Page {
        entries: list,
        read,
        total: total.max(offset + read),
    })
}

/// A page of a folder (`read_page`): its items, how many were read (hidden ones too, so the next
/// page starts after them), and how many the folder has.
pub struct Page {
    pub entries: Vec<Entry>,
    pub read: u64,
    pub total: u64,
}

/// Sorts folders first, then by `sort`, with names (ignoring case, numbers by value) breaking ties.
pub fn sort(entries: &mut [Entry], sort: Sort) {
    entries.sort_by(|a, b| {
        b.dir.cmp(&a.dir).then_with(|| {
            let by = match sort.key {
                SortKey::Name => Ordering::Equal,
                SortKey::Kind => kind(a).cmp(&kind(b)),
                SortKey::Date => a.mtime.cmp(&b.mtime),
                SortKey::Size => a.size.cmp(&b.size),
            }
            .then_with(|| natural(&a.name, &b.name));
            if sort.down {
                by.reverse()
            } else {
                by
            }
        })
    });
}

/// Compares names as people read them: case aside, and "file 9" before "file 10".
pub fn natural(a: &str, b: &str) -> Ordering {
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return a.cmp(b),
            (None, _) => return Ordering::Less,
            (_, None) => return Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let take = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut s = String::new();
                    while let Some(c) = it.peek().filter(|c| c.is_ascii_digit()) {
                        s.push(*c);
                        it.next();
                    }
                    s
                };
                let (m, n) = (take(&mut x), take(&mut y));
                let (m, n) = (m.trim_start_matches('0'), n.trim_start_matches('0'));
                let o = m.len().cmp(&n.len()).then_with(|| m.cmp(n));
                if o != Ordering::Equal {
                    return o;
                }
            }
            (Some(c), Some(d)) => {
                let o = c.to_lowercase().cmp(d.to_lowercase());
                if o != Ordering::Equal {
                    return o;
                }
                x.next();
                y.next();
            }
        }
    }
}

fn ext(name: &str) -> &str {
    match name.rsplit_once('.') {
        Some((stem, e)) if !stem.is_empty() => e,
        _ => "",
    }
}

/// The kind of file, in words: "Folder", or its extension ("JPG"), or "File".
pub fn kind(e: &Entry) -> String {
    if e.dir {
        return "Folder".into();
    }
    match ext(&e.name) {
        "" => "File".into(),
        x => x.to_uppercase(),
    }
}

/// A size in words, as the web view's UI writes it ("1.5 MB").
pub fn human_size(n: u64) -> String {
    let mut v = n as f64;
    for unit in ["B", "KB", "MB", "GB"] {
        if v < 1024.0 {
            return if unit == "B" {
                format!("{v:.0} B")
            } else {
                format!("{v:.1} {unit}")
            };
        }
        v /= 1024.0;
    }
    format!("{v:.1} TB")
}

/// When a file was last changed (`mtime`, seconds since 1970), in the computer's time zone; empty
/// when it isn't known.
pub fn date(mtime: i64) -> String {
    if mtime <= 0 {
        return String::new();
    }
    chrono::DateTime::from_timestamp(mtime, 0)
        .map(|t| {
            t.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str, size: u64, secs: i64) -> Entry {
        Entry {
            name: name.into(),
            path: format!("/{name}"),
            dir: false,
            size,
            mtime: secs,
            hidden: false,
        }
    }

    fn names(es: &[Entry]) -> Vec<&str> {
        es.iter().map(|e| e.name.as_str()).collect()
    }

    #[test]
    fn folders_come_first_and_numbers_sort_by_value() {
        let mut es = vec![
            file("file 10.txt", 1, 1),
            file("File 9.txt", 1, 1),
            Entry {
                dir: true,
                ..file("zebra", 0, 1)
            },
            file("apple.txt", 1, 1),
        ];
        sort(&mut es, Sort::default());
        assert_eq!(
            names(&es),
            ["zebra", "apple.txt", "File 9.txt", "file 10.txt"]
        );
    }

    #[test]
    fn a_second_click_turns_the_sort_round() {
        let s = Sort::default().clicked(SortKey::Size);
        assert_eq!(
            s,
            Sort {
                key: SortKey::Size,
                down: true
            }
        );
        let mut es = vec![file("a", 1, 1), file("b", 3, 1), file("c", 2, 1)];
        sort(&mut es, s);
        assert_eq!(names(&es), ["b", "c", "a"]);
        sort(&mut es, s.clicked(SortKey::Size));
        assert_eq!(names(&es), ["a", "c", "b"]);
    }

    #[test]
    fn picking_a_sort_from_the_menu_keeps_its_way_round() {
        let by_size_up = Sort {
            key: SortKey::Size,
            down: false,
        };
        assert_eq!(by_size_up.by(SortKey::Size), by_size_up);
        assert_eq!(
            by_size_up.by(SortKey::Date),
            Sort {
                key: SortKey::Date,
                down: true
            }
        );
        assert_eq!(by_size_up.by(SortKey::Name), Sort::default());
    }

    #[test]
    fn words_for_sizes_and_kinds() {
        assert_eq!(human_size(512), "512 B");
        assert_eq!(human_size(1536), "1.5 KB");
        assert_eq!(human_size(5 << 30), "5.0 GB");
        assert_eq!(kind(&file("photo.jpg", 0, 0)), "JPG");
        assert_eq!(kind(&file(".bashrc", 0, 0)), "File");
        assert_eq!(kind(&file("README", 0, 0)), "File");
    }

    #[test]
    fn reads_a_folder_without_hidden_files() {
        let dir = std::env::temp_dir().join(format!("ferry-gpui-test-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("inner")).unwrap();
        std::fs::write(dir.join("a.txt"), b"hello").unwrap();
        std::fs::write(dir.join(".hidden"), b"").unwrap();
        let dev = Device::new(Box::new(ferry_core::local::Local));
        let at = ferry_core::platform::app_path(&dir);
        let mut es = read(&dev, &at).unwrap();
        sort(&mut es, Sort::default());
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(names(&es), ["inner", "a.txt"]);
        assert!(es[0].dir);
        assert_eq!(es[1].size, 5);
        assert_eq!(es[1].path, format!("{at}/a.txt"));
        assert!(read(&dev, &at).is_err());
    }

    #[test]
    fn a_folder_that_cant_page_comes_whole() {
        let dir = std::env::temp_dir().join(format!("ferry-gpui-page-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for n in ["a", "b", ".c"] {
            std::fs::write(dir.join(n), b"").unwrap();
        }
        let dev = Device::new(Box::new(ferry_core::local::Local));
        let at = ferry_core::platform::app_path(&dir);
        let p = read_page(&dev, &at, false, 0, 2, Sort::default()).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        // The computer lists everything at once: all read, nothing more to load.
        assert_eq!((p.read, p.total), (3, 3));
        assert_eq!(p.entries.len(), 2);
    }
}
