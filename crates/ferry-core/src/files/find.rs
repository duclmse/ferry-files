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
        &[
            "zip", "7z", "rar", "tar", "gz", "tgz", "bz2", "xz", "zst", "tzst", "apk",
        ],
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

/// fsd's query for a folder search of `q` with the find options `o` and the kind, size and date
/// `narrow`, the folder aside (`fsd::find_under`): it only narrows what fsd sends, as
/// `Query::fits` and `narrowed_to` still decide, so a term fsd can't take is left out. None when
/// `q` has a character fsd's syntax reads as its own (`| ! < > " :`), which would have it find
/// less than the walk: the folder is walked then.
pub fn fsd_text(
    q: &str,
    o: crate::find::FindOpts,
    (k, s, _): (usize, usize, usize),
) -> Option<String> {
    let q = q.trim();
    if !o.regex && q.contains(['|', '!', '<', '>', '"', ':']) {
        return None;
    }
    let mut terms = vec![if o == Default::default() {
        q.to_string()
    } else {
        crate::fsd_query::fsd_query(q, o)
    }];
    match KINDS.get(k).map_or(&[][..], |x| x.1) {
        [] => {}
        ["/"] => terms.push("folder:".into()),
        exts => terms.push(format!("file: ext:{}", exts.join(";"))),
    }
    match SIZES.get(s) {
        Some((_, Some(min), _)) => terms.push(format!("file: size:>={min}")),
        Some((_, None, Some(_))) => terms.push("file:".into()),
        _ => {}
    }
    Some(
        terms
            .into_iter()
            .filter(|t| !t.is_empty())
            .collect::<Vec<_>>()
            .join(" "),
    )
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
    stop: impl Fn() -> bool + Sync,
) -> crate::device::Result<Walked> {
    use rayon::prelude::*;
    let mut out = Walked {
        entries: vec![],
        stopped: false,
        unread: 0,
    };
    // The computer's folders are listed several at once, and looked at in their order: 170,000
    // items took 1.3 s one folder at a time, and 0.5 s this way. A few at first, as the nearest
    // may be all that's asked for. Another device takes one thing at a time.
    let together = dev.kind() == "pc" && !crate::inside::is_inside(dir);
    let mut some = if together { 8 } else { 1 };
    let look = |(d, depth): &(String, usize)| {
        if stop() {
            return None;
        }
        Some(dev.listdir(d).map(|mut items| {
            items.retain(|e| how.hidden || !e.is_hidden());
            items.sort_by(|a, b| crate::device::name_order(&a.name, &b.name));
            let deeper = how.depth.is_none_or(|n| *depth < n);
            let into = |e: &Entry| e.dir && deeper && (how.links || !is_link(dev, &e.path));
            let items = items.into_iter().map(|e| (into(&e), e));
            items.collect::<Vec<_>>()
        }))
    };
    let mut queue = std::collections::VecDeque::from([(dir.to_string(), 1)]);
    while !queue.is_empty() {
        let next: Vec<(String, usize)> = queue.drain(..some.min(queue.len())).collect();
        let listed: Vec<_> = match next.len() {
            1 => next.iter().map(look).collect(),
            _ => next.par_iter().map(look).collect(),
        };
        if together {
            some = (some * 2).min(256);
        }
        for ((_, depth), listed) in next.into_iter().zip(listed) {
            let items = match listed {
                None => {
                    out.stopped = true;
                    return Ok(out);
                }
                Some(Ok(items)) => items,
                Some(Err(e)) if depth == 1 => return Err(e),
                Some(Err(_)) => {
                    out.unread += 1;
                    continue;
                }
            };
            for (into, e) in items {
                if into {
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

#[cfg(test)]
mod fsd_text_tests {
    use super::fsd_text;
    use crate::find::FindOpts;

    #[test]
    fn the_filter_becomes_fsd_words() {
        let plain = FindOpts::default();
        assert_eq!(
            fsd_text(" ferr sh ", plain, (0, 0, 0)).as_deref(),
            Some("ferr sh")
        );
        assert_eq!(
            fsd_text("a", plain, (1, 0, 0)).as_deref(),
            Some("a folder:")
        );
        assert_eq!(
            fsd_text("a", plain, (3, 0, 0)).as_deref(),
            Some("a file: ext:mp4;m4v;mov;webm;3gp;mkv;avi")
        );
        assert_eq!(
            fsd_text("a", plain, (0, 3, 0)).as_deref(),
            Some(format!("a file: size:>={}", 100 * super::MB).as_str())
        );
        assert_eq!(fsd_text("a", plain, (0, 1, 0)).as_deref(), Some("a file:"));
        assert_eq!(fsd_text("", plain, (1, 0, 0)).as_deref(), Some("folder:"));
        // fsd would read these as its own syntax; the walk finds them as typed.
        for q in ["a|b", "!a", "a<b", "\"a\"", "c:"] {
            assert_eq!(fsd_text(q, plain, (0, 0, 0)), None, "{q}");
        }
    }
}

#[cfg(test)]
mod walk_tests {
    use super::{Walk, walk};
    use crate::device::{Device, Entry, name_order};
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// What `walk` should find: one folder at a time, the nearest first.
    fn plainly(dev: &Device, dir: &str) -> Vec<String> {
        let mut out = vec![];
        let mut queue = std::collections::VecDeque::from([dir.to_string()]);
        while let Some(d) = queue.pop_front() {
            let mut items = dev.listdir(&d).unwrap();
            items.sort_by(|a, b| name_order(&a.name, &b.name));
            for e in items {
                let link = std::fs::symlink_metadata(crate::platform::native(&e.path)).unwrap();
                if e.dir && !link.is_symlink() {
                    queue.push_back(e.path.clone());
                }
                out.push(e.path);
            }
        }
        out
    }

    #[test]
    fn folders_walked_together_are_found_in_order() {
        let root = tempfile::tempdir().unwrap();
        for d in 0..40 {
            let dir = root.path().join(format!("d{}/e{d}/f", d % 7));
            std::fs::create_dir_all(&dir).unwrap();
            for f in 0..5 {
                std::fs::write(dir.join(format!("{f}.txt")), "x").unwrap();
            }
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(root.path(), root.path().join("d3/round")).unwrap();
        let dev = Device::new(Box::new(crate::local::Local));
        let dir = crate::platform::app_path(root.path());
        let want = plainly(&dev, &dir);
        let how = |depth, max| Walk {
            hidden: true,
            links: false,
            depth,
            max,
        };
        let paths = |v: Vec<Entry>| v.into_iter().map(|e| e.path).collect::<Vec<_>>();
        let all = walk(&dev, &dir, &how(None, usize::MAX), |_| true, || false).unwrap();
        assert!(!all.stopped && all.unread == 0);
        assert_eq!(paths(all.entries), want);
        // No more than asked for are given, and they're the first.
        let some = walk(&dev, &dir, &how(None, 100), |_| true, || false).unwrap();
        assert!(some.stopped);
        assert_eq!(paths(some.entries), want[..100]);
        let near = walk(&dev, &dir, &how(Some(1), usize::MAX), |_| true, || false).unwrap();
        assert_eq!(near.entries.len(), 7);
        // Told to stop part of the way, it says so.
        let asked = AtomicUsize::new(0);
        let stop = || asked.fetch_add(1, Ordering::Relaxed) >= 20;
        let cut = walk(&dev, &dir, &how(None, usize::MAX), |_| true, stop).unwrap();
        assert!(cut.stopped);
        let got = paths(cut.entries);
        assert_eq!(got, want[..got.len()]);
        assert!(walk(&dev, "/no/such/folder", &how(None, 1), |_| true, || false).is_err());
    }
}
