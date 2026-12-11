//! Finding files by name, by walking a folder (the books library, a device's search).

use crate::device::{Device, Entry};
use serde::Serialize;

#[derive(Serialize)]
pub struct Matches {
    pub entries: Vec<Entry>,
    /// False when the search stopped early (too many results, or too long).
    pub complete: bool,
}

/// Whether `name` fits `pattern`, where * stands for any run of characters and ? for one. Both
/// already lowercased.
pub fn glob(pattern: &[char], name: &[char]) -> bool {
    match pattern.split_first() {
        None => name.is_empty(),
        Some(('*', rest)) => (0..=name.len()).any(|i| glob(rest, &name[i..])),
        Some(('?', rest)) => !name.is_empty() && glob(rest, &name[1..]),
        Some((c, rest)) => name.first() == Some(c) && glob(rest, &name[1..]),
    }
}

/// What `find_in` looks for in names.
pub enum Query {
    /// Contained in the name, any case.
    Has(String),
    /// A pattern with * and ?, lowercased.
    Glob(Vec<char>),
    /// As a filter box with find options takes it (`crate::find::NameFilter`).
    Filter(crate::find::NameFilter),
}

impl Query {
    /// Plain text, or a pattern when it has * or ?.
    pub fn text(query: &str) -> Self {
        let q = query.trim().to_lowercase();
        if q.contains('*') || q.contains('?') {
            Query::Glob(q.chars().collect())
        } else {
            Query::Has(q)
        }
    }

    pub fn fits(&self, name: &str) -> bool {
        match self {
            Query::Has(q) => name.to_lowercase().contains(q),
            Query::Glob(p) => glob(p, &name.to_lowercase().chars().collect::<Vec<_>>()),
            Query::Filter(f) => f.fits(name),
        }
    }
}

/// The filter's kinds: (label, the extensions of its files; "/" for folders).
pub const KINDS: &[(&str, &[&str])] = &[
    ("Any kind", &[]),
    ("Folders", &["/"]),
    (
        "Pictures",
        &[
            "jpg", "jpeg", "png", "gif", "webp", "bmp", "heic", "heif", "avif", "jxl", "svg",
            "tif", "tiff", "dng", "raw", "arw", "cr2", "cr3", "nef", "orf", "raf", "rw2",
        ],
    ),
    (
        "Videos",
        &["mp4", "m4v", "mov", "webm", "3gp", "mkv", "avi"],
    ),
    (
        "Audio",
        &[
            "mp3", "m4a", "aac", "wav", "flac", "ogg", "oga", "opus", "amr",
        ],
    ),
    (
        "Documents",
        &[
            "pdf", "doc", "docx", "odt", "rtf", "txt", "md", "xls", "xlsx", "ods", "csv", "ppt",
            "pptx", "odp", "pages", "numbers", "key",
        ],
    ),
    (
        "Books",
        &["epub", "mobi", "azw", "azw3", "fb2", "cbz", "cbr"],
    ),
    (
        "Archives",
        &["zip", "7z", "rar", "tar", "gz", "tgz", "bz2", "xz", "apk"],
    ),
];
const MB: u64 = 1024 * 1024;
/// The filter's sizes: (label, at least, under).
pub const SIZES: &[(&str, Option<u64>, Option<u64>)] = &[
    ("Any size", None, None),
    ("Under 1 MB", None, Some(MB)),
    ("1 to 100 MB", Some(MB), Some(100 * MB)),
    ("Over 100 MB", Some(100 * MB), None),
    ("Over 1 GB", Some(1024 * MB), None),
];
/// The filter's modified times: (label, days back; negative: older than that).
pub const TIMES: &[(&str, i64)] = &[
    ("Any time", 0),
    ("Today", 1),
    ("Past week", 7),
    ("Past month", 30),
    ("Past year", 365),
    ("Over a year ago", -365),
];

/// Whether `e` is of the kind, size and modified time chosen (indexes into `KINDS`, `SIZES` and
/// `TIMES`). A size or time is for files only. `now` in seconds.
pub fn narrowed_to(e: &Entry, (k, s, t): (usize, usize, usize), now: i64) -> bool {
    let exts = KINDS.get(k).map_or(&[][..], |x| x.1);
    let ext = e
        .name
        .rsplit_once('.')
        .map(|(_, x)| x.to_ascii_lowercase())
        .unwrap_or_default();
    let kind_ok = match exts {
        [] => true,
        ["/"] => e.dir,
        _ => !e.dir && exts.contains(&ext.as_str()),
    };
    if !kind_ok || (e.dir && s + t > 0) {
        return false;
    }
    let (_, min, max) = SIZES.get(s).copied().unwrap_or(("", None, None));
    let days = TIMES.get(t).map_or(0, |x| x.1);
    let day = 86_400;
    min.is_none_or(|m| e.size >= m)
        && max.is_none_or(|m| e.size < m)
        && (days <= 0 || e.mtime >= now - days * day)
        && (days >= 0 || e.mtime < now + days * day)
}

pub fn find_in(
    dev: &Device,
    dir: &str,
    query: &Query,
    hidden: bool,
    max: usize,
    time: std::time::Duration,
) -> Matches {
    find_where(dev, dir, |e| query.fits(&e.name), hidden, max, time)
}

/// As `find_in`, for the items `keep` takes: a name and a kind, size or date together, say, so
/// the first `max` found all fit every one of them.
pub fn find_where(
    dev: &Device,
    dir: &str,
    keep: impl Fn(&Entry) -> bool,
    hidden: bool,
    max: usize,
    time: std::time::Duration,
) -> Matches {
    let start = std::time::Instant::now();
    let mut out = vec![];
    let mut queue = std::collections::VecDeque::from([dir.to_string()]);
    while let Some(d) = queue.pop_front() {
        if out.len() >= max || start.elapsed() > time {
            return Matches {
                entries: out,
                complete: false,
            };
        }
        let Ok(mut items) = dev.listdir(&d) else {
            continue;
        };
        items.sort_by(|a, b| crate::device::name_order(&a.name, &b.name));
        for e in items {
            if !hidden && e.is_hidden() {
                continue;
            }
            if e.dir {
                queue.push_back(e.path.clone());
            }
            if out.len() < max && keep(&e) {
                out.push(e);
            }
        }
    }
    Matches {
        entries: out,
        complete: true,
    }
}
