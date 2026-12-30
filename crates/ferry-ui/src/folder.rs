//! A folder's files: reading it (through ferry-core's `Device`), sorting it and the words shown for
//! each file. Nothing here touches GPUI, so it's tested on its own.

pub use ferry_core::device::Entry;
use ferry_core::device::{Device, natural_lower};
use std::cmp::Ordering;

/// What a folder's files are sorted by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortKey {
    Name,
    Kind,
    Date,
    Size,
    /// By name here; the pane puts them by their tags, which an item doesn't hold.
    Tags,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sort {
    pub key: SortKey,
    pub down: bool,
    /// What those the same by `key` are sorted by, before their names, and whether from the
    /// last: a column Shift+clicked.
    pub then: Option<(SortKey, bool)>,
}

impl Default for Sort {
    fn default() -> Self {
        Sort {
            key: SortKey::Name,
            down: false,
            then: None,
        }
    }
}

/// Whether a first click on the column `key` sorts from the last: the newest and the largest.
fn starts_down(key: SortKey) -> bool {
    matches!(key, SortKey::Date | SortKey::Size)
}

impl Sort {
    /// The sort by `key` picked from a menu: the same way round if it's sorted by it already,
    /// else as a first click on its column would.
    pub fn by(self, key: SortKey) -> Sort {
        if self.key == key {
            self
        } else {
            Sort {
                key,
                down: starts_down(key),
                then: None,
            }
        }
    }

    /// The sort after the column `key` is clicked: the other way round if it was already sorted
    /// by it, else by it alone, newest and largest first for dates and sizes.
    pub fn clicked(self, key: SortKey) -> Sort {
        if self.key == key {
            Sort {
                down: !self.down,
                ..self
            }
        } else {
            self.by(key)
        }
    }

    /// The sort after the column `key` is Shift+clicked: by it among those the same by the
    /// first, the other way round if it was already. Tags can only come first, as the pane sorts
    /// by them.
    pub fn shift_clicked(self, key: SortKey) -> Sort {
        if self.key == key || key == SortKey::Tags {
            return self.clicked(key);
        }
        let down = match self.then {
            Some((k, down)) if k == key => !down,
            _ => starts_down(key),
        };
        Sort {
            then: Some((key, down)),
            ..self
        }
    }

    /// Whether `key` is one of the two sorted by.
    fn has(self, key: SortKey) -> bool {
        self.key == key || self.then.is_some_and(|(k, _)| k == key)
    }
}

/// The files in the folder `path` (an app path: see `ferry_core::platform`) on `dev`, unsorted,
/// with the hidden ones (a leading dot, or marked hidden by the system) only when `hidden`.
pub fn read_with(dev: &Device, path: &str, hidden: bool) -> Result<Vec<Entry>, String> {
    let mut list = dev.listdir(path).map_err(|e| e.to_string())?;
    list.retain(|e| hidden || !e.is_hidden());
    Ok(list)
}

/// How many folders, each the only item of the one before, a tree opens at once: a link back to
/// a folder above it would go on for ever.
const DOWN: usize = 32;

/// The folder that's the only item of one listed as `items`: a tree joins the two on one row.
/// A file alone in its folder keeps a row of its own.
pub fn only(items: &[Entry]) -> Option<&Entry> {
    match items {
        [one] if one.dir => Some(one),
        _ => None,
    }
}

/// The folder `path` as `read` lists it, and while its only item is a folder, that one too, as a
/// tree shows them on one row. One that can't be read ends it; only `path`'s own error is given.
#[allow(clippy::type_complexity)]
pub fn read_down(
    path: &str,
    read: impl Fn(&str) -> Result<Vec<Entry>, String>,
) -> Result<Vec<(String, Vec<Entry>)>, String> {
    let mut out = vec![(path.to_string(), read(path)?)];
    while out.len() < DOWN
        && let Some(e) = out.last().and_then(|(_, es)| only(es))
        && let Ok(es) = read(&e.path)
    {
        out.push((e.path.clone(), es));
    }
    Ok(out)
}

/// Between two names joined on a tree's row: the separator with a thin space on either side, so
/// the names stand apart. Only shown, never part of a path.
pub const BETWEEN: &str = "\u{2009}/\u{2009}";

/// The names of the folders joined in front of an item's on its row in a tree, as shown: "a / b / ".
pub fn over_names(over: &[Entry]) -> String {
    over.iter().map(|e| e.name.clone() + BETWEEN).collect()
}

/// What's before and after the name of `path` on the row of `e`, joined with the folders `over`,
/// when it's one of them: "a / " and " / c" for "b" of "a / b / c".
pub fn around(over: &[Entry], e: &Entry, path: &str) -> Option<(String, String)> {
    if e.path == path {
        return Some((over_names(over), String::new()));
    }
    let k = over.iter().position(|o| o.path == path)?;
    let after = format!("{BETWEEN}{}{}", over_names(&over[k + 1..]), e.name);
    Some((over_names(&over[..k]), after))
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
        SortKey::Name | SortKey::Tags => "name",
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

/// The places in `entries` of the files whose paths are in `chosen`: what stays selected when
/// the list is made again. One pass over the list, whatever the number picked.
pub fn restore_selection(
    entries: &[Entry],
    chosen: &std::collections::HashSet<String>,
) -> std::collections::BTreeSet<usize> {
    if chosen.is_empty() {
        return Default::default();
    }
    entries
        .iter()
        .enumerate()
        .filter(|(_, e)| chosen.contains(&e.path))
        .map(|(i, _)| i)
        .collect()
}

/// `es` without the items in a folder, or an open archive, that is among them too.
pub fn outermost(es: Vec<Entry>) -> Vec<Entry> {
    let folders: std::collections::HashSet<String> = es.iter().filter_map(opens_as).collect();
    let inside = |path: &str| {
        path.match_indices('/')
            .any(|(k, _)| folders.contains(&path[..k]))
    };
    let keep: Vec<bool> = es.iter().map(|e| !inside(&e.path)).collect();
    es.into_iter()
        .zip(keep)
        .filter_map(|(e, keep)| keep.then_some(e))
        .collect()
}

/// What one file is compared by, worked out once: sorting compares each file many times, and
/// lowercasing the name or writing out the kind each time was most of its cost.
struct SortKeyed {
    dir: bool,
    lower: String,
    /// The kind in words; only when `kinds`, for a sort by kind.
    kind: String,
}

impl SortKeyed {
    fn of(e: &Entry, kinds: bool) -> Self {
        SortKeyed {
            dir: e.dir,
            lower: e.name.to_lowercase(),
            kind: if kinds { kind(e) } else { String::new() },
        }
    }
}

fn compare_keyed(a: (&SortKeyed, &Entry), b: (&SortKeyed, &Entry), sort: Sort) -> Ordering {
    let way = |o: Ordering, down: bool| if down { o.reverse() } else { o };
    let names = || natural_lower(&a.0.lower, &b.0.lower);
    let by = |key| match key {
        SortKey::Name | SortKey::Tags => Ordering::Equal,
        SortKey::Kind => a.0.kind.cmp(&b.0.kind),
        SortKey::Date => a.1.mtime.cmp(&b.1.mtime),
        SortKey::Size => a.1.size.cmp(&b.1.size),
    };
    b.0.dir
        .cmp(&a.0.dir)
        .then_with(|| way(by(sort.key), sort.down))
        .then_with(|| match sort.then {
            // Names that differ leave nothing for a second column to tell apart.
            Some(_) if sort.key == SortKey::Name => way(names(), sort.down),
            _ => Ordering::Equal,
        })
        .then_with(|| match sort.then {
            Some((SortKey::Name, down)) => way(names(), down),
            Some((key, down)) => way(by(key), down),
            None => Ordering::Equal,
        })
        .then_with(|| way(names().then_with(|| a.1.name.cmp(&b.1.name)), sort.down))
}

/// How `a` and `b` stand in a list sorted by `sort` (folders first, then by `sort`, with names
/// breaking ties). For one pair; `sort` is for many.
pub fn compare(a: &Entry, b: &Entry, sort: Sort) -> Ordering {
    let kinds = sort.has(SortKey::Kind);
    let (ka, kb) = (SortKeyed::of(a, kinds), SortKeyed::of(b, kinds));
    compare_keyed((&ka, a), (&kb, b), sort)
}

/// From this many items, a sort that compares names runs on every core: 100,000 names took 77 ms
/// on one and 22 ms on all (an M-series Mac), 10,000 took 4.6 and 1.9. Dates and sizes compare too
/// fast to gain anything.
const SORT_TOGETHER: usize = 10_000;

/// Sorts folders first, then by `sort`, with names (ignoring case, numbers by value) breaking ties.
pub fn sort(entries: &mut [Entry], sort: Sort) {
    if entries.len() < 2 {
        return;
    }
    let mut order: Vec<usize> = (0..entries.len()).collect();
    let kinds = sort.has(SortKey::Kind);
    if entries.len() >= SORT_TOGETHER && (kinds || sort.has(SortKey::Name)) {
        use rayon::prelude::*;
        let keys: Vec<SortKeyed> = entries
            .par_iter()
            .map(|e| SortKeyed::of(e, kinds))
            .collect();
        let es = &*entries;
        order.par_sort_by(|&i, &j| compare_keyed((&keys[i], &es[i]), (&keys[j], &es[j]), sort));
    } else {
        let keys: Vec<SortKeyed> = entries.iter().map(|e| SortKeyed::of(e, kinds)).collect();
        order.sort_by(|&i, &j| {
            compare_keyed((&keys[i], &entries[i]), (&keys[j], &entries[j]), sort)
        });
    }
    // Put the files in that order, moving each once.
    let mut taken: Vec<Option<Entry>> = entries
        .iter_mut()
        .map(|e| Some(std::mem::take(e)))
        .collect();
    for (slot, i) in entries.iter_mut().zip(order) {
        *slot = taken[i].take().unwrap_or_default();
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

/// A size in words ("1.5 MB").
/// "just now", "5 min ago", "3 h ago", then the date.
pub fn ago(secs: i64) -> String {
    let d = chrono::Utc::now().timestamp() - secs;
    match d {
        ..60 => "just now".into(),
        60..3600 => format!("{} min ago", d / 60),
        3600..86_400 => format!("{} h ago", d / 3600),
        _ => date(secs),
    }
}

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

/// What the list's headings go by: nothing, or a column.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Group {
    #[default]
    None,
    Name,
    Kind,
    Date,
    Size,
    /// By the pane (`folder::group_by`), as an item doesn't hold its tags.
    Tags,
}

impl Group {
    pub const ALL: [Group; 6] = [
        Group::None,
        Group::Name,
        Group::Kind,
        Group::Date,
        Group::Size,
        Group::Tags,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Group::None => "None",
            Group::Name => "Name",
            Group::Kind => "Kind",
            Group::Date => "Modified",
            Group::Size => "Size",
            Group::Tags => "Tags",
        }
    }

    /// The group `e` is in, `now` being the time: its place among the groups, and its heading.
    pub fn of(self, e: &Entry, now: chrono::DateTime<chrono::Local>) -> (u32, String) {
        match self {
            Group::None | Group::Tags => (0, String::new()),
            Group::Name => match e
                .name
                .chars()
                .next()
                .map(|c| c.to_uppercase().next().unwrap_or(c))
            {
                Some(c) if c.is_alphabetic() => (c as u32 + 1, c.to_string()),
                _ => (0, "0–9 and others".into()),
            },
            Group::Kind if e.dir => (0, "Folders".into()),
            Group::Kind => (1, kind(e)),
            Group::Date => date_group(e.mtime, now),
            Group::Size if e.dir => (0, "Folders".into()),
            Group::Size => {
                const KB: u64 = 1024;
                const BOUNDS: [(u64, &str); 6] = [
                    (1, "Empty"),
                    (16 * KB, "Tiny (under 16 KB)"),
                    (KB * KB, "Small (under 1 MB)"),
                    (128 * KB * KB, "Medium (under 128 MB)"),
                    (KB * KB * KB, "Large (under 1 GB)"),
                    (u64::MAX, "Huge (1 GB and over)"),
                ];
                let i = BOUNDS
                    .iter()
                    .position(|(b, _)| e.size < *b)
                    .unwrap_or(BOUNDS.len() - 1);
                (i as u32 + 1, BOUNDS[i].1.into())
            }
        }
    }
}

/// The group of a file changed at `mtime` (seconds), `now` being the time: newest first.
fn date_group(mtime: i64, now: chrono::DateTime<chrono::Local>) -> (u32, String) {
    use chrono::{Datelike, TimeZone};
    const DAY: i64 = 86_400;
    if mtime <= 0 {
        return (9, "No date".into());
    }
    let secs = now.timestamp();
    let midnight = now
        .date_naive()
        .and_hms_opt(0, 0, 0)
        .and_then(|t| chrono::Local.from_local_datetime(&t).earliest())
        .map_or(secs, |t| t.timestamp());
    let year_start = chrono::Local
        .with_ymd_and_hms(now.year(), 1, 1, 0, 0, 0)
        .earliest()
        .map_or(0, |t| t.timestamp());
    match mtime {
        t if t > secs => (0, "Later than now".into()),
        t if t >= midnight => (1, "Today".into()),
        t if t >= midnight - DAY => (2, "Yesterday".into()),
        t if t >= midnight - 6 * DAY => (3, "Last 7 days".into()),
        t if t >= midnight - 29 * DAY => (4, "Last 30 days".into()),
        t if t >= year_start => (5, "Earlier this year".into()),
        t => {
            let y = chrono::Local
                .timestamp_opt(t, 0)
                .earliest()
                .map_or(1970, |d| d.year())
                .clamp(0, 3000) as u32;
            // Years newest first.
            (6 + (3000 - y), y.to_string())
        }
    }
}

/// A row of the list: an item (its place among the items), or a group's heading and how many
/// are in the group.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Row {
    Item(usize),
    Head(String, usize),
}

/// Puts each group's items together, in the groups' order and sorted as they were within, and
/// gives the list's rows: each group's heading, then its items. Not grouped, the items alone.
pub fn group_rows(es: &mut [Entry], g: Group, now: chrono::DateTime<chrono::Local>) -> Vec<Row> {
    if matches!(g, Group::None | Group::Tags) {
        return (0..es.len()).map(Row::Item).collect();
    }
    group_by(es, |e| g.of(e, now))
}

/// As `group_rows`, by each item's group as `of` gives it: its place, and its heading.
pub fn group_by(es: &mut [Entry], of: impl Fn(&Entry) -> (u32, String)) -> Vec<Row> {
    // A stable sort: the order within a group stays. Kinds share a place, so their headings
    // tell them apart.
    es.sort_by_cached_key(&of);
    let groups: Vec<(u32, String)> = es.iter().map(of).collect();
    let mut rows = Vec::with_capacity(es.len() + 8);
    for i in 0..es.len() {
        if i == 0 || groups[i - 1] != groups[i] {
            let n = groups[i..].iter().take_while(|x| **x == groups[i]).count();
            rows.push(Row::Head(groups[i].1.clone(), n));
        }
        rows.push(Row::Item(i));
    }
    rows
}

/// `es` grouped by `g` without moving them: the headings and, under each, its items' places
/// in `es`, in their order there. Ungrouped, every item in order.
pub fn group_order(es: &[Entry], g: Group, now: chrono::DateTime<chrono::Local>) -> Vec<Row> {
    if matches!(g, Group::None | Group::Tags) {
        return (0..es.len()).map(Row::Item).collect();
    }
    let keys: Vec<(u32, String)> = es.iter().map(|e| g.of(e, now)).collect();
    let mut order: Vec<usize> = (0..es.len()).collect();
    // Stable: the order within a group stays.
    order.sort_by(|&a, &b| keys[a].cmp(&keys[b]));
    let mut rows = Vec::with_capacity(es.len() + 8);
    for (k, &i) in order.iter().enumerate() {
        if k == 0 || keys[order[k - 1]] != keys[i] {
            let n = order[k..]
                .iter()
                .take_while(|&&j| keys[j] == keys[i])
                .count();
            rows.push(Row::Head(keys[i].1.clone(), n));
        }
        rows.push(Row::Item(i));
    }
    rows
}

/// Leaves out the items of the groups whose headings are in `folded`; the headings stay, with
/// the whole group's count; item `keep` (a path) stays under its closed heading. Gives the rows
/// and the items left, numbered again.
pub fn fold(
    rows: Vec<Row>,
    es: Vec<Entry>,
    folded: &std::collections::HashSet<String>,
    keep: Option<&str>,
) -> (Vec<Row>, Vec<Entry>) {
    let mut kept = (Vec::with_capacity(rows.len()), Vec::with_capacity(es.len()));
    // `group_rows` lists the items in order, so they're taken as they come.
    let mut items = es.into_iter();
    let mut shut = false;
    for r in rows {
        match r {
            Row::Head(name, n) => {
                shut = folded.contains(&name);
                kept.0.push(Row::Head(name, n));
            }
            Row::Item(_) => {
                let Some(e) = items.next() else { break };
                if !shut || Some(e.path.as_str()) == keep {
                    kept.0.push(Row::Item(kept.1.len()));
                    kept.1.push(e);
                }
            }
        }
    }
    kept
}

/// What an item opens as in the tree: a folder, itself; an archive, its folder ("b.zip!", as
/// `inside` names it); anything else, nothing.
pub fn opens_as(e: &Entry) -> Option<String> {
    if e.dir {
        Some(e.path.clone())
    } else if ferry_core::inside::is_archive(&e.name) {
        Some(ferry_core::inside::folder_of(&e.path))
    } else {
        None
    }
}

/// Where an item is in a tree: how deep, and the folders joined with it on its row, the
/// outermost first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Place {
    pub depth: usize,
    pub over: Vec<Entry>,
}

/// `e`, or while that's an open folder with only a folder in it, that one; and the folders
/// passed on the way.
pub fn join_down<'a>(
    mut e: &'a Entry,
    kids: &'a std::collections::HashMap<String, Option<Vec<Entry>>>,
) -> (&'a Entry, Vec<Entry>) {
    let mut over = vec![];
    while e.dir
        && over.len() < DOWN
        && let Some(one) = kids.get(&e.path).and_then(|k| only(k.as_deref()?))
    {
        over.push(e.clone());
        e = one;
    }
    (e, over)
}

/// The list as a tree: each item, with an open folder's items (`kids`, by the folder's path)
/// under it, and where each is. An open folder with only a folder in it is joined with it on
/// one row, the inner one's; a file or an archive keeps its own.
pub fn tree(
    es: &[Entry],
    kids: &std::collections::HashMap<String, Option<Vec<Entry>>>,
) -> (Vec<Entry>, Vec<Place>) {
    fn add(
        out: &mut (Vec<Entry>, Vec<Place>),
        es: &[Entry],
        kids: &std::collections::HashMap<String, Option<Vec<Entry>>>,
        depth: usize,
    ) {
        for e in es {
            let (e, over) = join_down(e, kids);
            out.0.push(e.clone());
            out.1.push(Place { depth, over });
            if let Some(Some(k)) = opens_as(e).and_then(|at| kids.get(&at)) {
                add(out, k, kids, depth + 1);
            }
        }
    }
    let mut out = (Vec::with_capacity(es.len()), Vec::with_capacity(es.len()));
    add(&mut out, es, kids, 0);
    out
}

/// The open folders left once `path` is closed: it and the folders in it.
pub fn close_kids(kids: &mut std::collections::HashMap<String, Option<Vec<Entry>>>, path: &str) {
    let under = format!("{}/", path.trim_end_matches('/'));
    kids.retain(|x, _| x != path && !x.starts_with(&under));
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
    fn what_is_in_a_picked_folder_or_archive_goes_with_it() {
        let at = |path: &str, dir: bool| Entry {
            name: path.rsplit('/').next().unwrap().into(),
            path: path.into(),
            dir,
            ..file("", 0, 0)
        };
        let es = vec![
            at("/a", true),
            at("/a/b", true),
            at("/a/b/c.txt", false),
            at("/ab/c.txt", false),
            at("/z.zip", false),
            at("/z.zip!/d.txt", false),
            at("/y.zip!/d.txt", false),
        ];
        let left: Vec<String> = outermost(es).into_iter().map(|e| e.path).collect();
        assert_eq!(left, ["/a", "/ab/c.txt", "/z.zip", "/y.zip!/d.txt"]);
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
                down: true,
                then: None,
            }
        );
        let mut es = vec![file("a", 1, 1), file("b", 3, 1), file("c", 2, 1)];
        sort(&mut es, s);
        assert_eq!(names(&es), ["b", "c", "a"]);
        sort(&mut es, s.clicked(SortKey::Size));
        assert_eq!(names(&es), ["a", "c", "b"]);
    }

    #[test]
    fn a_shift_click_sorts_those_the_same_by_a_second_column() {
        let s = Sort::default()
            .clicked(SortKey::Kind)
            .shift_clicked(SortKey::Size);
        assert_eq!(s.then, Some((SortKey::Size, true)));
        let mut es = vec![
            file("a.txt", 1, 1),
            file("b.png", 5, 1),
            file("c.txt", 3, 1),
            file("d.txt", 3, 1),
        ];
        sort(&mut es, s);
        assert_eq!(names(&es), ["b.png", "c.txt", "d.txt", "a.txt"]);
        // Again: the second alone goes the other way round.
        let s = s.shift_clicked(SortKey::Size);
        assert_eq!(
            (s.key, s.then),
            (SortKey::Kind, Some((SortKey::Size, false)))
        );
        sort(&mut es, s);
        assert_eq!(names(&es), ["b.png", "a.txt", "c.txt", "d.txt"]);
        // The first turned round keeps the second; another column clicked drops it.
        let turned = s.clicked(SortKey::Kind);
        assert_eq!((turned.down, turned.then), (true, s.then));
        assert_eq!(s.clicked(SortKey::Date).then, None);
        // Names can be the second, their own way round.
        let s = Sort::default()
            .clicked(SortKey::Size)
            .shift_clicked(SortKey::Name)
            .shift_clicked(SortKey::Name);
        sort(&mut es, s);
        assert_eq!(names(&es), ["b.png", "d.txt", "c.txt", "a.txt"]);
        assert_eq!(s.shift_clicked(SortKey::Tags).key, SortKey::Tags);
    }

    #[test]
    fn picking_a_sort_from_the_menu_keeps_its_way_round() {
        let by_size_up = Sort {
            key: SortKey::Size,
            down: false,
            then: None,
        };
        assert_eq!(by_size_up.by(SortKey::Size), by_size_up);
        assert_eq!(
            by_size_up.by(SortKey::Date),
            Sort {
                key: SortKey::Date,
                down: true,
                then: None,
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
        let dir = std::env::temp_dir().join(format!("ferry-ui-test-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("inner")).unwrap();
        std::fs::write(dir.join("a.txt"), b"hello").unwrap();
        std::fs::write(dir.join(".hidden"), b"").unwrap();
        let dev = Device::new(Box::new(ferry_core::local::Local));
        let at = ferry_core::platform::app_path(&dir);
        let mut es = read_with(&dev, &at, false).unwrap();
        sort(&mut es, Sort::default());
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(names(&es), ["inner", "a.txt"]);
        assert!(es[0].dir);
        assert_eq!(es[1].size, 5);
        assert_eq!(es[1].path, format!("{at}/a.txt"));
        assert!(read_with(&dev, &at, false).is_err());
    }

    #[test]
    fn a_folder_that_cant_page_comes_whole() {
        let dir = std::env::temp_dir().join(format!("ferry-ui-page-{}", std::process::id()));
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
    #[test]
    fn groups_keep_together_with_a_heading_each() {
        let now = chrono::Local::now();
        let mut es = vec![
            file("b.txt", 0, 1),
            file("a.jpg", 5 * 1024 * 1024, 1),
            file("c.txt", 2, 1),
        ];
        let rows = group_rows(&mut es, Group::Size, now);
        assert_eq!(names(&es), ["b.txt", "c.txt", "a.jpg"]);
        assert_eq!(
            rows,
            [
                Row::Head("Empty".into(), 1),
                Row::Item(0),
                Row::Head("Tiny (under 16 KB)".into(), 1),
                Row::Item(1),
                Row::Head("Medium (under 128 MB)".into(), 1),
                Row::Item(2),
            ]
        );
        // Grouped in place, as the columns to the left are: the same headings and items.
        let order = group_order(&es, Group::Kind, now);
        let rows = group_rows(&mut es.clone(), Group::Kind, now);
        assert_eq!(order.len(), rows.len());
        let mut sorted = es.clone();
        group_rows(&mut sorted, Group::Kind, now);
        let shown = |rows: &[Row], es: &[Entry]| -> Vec<String> {
            rows.iter()
                .map(|r| match r {
                    Row::Head(h, n) => format!("{h}:{n}"),
                    Row::Item(i) => es[*i].name.clone(),
                })
                .collect()
        };
        assert_eq!(shown(&order, &es), shown(&rows, &sorted));
        let rows = group_rows(&mut es, Group::Kind, now);
        assert_eq!(names(&es), ["a.jpg", "b.txt", "c.txt"]);
        assert_eq!(rows[2], Row::Head("TXT".into(), 2));
        assert_eq!(group_rows(&mut es, Group::None, now).len(), 3);
    }

    #[test]
    fn a_folded_group_keeps_its_heading_and_count() {
        let now = chrono::Local::now();
        let mut es = vec![
            file("b.txt", 0, 1),
            file("a.jpg", 5 * 1024 * 1024, 1),
            file("c.txt", 2, 1),
            file("d.txt", 3, 1),
        ];
        let rows = group_rows(&mut es, Group::Size, now);
        let folded = ["Tiny (under 16 KB)".to_string()].into();
        let (rows, es) = fold(rows, es, &folded, None);
        assert_eq!(names(&es), ["b.txt", "a.jpg"]);
        assert_eq!(
            rows,
            [
                Row::Head("Empty".into(), 1),
                Row::Item(0),
                Row::Head("Tiny (under 16 KB)".into(), 2),
                Row::Head("Medium (under 128 MB)".into(), 1),
                Row::Item(1),
            ]
        );
    }

    #[test]
    fn dates_group_newest_first() {
        let now = chrono::Local::now();
        let t = now.timestamp();
        assert_eq!(Group::Date.of(&file("a", 1, t), now).1, "Today");
        assert_eq!(
            Group::Date.of(&file("a", 1, t + 3600), now).1,
            "Later than now"
        );
        assert_eq!(Group::Date.of(&file("a", 1, 0), now).1, "No date");
        let old = Group::Date.of(&file("a", 1, 86_400 * 365), now);
        let older = Group::Date.of(&file("a", 1, 86_400), now);
        assert_eq!(old.1, "1971");
        assert!(old.0 < older.0);
    }

    #[test]
    fn open_folders_list_their_items_under_them() {
        let dir = |p: &str| Entry {
            name: p.rsplit('/').next().unwrap_or(p).into(),
            path: p.into(),
            dir: true,
            size: 0,
            mtime: 0,
            hidden: false,
        };
        let top = vec![dir("/a"), file("z", 1, 1)];
        let mut kids = std::collections::HashMap::new();
        kids.insert("/a".to_string(), Some(vec![dir("/a/b"), file("y", 1, 1)]));
        kids.insert(
            "/a/b".to_string(),
            Some(vec![file("w", 1, 1), file("x", 1, 1)]),
        );
        let rows = |kids: &_| {
            let (es, at) = tree(&top, kids);
            let row = |(e, p): (&Entry, &Place)| {
                let name = over_names(&p.over) + &e.name;
                (name.replace(BETWEEN, "/"), p.depth)
            };
            es.iter().zip(&at).map(row).collect::<Vec<_>>()
        };
        let row = |name: &str, depth| (name.to_string(), depth);
        assert_eq!(
            rows(&kids),
            [
                row("a", 0),
                row("b", 1),
                row("w", 2),
                row("x", 2),
                row("y", 1),
                row("z", 0)
            ]
        );
        // With "b" alone in it, "a" is joined with it, and so on down.
        kids.insert("/a".to_string(), Some(vec![dir("/a/b")]));
        let joined = [row("a/b", 0), row("w", 1), row("x", 1), row("z", 0)];
        assert_eq!(rows(&kids), joined);
        kids.insert("/a/b".to_string(), Some(vec![file("w", 1, 1)]));
        assert_eq!(rows(&kids), [row("a/b", 0), row("w", 1), row("z", 0)]);
        kids.insert("/a/b".to_string(), None);
        assert_eq!(rows(&kids), [row("a/b", 0), row("z", 0)]);
        close_kids(&mut kids, "/a");
        assert!(kids.is_empty());
        // An archive keeps its row, with what's in it under it.
        let zip = [file("k.zip", 1, 1)];
        let at = opens_as(&zip[0]).unwrap();
        kids.insert(at, Some(vec![file("in", 1, 1)]));
        assert_eq!(tree(&zip, &kids).1.last().unwrap().depth, 1);
    }

    #[test]
    fn a_folder_is_read_down_to_where_it_branches() {
        let dir = |p: &str| Entry {
            name: p.rsplit('/').next().unwrap_or(p).into(),
            path: p.into(),
            dir: true,
            size: 0,
            mtime: 0,
            hidden: false,
        };
        let read = |p: &str| match p {
            "/a" => Ok(vec![dir("/a/b")]),
            "/a/b" => Ok(vec![dir("/a/b/c"), file("x", 1, 1)]),
            "/shut" => Ok(vec![dir("/shut/in")]),
            "/loop" => Ok(vec![dir("/loop")]),
            _ => Err("no".to_string()),
        };
        let paths = |p: &str| {
            let got = read_down(p, read).unwrap();
            got.into_iter().map(|(p, _)| p).collect::<Vec<_>>()
        };
        assert_eq!(paths("/a"), ["/a", "/a/b"]);
        assert_eq!(paths("/shut"), ["/shut"]);
        assert_eq!(paths("/loop").len(), DOWN);
        assert!(read_down("/none", read).is_err());
    }

    /// The comparison the sort had before keys were kept: per char, lowercased on the way.
    fn old_natural(a: &str, b: &str) -> Ordering {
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

    #[test]
    fn kept_keys_sort_as_the_names_did() {
        let words = [
            "a", "A", "a1", "a01", "a10", "a2", "B", "b", "file 9", "file 10", "File 10", "é", "E",
            "z9z", "z09z", "", "10", "9", "a.b", "A.B",
        ];
        for a in words {
            for b in words {
                let new =
                    natural_lower(&a.to_lowercase(), &b.to_lowercase()).then_with(|| a.cmp(b));
                assert_eq!(new, old_natural(a, b), "{a:?} against {b:?}");
            }
        }
    }

    #[test]
    fn sorting_by_kind_keeps_names_in_order_within_a_kind() {
        let mut es = vec![
            file("b.txt", 1, 1),
            file("a.png", 1, 1),
            file("a.txt", 1, 1),
            file("B.png", 1, 1),
        ];
        let s = Sort {
            key: SortKey::Kind,
            down: false,
            then: None,
        };
        sort(&mut es, s);
        assert_eq!(names(&es), ["a.png", "B.png", "a.txt", "b.txt"]);
        sort(&mut es, Sort { down: true, ..s });
        assert_eq!(names(&es), ["b.txt", "a.txt", "B.png", "a.png"]);
        // One pair agrees with the whole.
        assert_eq!(
            compare(&es[0], &es[1], Sort { down: true, ..s }),
            Ordering::Less
        );
    }

    /// A folder big enough to be sorted on every core comes out as one core sorts it.
    #[test]
    fn a_big_folder_sorts_the_same_on_every_core() {
        let n = SORT_TOGETHER + 500;
        let es: Vec<Entry> = (0..n)
            .map(|i| {
                let k = i * 7919 % n;
                let ext = ["txt", "PNG", "png"][k % 3];
                let mut e = file(&format!("{}{}.{ext}", ["a", "A", "b"][k % 3], k / 3), 1, 1);
                e.dir = k.is_multiple_of(11);
                e
            })
            .collect();
        for key in [SortKey::Name, SortKey::Kind] {
            for down in [false, true] {
                let s = Sort {
                    key,
                    down,
                    then: None,
                };
                let mut got = es.clone();
                sort(&mut got, s);
                let mut want = es.clone();
                want.sort_by_cached_key(|e| e.name.clone());
                want.sort_by(|a, b| compare(a, b, s));
                assert_eq!(names(&got), names(&want), "{s:?}");
            }
        }
    }

    #[test]
    fn selection_comes_back_by_path() {
        let es: Vec<Entry> = (0..6).map(|i| file(&format!("f{i}"), 1, 1)).collect();
        let chosen: std::collections::HashSet<String> =
            ["/f1", "/f4", "/gone"].map(String::from).into();
        let got = restore_selection(&es, &chosen);
        assert_eq!(got.into_iter().collect::<Vec<_>>(), [1, 4]);
        assert!(restore_selection(&es, &Default::default()).is_empty());
    }
}
