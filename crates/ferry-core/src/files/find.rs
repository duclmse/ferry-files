//! Finding files by name, by walking a folder (a device's search).

use crate::device::{Device, Entry};
use serde::Serialize;

#[derive(Serialize)]
pub struct Matches {
    pub entries: Vec<Entry>,
    /// False when the search stopped early (too many results, or too long).
    pub complete: bool,
}

pub use ferry_logic::find::glob;

/// What a search looks for in names.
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

/// How `walk` goes through a folder.
pub struct Walk {
    /// Takes hidden items, and goes into hidden folders.
    pub hidden: bool,
    /// Goes into folders that are links on the computer: one may lead back to a folder above it,
    /// so only a walk that stops by itself should.
    pub links: bool,
    /// How many folders down: 1 for `dir`'s own items alone. None for all the way.
    pub depth: Option<usize>,
    /// How many items to find.
    pub max: usize,
}

/// What `walk` found, and what it left out.
pub struct Walked {
    pub entries: Vec<Entry>,
    /// Stopped early: there were more than `max`, or it was told to stop.
    pub stopped: bool,
    /// Folders that couldn't be listed.
    pub unread: usize,
}

/// The items under `dir` that `keep` takes, the nearest first, until `stop` says so. Err when
/// `dir` itself can't be listed. Slow: it walks the folder.
pub fn walk(
    dev: &Device,
    dir: &str,
    how: &Walk,
    keep: impl Fn(&Entry) -> bool,
    stop: impl Fn() -> bool,
) -> crate::device::Result<Walked> {
    let mut out = Walked {
        entries: vec![],
        stopped: false,
        unread: 0,
    };
    let mut queue = std::collections::VecDeque::from([(dir.to_string(), 1)]);
    while let Some((d, depth)) = queue.pop_front() {
        if stop() {
            out.stopped = true;
            break;
        }
        let mut items = match dev.listdir(&d) {
            Ok(items) => items,
            Err(e) if depth == 1 => return Err(e),
            Err(_) => {
                out.unread += 1;
                continue;
            }
        };
        items.sort_by(|a, b| crate::device::name_order(&a.name, &b.name));
        for e in items {
            if !how.hidden && e.is_hidden() {
                continue;
            }
            if e.dir && how.depth.is_none_or(|n| depth < n) && (how.links || !is_link(dev, &e.path))
            {
                queue.push_back((e.path.clone(), depth + 1));
            }
            if keep(&e) {
                if out.entries.len() >= how.max {
                    out.stopped = true;
                    return Ok(out);
                }
                out.entries.push(e);
            }
        }
    }
    Ok(out)
}

/// Whether the folder at `path` is a link to it, which only the computer can say.
fn is_link(dev: &Device, path: &str) -> bool {
    dev.kind() == "pc"
        && !crate::inside::is_inside(path)
        && std::fs::symlink_metadata(crate::platform::native(path)).is_ok_and(|m| m.is_symlink())
}

/// The items under `dir` that `keep` takes, the nearest first: a name and a kind, size or date
/// together, say, so the first `max` found all fit every one of them. Slow: it walks the folder.
pub fn find_where(
    dev: &Device,
    dir: &str,
    keep: impl Fn(&Entry) -> bool,
    hidden: bool,
    max: usize,
    time: std::time::Duration,
) -> Matches {
    let start = std::time::Instant::now();
    let how = Walk {
        hidden,
        links: true,
        depth: None,
        max,
    };
    match walk(dev, dir, &how, keep, || start.elapsed() > time) {
        Ok(w) => Matches {
            entries: w.entries,
            complete: !w.stopped,
        },
        Err(_) => Matches {
            entries: vec![],
            complete: true,
        },
    }
}
