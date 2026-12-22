//! Searching from a script: a folder and those inside it (`ferry.find`), the computer's or a
//! server's index (`ferry.search`), and a list of files shown as a search's results are
//! (`ferry.show`).

use super::*;
use crate::files::find::{walk, Query, Walk, KINDS};
use crate::find::{FindOpts, NameFilter};

/// The search a script's items are results of.
#[derive(Serialize, Clone, Debug)]
pub struct Searched {
    /// What was searched for, as typed.
    pub text: String,
    /// The folder searched, with those inside it; None for a search of everywhere.
    pub dir: Option<String>,
    /// Whether every result is listed, not only the first ones.
    pub complete: bool,
}

/// A list of files a script asked to show, on the device it ran on.
#[derive(Serialize, Clone, Debug)]
pub struct Shown {
    pub title: String,
    pub entries: Vec<Entry>,
}

pub(super) type Shows = Arc<Mutex<Vec<Shown>>>;

/// Items found when the script doesn't say how many, and the most it may ask for: each is a
/// table in the script's memory.
const FOUND: usize = 10_000;
const FOUND_MAX: usize = 100_000;
/// Items one list shows, and the lists (a tab each) a script may show.
const SHOWN_MAX: usize = 10_000;
const SHOWS_MAX: usize = 10;

const DAY: i64 = 86_400;

/// A script's names for `KINDS`, "file" besides.
const KIND_NAMES: &[(&str, &str)] = &[
    ("folder", "Folders"),
    ("picture", "Pictures"),
    ("video", "Videos"),
    ("sound", "Audio"),
    ("document", "Documents"),
    ("book", "Books"),
    ("archive", "Archives"),
];

const OPTIONS: &[&str] = &[
    "kind", "ext", "min_size", "max_size", "newer", "older", "case", "regex", "hidden", "depth",
    "max",
];

fn items(lua: &Lua, es: &[Entry]) -> mlua::Result<Table> {
    let t = lua.create_table_with_capacity(es.len(), 0)?;
    for (i, e) in es.iter().enumerate() {
        t.raw_set(i + 1, entry(lua, e)?)?;
    }
    Ok(t)
}

/// What option `name` was given, with an error that names it when it's the wrong kind of value.
fn opt<T: mlua::FromLua>(o: &Table, name: &str) -> mlua::Result<Option<T>> {
    o.get(name)
        .map_err(|_| fail(format!("The option “{name}” can't be that.")))
}

fn how_many(o: &Table) -> mlua::Result<usize> {
    match opt::<i64>(o, "max")? {
        None => Ok(FOUND),
        Some(n) if n < 1 => Err(fail("The option “max” is 1 or more.")),
        Some(n) => Ok((n as usize).min(FOUND_MAX)),
    }
}

/// What an item must be, besides its name.
struct Wanted {
    /// None for any, else folders (true) or files.
    dir: Option<bool>,
    /// Lowercase, without the dot; empty for any.
    exts: Vec<String>,
    min: Option<u64>,
    max: Option<u64>,
    /// Changed since, and not since, in seconds since 1970.
    since: Option<i64>,
    until: Option<i64>,
}

impl Wanted {
    fn read(o: &Table) -> mlua::Result<Self> {
        let (mut dir, mut exts) = (None, vec![]);
        if let Some(kind) = opt::<String>(o, "kind")? {
            if kind == "file" {
                dir = Some(false);
            } else {
                let label = KIND_NAMES.iter().find(|k| k.0 == kind).ok_or_else(|| {
                    let names: Vec<_> = KIND_NAMES.iter().map(|k| k.0).collect();
                    fail(format!(
                        "There's no kind “{kind}”, only file, {}.",
                        names.join(", ")
                    ))
                })?;
                dir = Some(kind == "folder");
                if kind != "folder" {
                    let of = KINDS
                        .iter()
                        .find(|k| k.0 == label.1)
                        .map_or(&[][..], |k| k.1);
                    exts.extend(of.iter().map(|x| x.to_string()));
                }
            }
        }
        match o.get::<Value>("ext")? {
            Value::Nil => {}
            v => {
                let asked: Vec<String> = paths(v, "The option “ext”")?
                    .iter()
                    .map(|x| x.trim_start_matches('.').to_ascii_lowercase())
                    .collect();
                if asked.iter().all(|x| x.is_empty()) {
                    return Err(fail("The option “ext” needs an extension, like \"jpg\"."));
                }
                if dir == Some(true) {
                    return Err(fail("A folder has no “ext”: leave out that or the kind."));
                }
                dir = Some(false);
                // With a kind as well, both must fit.
                if !exts.is_empty() {
                    exts.retain(|x| asked.contains(x));
                    if exts.is_empty() {
                        return Err(fail("No file of that kind has that “ext”."));
                    }
                } else {
                    exts = asked;
                }
            }
        }
        let now = chrono::Utc::now().timestamp();
        let ago = |name: &str| -> mlua::Result<Option<i64>> {
            match opt::<f64>(o, name)? {
                None => Ok(None),
                Some(d) if d >= 0. && d.is_finite() => Ok(Some(now - (d * DAY as f64) as i64)),
                Some(_) => Err(fail(format!("The option “{name}” is a number of days."))),
            }
        };
        Ok(Wanted {
            dir,
            exts,
            min: opt(o, "min_size")?,
            max: opt(o, "max_size")?,
            since: ago("newer")?,
            until: ago("older")?,
        })
    }

    /// fsd's query for `name` with these, the folder aside: it only narrows what fsd sends
    /// (`fits` decides). None when the name has a character fsd reads as its own syntax.
    #[cfg(feature = "fsd")]
    fn fsd_text(&self, name: &str, o: FindOpts) -> Option<String> {
        let mut text = crate::files::find::fsd_text(name, o, (0, 0, 0))?;
        let mut add = |t: &str| {
            if !text.is_empty() {
                text.push(' ');
            }
            text.push_str(t);
        };
        match self.dir {
            Some(true) => add("folder:"),
            Some(false) => add("file:"),
            None => {}
        }
        if !self.exts.is_empty() && self.exts.iter().all(|x| !x.contains([';', '"', ' '])) {
            add(&format!("ext:{}", self.exts.join(";")));
        }
        Some(text)
    }

    fn fits(&self, e: &Entry) -> bool {
        if self.dir.is_some_and(|d| d != e.dir) {
            return false;
        }
        let about_files = self.min.is_some()
            || self.max.is_some()
            || self.since.is_some()
            || self.until.is_some();
        if e.dir && about_files {
            return false;
        }
        let ext = || {
            e.name
                .rsplit_once('.')
                .map(|(_, x)| x.to_ascii_lowercase())
                .unwrap_or_default()
        };
        (self.exts.is_empty() || self.exts.contains(&ext()))
            && self.min.is_none_or(|n| e.size >= n)
            && self.max.is_none_or(|n| e.size <= n)
            && self.since.is_none_or(|t| e.mtime >= t)
            && self.until.is_none_or(|t| e.mtime < t)
    }
}

/// Whether anything from `dir` down to `path` has a dot name: what a walk wouldn't go into, in
/// results from an index.
fn in_hidden(dir: &str, path: &str) -> bool {
    path.strip_prefix(dir.trim_end_matches('/'))
        .unwrap_or(path)
        .split('/')
        .any(|p| p.starts_with('.'))
}

/// `ferry.find(dir, name, options)`: the items in `dir` and the folders inside it, and whether
/// that's all of them.
fn find(
    dev: &Device,
    dir: &str,
    name: Option<String>,
    o: &Table,
    stop: &AtomicBool,
) -> mlua::Result<(Vec<Entry>, bool)> {
    only(o, OPTIONS)?;
    match dev.stat(dir).map_err(fail)? {
        Some(e) if e.dir => {}
        Some(_) => return Err(fail(format!("{dir} isn't a folder."))),
        None => return Err(fail(format!("No such folder: {dir}"))),
    }
    let name = name.unwrap_or_default();
    let opts = FindOpts {
        case: opt(o, "case")?.unwrap_or(false),
        regex: opt(o, "regex")?.unwrap_or(false),
        word: false,
    };
    let query = match name.trim() {
        "" => None,
        _ if opts == FindOpts::default() => Some(Query::text(&name)),
        _ => Some(Query::Filter(
            NameFilter::new(&name, opts).map_err(|e| fail(format!("Not a pattern: {e}")))?,
        )),
    };
    let wanted = Wanted::read(o)?;
    let depth = match opt::<i64>(o, "depth")? {
        None => None,
        Some(n) if n >= 1 => Some(n as usize),
        Some(_) => return Err(fail("The option “depth” is 1 or more.")),
    };
    let how = Walk {
        hidden: opt(o, "hidden")?.unwrap_or(false),
        links: false,
        depth,
        max: how_many(o)?,
    };
    let keep = |e: &Entry| query.as_ref().is_none_or(|q| q.fits(&e.name)) && wanted.fits(e);
    // A server with an index is asked first. When the answer is only part of it, the folders are
    // walked instead: what was left out may be what fits the other options.
    if query.is_some() && how.depth.is_none() {
        if let Some(r) = dev.search(dir, &name, opts.regex, opts.case, false, how.max) {
            let (mut es, all) = r.map_err(fail)?;
            if all {
                es.retain(|e| keep(e) && (how.hidden || !(e.hidden || in_hidden(dir, &e.path))));
                return Ok((es, true));
            }
        }
    }
    #[cfg(feature = "fsd")]
    if let Some(text) = wanted
        .fsd_text(&name, opts)
        .filter(|_| how.depth.is_none() && dev.kind() == "pc" && !crate::inside::is_inside(dir))
    {
        if let Some(u) =
            crate::fsd::find_under(dir, &text, how.hidden, keep, how.max, FROM_INDEX_TIME)
        {
            stopped(stop).map_err(fail)?;
            return Ok((u.entries, u.complete));
        }
    }
    let w = walk(dev, dir, &how, keep, || stop.load(Ordering::Relaxed)).map_err(fail)?;
    stopped(stop).map_err(fail)?;
    Ok((w.entries, !w.stopped && w.unread == 0))
}

/// How long `ferry.find` waits for fsd's index before giving what it has.
#[cfg(feature = "fsd")]
const FROM_INDEX_TIME: std::time::Duration = std::time::Duration::from_secs(30);

/// `ferry.search(query)`: what the index of the device has for `query`, in the index's own
/// syntax, and whether that's all of it.
fn search(
    dev: &Device,
    query: &str,
    max: usize,
    stop: &AtomicBool,
) -> mlua::Result<(Vec<Entry>, bool)> {
    if query.trim().is_empty() {
        return Err(fail("ferry.search needs something to search for."));
    }
    if let Some(r) = dev.search("/", query, false, false, true, max) {
        return r.map_err(fail);
    }
    if dev.kind() != "pc" {
        return Err(fail(format!(
            "{} has no index to search. Use ferry.find(folder, name), which looks through its folders.",
            dev.label()
        )));
    }
    everywhere(query, max, stop).map_err(fail)
}

/// What fsd finds on the computer, a page at a time, as it answers only so many at once.
#[cfg(feature = "fsd")]
pub(super) fn everywhere(
    query: &str,
    max: usize,
    stop: &AtomicBool,
) -> Result<(Vec<Entry>, bool), String> {
    const PAGE: usize = 1000;
    let (mut out, mut seen, mut offset) = (vec![], HashSet::new(), 0);
    loop {
        stopped(stop)?;
        let got = crate::fsd::find(query, offset, PAGE as u32)?;
        // A file added while it's read moves those after it to the next page, where the last one
        // comes again.
        out.extend(
            got.entries
                .into_iter()
                .filter(|e| seen.insert(e.path.clone())),
        );
        if out.len() > max {
            out.truncate(max);
            return Ok((out, false));
        }
        match got.next {
            Some(next) => offset = next,
            None => return Ok((out, true)),
        }
    }
}

#[cfg(not(feature = "fsd"))]
pub(super) fn everywhere(_: &str, _: usize, _: &AtomicBool) -> Result<(Vec<Entry>, bool), String> {
    Err("This build of Ferry can't search the whole computer. Use ferry.find(folder, name).".into())
}

/// What `ferry.show` was given: a list of paths, of items (as `ferry.list` and the searches
/// give), or both. What isn't there any more is left out.
fn listed(dev: &Device, list: &Table, stop: &AtomicBool) -> mlua::Result<Vec<Entry>> {
    let (mut out, mut seen) = (vec![], HashSet::new());
    for v in list.sequence_values::<Value>() {
        stopped(stop).map_err(fail)?;
        let path = match v? {
            Value::String(s) => s.to_str()?.to_string(),
            // Asked for again, as it may have been moved or changed since it was listed.
            Value::Table(t) => t
                .get::<String>("path")
                .map_err(|_| fail("ferry.show takes a list of paths, or of items."))?,
            _ => return Err(fail("ferry.show takes a list of paths, or of items.")),
        };
        if !seen.insert(path.clone()) {
            continue;
        }
        if out.len() >= SHOWN_MAX {
            return Err(fail(format!(
                "ferry.show shows up to {SHOWN_MAX} files in a list."
            )));
        }
        out.extend(dev.stat(&path).map_err(fail)?);
    }
    Ok(out)
}

/// Puts the searches, and `ferry.searched`, in the `ferry` table.
pub(super) fn add(
    lua: &Lua,
    t: &Table,
    on: &On,
    stop: &'static AtomicBool,
    shows: &Shows,
) -> mlua::Result<()> {
    if let Some(s) = &on.searched {
        let r = lua.create_table()?;
        r.set("text", s.text.as_str())?;
        r.set("dir", s.dir.as_deref())?;
        r.set("complete", s.complete)?;
        t.set("searched", r)?;
    }
    let d = on.dev.clone();
    t.set(
        "find",
        func(
            lua,
            move |lua, (dir, name, o): (String, Option<String>, Option<Table>)| {
                let o = o.map_or_else(|| lua.create_table(), Ok)?;
                let (es, all) = find(&d, &dir, name, &o, stop)?;
                Ok((items(lua, &es)?, all))
            },
        )?,
    )?;
    let d = on.dev.clone();
    t.set(
        "search",
        func(lua, move |lua, (query, o): (String, Option<Table>)| {
            let o = o.map_or_else(|| lua.create_table(), Ok)?;
            only(&o, &["max"])?;
            let (es, all) = search(&d, &query, how_many(&o)?, stop)?;
            Ok((items(lua, &es)?, all))
        })?,
    )?;
    let (d, shows) = (on.dev.clone(), shows.clone());
    t.set(
        "show",
        func(lua, move |_, (list, title): (Table, Option<String>)| {
            let title = title
                .map(|t| t.split_whitespace().collect::<Vec<_>>().join(" "))
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| "Found by a script".into());
            let entries = listed(&d, &list, stop)?;
            let n = entries.len();
            let mut shows = shows.lock().unwrap_or_else(|e| e.into_inner());
            if shows.len() >= SHOWS_MAX {
                return Err(fail(format!(
                    "A script can show up to {SHOWS_MAX} lists: put more files in each."
                )));
            }
            shows.push(Shown { title, entries });
            Ok(n)
        })?,
    )
}
