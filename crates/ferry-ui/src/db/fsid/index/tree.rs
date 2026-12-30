//! An index as a tree, for the preview: which entries are in which folder, found by reading every
//! entry once, and a folder's rows made only when it's opened. 8 bytes are kept for an entry.
//!
//! An entry mostly names the folder it's in. The rest are put in theirs by path: what fsd met
//! before its folder, what's in a folder that was removed, and all of a list. A folder that has
//! no entry is made up.
//!
//! Reading every entry takes a moment for millions of them, so a tree of what's known at once comes
//! first (`Tree::start`): the folders as the index itself links them, or the start of a list.
//!
//! Opening a folder with only a folder in it opens that one too, for the view to show the two on
//! one row.

use super::{
    DIR, Entry, Index, NO_ATTRIBUTES, NO_PARENT, Reader, SKIPPED, UNKNOWN_SIZE, folder, kept,
    last_separator,
};
use ferry_core::device::name_order;
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

const NONE: u32 = u32::MAX;
/// A path deeper than any real one, in a damaged file, isn't followed up.
const DEEPEST: usize = 512;
/// An index with no more entries than this is read whole at once, and only so many of a list's
/// are read first.
const FEW: u32 = 20_000;
/// How much of a list is read first.
const LIST_START: u64 = 1 << 20;
/// How much is read at first of the paths of the entries an index links to no folder.
const ROOT_BYTES: usize = 64 << 20;

pub struct Tree {
    index: Arc<Index>,
    /// What's in an entry is as the index links it, with what's below; what has no folder there
    /// but should isn't shown.
    linked: bool,
    /// By node, an entry's number or, from the index's length on, a made-up folder's: the first
    /// thing in it, and the next in the folder it's in itself.
    first: Vec<u32>,
    next: Vec<u32>,
    /// The paths of the folders made up.
    made: Vec<String>,
    top: Vec<u32>,
}

/// What's left to read for the whole of a tree that was started.
pub enum Rest {
    Of(Arc<Index>),
    File(PathBuf),
}

impl Rest {
    pub fn read(self) -> Result<Tree, String> {
        match self {
            Rest::Of(index) => Tree::whole(index),
            Rest::File(path) => Tree::whole(Arc::new(Index::open(&path)?)),
        }
    }
}

/// A row of the tree: an entry or a made-up folder.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub node: u32,
    /// Its name; for a row at the top, its path.
    pub name: String,
    pub dir: bool,
    /// Something is in it.
    pub opens: bool,
    pub size: Option<u64>,
    pub mtime: i64,
}

/// What opening a folder shows.
pub struct Opened {
    /// While it has only a folder in it, that one, with the separator before its name.
    pub inner: Vec<(char, Row)>,
    /// What's in the last of them, folders first.
    pub kids: Vec<Row>,
}

/// A path as folders are looked up by: without the separators at its end, unless it's nothing
/// but them.
fn key(path: &str) -> &str {
    match path.trim_end_matches(['/', '\\']) {
        "" => path.get(..1).unwrap_or(path),
        k => k,
    }
}

/// The key of the folder it's in.
fn up(k: &str) -> Option<&str> {
    folder(k).map(key)
}

/// A key as folders are compared by: Windows has one folder for a path in either case, with
/// either separator.
fn same(k: &str) -> Cow<'_, str> {
    let drive = matches!(k.as_bytes(), [d, b':', ..] if d.is_ascii_alphabetic());
    if drive || k.starts_with('\\') {
        Cow::Owned(k.replace('/', "\\").to_lowercase())
    } else {
        Cow::Borrowed(k)
    }
}

/// The path of a row at the top: a drive is `D:\`, however the index names it.
fn top_name(path: String) -> String {
    match path.as_bytes() {
        [d, b':'] if d.is_ascii_alphabetic() => path + "\\",
        _ => path,
    }
}

impl Tree {
    /// The tree of the file at `path`, or when reading it all takes a while, of what's known at
    /// once, and what's left to read.
    pub fn start(path: &Path) -> Result<(Tree, Option<Rest>), String> {
        Tree::start_in(path, &kept::dir(), LIST_START, FEW)
    }

    fn start_in(
        path: &Path,
        dir: &Path,
        list_start: u64,
        few: u32,
    ) -> Result<(Tree, Option<Rest>), String> {
        if let Some(start) = Index::list_start(path, dir, list_start)? {
            let rest = Rest::File(path.to_path_buf());
            return Ok((Tree::whole(Arc::new(start))?, Some(rest)));
        }
        let index = Arc::new(Index::open_in(path, dir)?);
        if index.count > few {
            let start = if index.is_list() {
                Some(Tree::of(index.clone(), few)?)
            } else {
                Tree::linked(index.clone())?
            };
            if let Some(start) = start {
                return Ok((start, Some(Rest::Of(index))));
            }
        }
        Ok((Tree::whole(index)?, None))
    }

    fn whole(index: Arc<Index>) -> Result<Tree, String> {
        let count = index.count;
        Tree::of(index, count)
    }

    fn empty(index: Arc<Index>, linked: bool) -> Tree {
        let n = index.count as usize;
        Tree {
            index,
            linked,
            first: vec![NONE; n],
            next: vec![NONE; n],
            made: vec![],
            top: vec![],
        }
    }

    /// The tree as the index links it, reading only what has no folder there; None when that's
    /// too much. An entry fsd met before its folder has its whole path instead: it's put in the
    /// folder it names when that's another such entry, or at the top with none of them over it.
    /// Otherwise it's left out, as finding its folder takes reading every entry.
    fn linked(index: Arc<Index>) -> Result<Option<Tree>, String> {
        let r = &mut Reader::new();
        let Some(roots) = r.roots_within(&index.disk, ROOT_BYTES)? else {
            return Ok(None);
        };
        let mut t = Tree::empty(index, true);
        let mut paths = vec![];
        for (i, tail) in &roots {
            if let Ok(path) = std::str::from_utf8(tail)
                && !too_deep(path)
                && t.index.get(r, *i)?.is_some()
            {
                paths.push((*i, key(path)));
            }
        }
        let known: HashMap<_, _> = paths.iter().map(|(i, k)| (same(k), *i)).collect();
        let mut wanted = HashMap::new();
        for (i, k) in &paths {
            let mut ups = std::iter::successors(up(k), |k| up(k));
            let over = ups.position(|k| known.contains_key(&*same(k)));
            match (over, up(k)) {
                (Some(0), Some(folder)) => t.put(*i, known[&*same(folder)]),
                (Some(_), _) => {}
                (None, _) => t.place(r, *i, &mut wanted)?,
            }
        }
        t.settle_top(r)?;
        Ok(Some(t))
    }

    /// The tree of the first `count` entries.
    fn of(index: Arc<Index>, count: u32) -> Result<Tree, String> {
        let r = &mut Reader::new();
        let mut t = Tree::empty(index, false);
        let n = count as usize;
        let mut alive = vec![false; n];
        // Entries to put in their folders by path, and those folders and the ones they're in.
        let mut orphans = vec![];
        let mut wanted: HashMap<String, u32> = HashMap::new();
        for i in 0..count {
            let Some(e) = t.index.get(r, i)? else {
                continue;
            };
            alive[i as usize] = true;
            let parent = Some(e.parent).filter(|p| *p < i && alive[*p as usize]);
            if let Some(p) = parent
                && t.is_direct(r, &e)?
            {
                t.put(i, p);
                continue;
            }
            orphans.push(i);
            let path = t.index.path(r, &e)?;
            if too_deep(&path) {
                continue;
            }
            // In an archive that has an entry: that one.
            if let Some(p) = parent
                && t.index.tail_starts(r, &e, "!")?
            {
                let archive = t.index.get(r, p)?.map(|a| t.index.path(r, &a));
                if let Some(archive) = archive.transpose()? {
                    wanted.insert(same(key(&archive)).into_owned(), p);
                }
            }
            let mut at = up(key(&path));
            while let Some(k) = at.filter(|k| !wanted.contains_key(&*same(k))) {
                wanted.insert(same(k).into_owned(), NONE);
                at = up(k);
            }
        }
        t.find(r, &alive, &mut wanted)?;
        for i in orphans {
            t.place(r, i, &mut wanted)?;
        }
        t.settle_top(r)?;
        Ok(t)
    }

    /// Whether the entry is right in its parent, rather than some folders below.
    fn is_direct(&self, r: &mut Reader, e: &Entry) -> Result<bool, String> {
        Ok(match e.name_off {
            0 | 1 => true,
            2 => self.index.tail_starts(r, e, "!")?,
            _ => false,
        })
    }

    fn put(&mut self, node: u32, into: u32) {
        self.next[node as usize] = self.first[into as usize];
        self.first[into as usize] = node;
    }

    /// Finds the entries at the paths `wanted`.
    fn find(
        &self,
        r: &mut Reader,
        alive: &[bool],
        wanted: &mut HashMap<String, u32>,
    ) -> Result<(), String> {
        let mut left = wanted.values().filter(|n| **n == NONE).count();
        // A list may not say what's a folder, and an archive isn't marked as one.
        let any = self.index.is_list()
            || wanted
                .iter()
                .any(|(k, n)| *n == NONE && ferry_core::inside::is_archive(k));
        for i in (0..).zip(alive).filter(|(_, a)| **a).map(|(i, _)| i) {
            if left == 0 {
                break;
            }
            let Some(e) = self.index.get(r, i)? else {
                continue;
            };
            if any || e.flags & DIR != 0 {
                let path = self.index.path(r, &e)?;
                if let Some(n) = wanted.get_mut(&*same(key(&path))).filter(|n| **n == NONE) {
                    *n = i;
                    left -= 1;
                }
            }
        }
        Ok(())
    }

    /// Puts entry `i` in the folder its path says, making up the folders that aren't there.
    fn place(
        &mut self,
        r: &mut Reader,
        i: u32,
        wanted: &mut HashMap<String, u32>,
    ) -> Result<(), String> {
        let path = self.path(r, i)?;
        if too_deep(&path) {
            self.top.push(i);
            return Ok(());
        }
        // Each step up is to a shorter path, so this ends, and nothing gets inside itself.
        let (mut node, mut at) = (i, key(&path));
        loop {
            let Some(k) = up(at) else {
                self.top.push(node);
                return Ok(());
            };
            if let Some(n) = wanted.get(&*same(k)).filter(|n| **n != NONE) {
                self.put(node, *n);
                return Ok(());
            }
            let new = self.first.len() as u32;
            self.first.push(NONE);
            self.next.push(NONE);
            self.made.push(k.to_string());
            wanted.insert(same(k).into_owned(), new);
            self.put(node, new);
            (node, at) = (new, k);
        }
    }

    /// Made-up folders that only lead to one place aren't worth a click each: the tree starts
    /// at the first with something to see.
    fn settle_top(&mut self, r: &mut Reader) -> Result<(), String> {
        while let [one] = self.top[..]
            && one >= self.index.count
        {
            let kids = self.kids(r, one)?;
            for k in &kids {
                if !self.row(r, *k, false)?.dir {
                    return Ok(());
                }
            }
            self.top = kids;
        }
        Ok(())
    }

    fn kids(&self, r: &mut Reader, node: u32) -> Result<Vec<u32>, String> {
        let mut at = self.first[node as usize];
        let mut out = vec![];
        while at != NONE {
            out.push(at);
            at = self.next[at as usize];
        }
        if self.linked && node < self.index.count {
            for i in r.kids(&self.index.disk, node)? {
                if let Some(e) = self.index.get(r, i)?
                    && self.is_direct(r, &e)?
                {
                    out.push(i);
                }
            }
        }
        Ok(out)
    }

    fn path(&self, r: &mut Reader, node: u32) -> Result<String, String> {
        if let Some(i) = node.checked_sub(self.index.count) {
            return Ok(self.made[i as usize].clone());
        }
        let e = self.index.get(r, node)?;
        e.map_or(Ok(String::new()), |e| self.index.path(r, &e))
    }

    fn row(&self, r: &mut Reader, node: u32, whole: bool) -> Result<Row, String> {
        let opens = self.first[node as usize] != NONE
            || self.linked && node < self.index.count && r.has_kids(&self.index.disk, node)?;
        let entry = if node < self.index.count {
            self.index.get(r, node)?
        } else {
            None
        };
        let Some(e) = entry else {
            let path = self.path(r, node)?;
            let dir = !ferry_core::inside::is_archive(&path);
            return Ok(Row {
                node,
                name: match last_separator(&path) {
                    Some(at) if !whole && at + 1 < path.len() => path[at + 1..].to_string(),
                    _ => top_name(path),
                },
                dir,
                opens,
                size: None,
                mtime: 0,
            });
        };
        let name = if whole {
            top_name(self.index.path(r, &e)?)
        } else {
            self.index.name(r, node, &e)?
        };
        // A list without attributes doesn't say what's a folder; what's in it does.
        let dir = e.flags & DIR != 0
            || e.flags & NO_ATTRIBUTES != 0 && opens && !ferry_core::inside::is_archive(&name);
        Ok(Row {
            node,
            name,
            dir,
            opens,
            size: Some(e.size).filter(|s| !dir && *s != UNKNOWN_SIZE),
            mtime: e.mtime,
        })
    }

    fn rows(&self, r: &mut Reader, nodes: &[u32], whole: bool) -> Result<Vec<Row>, String> {
        let mut rows = nodes
            .iter()
            .map(|n| self.row(r, *n, whole))
            .collect::<Result<Vec<_>, String>>()?;
        rows.sort_by(|a, b| b.dir.cmp(&a.dir).then_with(|| name_order(&a.name, &b.name)));
        Ok(rows)
    }

    /// The rows the tree starts with, named by their paths.
    pub fn top(&self) -> Result<Vec<Row>, String> {
        self.rows(&mut Reader::new(), &self.top, true)
    }

    /// What's in the folder `node`, or while that's only a folder, in that one. A file or an
    /// archive isn't gone into.
    pub fn open_down(&self, node: u32) -> Result<Opened, String> {
        let r = &mut Reader::new();
        let (mut kids, mut inner) = (self.kids(r, node)?, vec![]);
        let dir = self.row(r, node, false)?.dir;
        while let [one] = kids[..]
            && dir
            && inner.len() < DEEPEST
        {
            let row = self.row(r, one, false)?;
            if !row.dir {
                break;
            }
            let path = self.path(r, one)?;
            let sep = last_separator(&path).map_or('/', |k| path.as_bytes()[k] as char);
            inner.push((sep, row));
            kids = self.kids(r, one)?;
        }
        let kids = self.rows(r, &kids, false)?;
        Ok(Opened { inner, kids })
    }

    /// The entry `node` is, by its number in the file; None for a folder made up.
    pub fn entry(&self, node: u32) -> Option<u32> {
        (node < self.index.count).then_some(node)
    }

    /// The paths of `nodes` and of the folders they're in, to find them again in the whole tree
    /// with `is_among`.
    pub fn with_folders(&self, nodes: &[u32]) -> Result<HashSet<String>, String> {
        let (r, mut out) = (&mut Reader::new(), HashSet::new());
        for node in nodes {
            let path = self.path(r, *node)?;
            let mut at = Some(key(&path));
            while let Some(k) = at.filter(|k| out.insert(same(k).into_owned())) {
                at = up(k);
            }
        }
        Ok(out)
    }

    pub fn is_among(&self, node: u32, paths: &HashSet<String>) -> Result<bool, String> {
        let path = self.path(&mut Reader::new(), node)?;
        Ok(paths.contains(&*same(key(&path))))
    }

    /// Whether it's of a list, whose items aren't counted until it's read.
    pub fn is_list(&self) -> bool {
        self.index.is_list()
    }

    /// How many entries it has.
    pub fn count(&self) -> u64 {
        self.index.live
    }

    /// A list's rows that couldn't be read.
    pub fn skipped(&self) -> u64 {
        let n = self.index.header.iter().find(|(name, _)| *name == SKIPPED);
        n.map_or(0, |(_, n)| *n as u64)
    }
}

fn too_deep(path: &str) -> bool {
    path.bytes().filter(|b| matches!(b, b'/' | b'\\')).count() > DEEPEST
}

impl Index {
    fn tail_starts(&self, r: &mut Reader, e: &Entry, with: &str) -> Result<bool, String> {
        Ok(e.parent != NO_PARENT && r.tail(&self.disk, e)?.starts_with(with))
    }
}

#[cfg(test)]
mod tests {
    use super::super::list_sample;
    use super::super::tests::{open, sample};
    use super::*;

    /// Every row, all opened, as deep as it is: "name/" for a folder.
    fn drawn(t: &Tree) -> Vec<String> {
        fn add(t: &Tree, rows: Vec<Row>, depth: usize, out: &mut Vec<String>) {
            for r in rows {
                let end = if r.dir { "/" } else { "" };
                let opened = t.open_down(r.node).unwrap();
                let mut name = r.name;
                for (sep, inner) in opened.inner {
                    name = format!("{}{sep}{}", name.trim_end_matches(['/', '\\']), inner.name);
                }
                out.push(format!("{}{name}{end}", "  ".repeat(depth)));
                assert_eq!(r.opens, !opened.kids.is_empty());
                add(t, opened.kids, depth + 1, out);
            }
        }
        let mut out = vec![];
        add(t, t.top().unwrap(), 0, &mut out);
        out
    }

    #[test]
    fn an_index_is_a_tree() {
        let t = Tree::whole(Arc::new(sample())).unwrap();
        let rows = drawn(&t);
        // The removed folder is made up for the file still in it, as is one inside a zip.
        assert_eq!(
            rows,
            [
                "/data/",
                "  gone/",
                "    é.txt",
                "  a.txt",
                "  b.zip",
                "    in/",
                "      c.txt",
                "  Shown name",
            ]
        );
        assert_eq!((t.count(), t.skipped()), (6, 0));
        let top = &t.top().unwrap()[0];
        assert_eq!((top.size, top.mtime), (None, 1_765_856_793));
        let kids = t.open_down(top.node).unwrap().kids;
        let zip = kids.iter().find(|k| k.name == "b.zip").unwrap();
        assert_eq!(zip.size, Some(5_000_000_000));
    }

    #[test]
    fn a_list_is_a_tree_by_its_paths() {
        let t = Tree::whole(Arc::new(list_sample())).unwrap();
        assert_eq!(
            drawn(&t),
            [
                "/home/é/",
                "  .profile",
                "C:\\/",
                "D:\\Photos/",
                "  beach, 2024.JPG",
                "  say \"cheese\".png",
            ]
        );
        assert_eq!(t.skipped(), 1);
    }

    #[test]
    fn windows_paths_start_at_a_drive_or_a_share() {
        let list = br"Filename
\\nas\media\films\a.mkv
\\nas\media\films\b.mkv
\\nas\media\c.txt
C:\Windows\System32\x.dll
C:\pagefile.sys
c:/windows/system32/y.dll
C:\Users\Public
D:\
D:\old.zip!/docs/readme.txt
D:\z.txt
";
        let t = Tree::whole(Arc::new(open(list).unwrap())).unwrap();
        assert_eq!(
            drawn(&t),
            [
                r"\\nas\media/",
                "  films/",
                "    a.mkv",
                "    b.mkv",
                "  c.txt",
                r"C:\/",
                "  Users/",
                "    Public",
                r"  Windows\System32/",
                "    x.dll",
                "    y.dll",
                "  pagefile.sys",
                r"D:\/",
                "  old.zip",
                "    docs/",
                "      readme.txt",
                "  z.txt",
            ]
        );
    }

    #[test]
    fn a_list_in_any_order_starts_where_there_is_something_to_see() {
        let list = b"Filename\n/a/b/c/z.txt\n/a/b/c\n/a/b/d/y.zip!/x.txt\n/a/b/c/z.txt\n";
        let t = Tree::whole(Arc::new(open(list).unwrap())).unwrap();
        assert_eq!(
            drawn(&t),
            [
                "/a/b/c/",
                "  z.txt",
                "  z.txt",
                "/a/b/d/",
                "  y.zip",
                "    x.txt"
            ]
        );
        assert!(drawn(&Tree::whole(Arc::new(open(b"Filename\n").unwrap())).unwrap()).is_empty());
    }

    #[test]
    fn an_index_starts_with_its_own_links() {
        use super::super::tests::{ROWS, in_place_file};
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("x.fsid");
        // Met before its folder, a file has no folder of its own in the index.
        let mut rows = ROWS.to_vec();
        rows.insert(6, ("/data/new/late.txt", NO_PARENT, 10, 0, 1, 1, 0, 0));
        let index = open(&super::super::tests::file_of(&rows)).unwrap();
        std::fs::write(&file, in_place_file(&index, &rows, 3)).unwrap();
        let (start, rest) = Tree::start_in(&file, dir.path(), 9, 2).unwrap();
        let shown = |t: &Tree| {
            let top = t.top().unwrap();
            let kids = t.open_down(top[0].node).unwrap().kids;
            let names = top.iter().chain(&kids).map(|r| r.name.clone());
            names.collect::<Vec<_>>()
        };
        assert_eq!(shown(&start), ["/data", "a.txt", "b.zip", "Shown name"]);
        let whole = rest.unwrap().read().unwrap();
        assert_eq!(
            shown(&whole),
            ["/data", "gone", "new", "a.txt", "b.zip", "Shown name"]
        );
        // One with few entries is whole at once.
        let (all, rest) = Tree::start_in(&file, dir.path(), 9, 99).unwrap();
        assert!(rest.is_none());
        assert_eq!(drawn(&all), drawn(&whole));
    }

    #[test]
    fn a_long_list_starts_with_its_first_rows() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("x.efu");
        let list = "Filename\n/a/1\n/a/2\n\"/a/3\n4\"\n/b/5\n";
        std::fs::write(&file, list).unwrap();
        for cut in 0..list.len() as u64 {
            let (start, rest) = Tree::start_in(&file, dir.path(), cut, 9).unwrap();
            // Without its first line it's read whole.
            assert_eq!(rest.is_none(), cut < 9, "{cut}");
            let whole = rest.map(|r| drawn(&r.read().unwrap()));
            let whole = whole.unwrap_or_else(|| drawn(&start));
            assert_eq!(whole, ["/a/", "  1", "  2", "  3\n4", "/b/", "  5"]);
            for name in drawn(&start) {
                assert!(whole.contains(&name), "{name:?} at {cut}");
            }
        }
    }

    /// Every entry of an index fsd wrote is in the tree once.
    #[test]
    #[ignore = "needs an index: FERRY_TEST_FSID"]
    fn a_real_index_is_a_tree() {
        let path = std::env::var("FERRY_TEST_FSID").expect("FERRY_TEST_FSID=/path/to/index.fsid");
        let kept = tempfile::tempdir().unwrap();
        let began = std::time::Instant::now();
        let (start, rest) = Tree::start_in(Path::new(&path), kept.path(), LIST_START, FEW).unwrap();
        let rows = start.top().unwrap();
        println!("{} rows, first in {:?}", rows.len(), began.elapsed());
        if let [one] = &rows[..] {
            let began = std::time::Instant::now();
            let kids = start.open_down(one.node).unwrap().kids;
            println!("{} rows in it in {:?}", kids.len(), began.elapsed());
        }
        let r = &mut Reader::new();
        let (mut left, mut early) = (start.top.clone(), 0u64);
        while let Some(n) = left.pop() {
            early += u64::from(start.entry(n).is_some());
            left.extend(start.kids(r, n).unwrap());
        }
        println!("{early} entries in it at first");
        drop((start, rest));
        let began = std::time::Instant::now();
        let index = Index::open_in(Path::new(&path), kept.path()).unwrap();
        println!("opened in {:?}", began.elapsed());
        let began = std::time::Instant::now();
        let t = Tree::whole(Arc::new(index)).unwrap();
        println!("{} entries in {:?}", t.count(), began.elapsed());
        let r = &mut Reader::new();
        let mut seen = vec![false; t.first.len()];
        let (mut left, mut most) = (t.top.clone(), (0, 0));
        while let Some(n) = left.pop() {
            assert!(!std::mem::replace(&mut seen[n as usize], true));
            let kids = t.kids(r, n).unwrap();
            most = most.max((kids.len(), n));
            left.extend(kids);
        }
        let entries = seen[..t.index.count as usize].iter().filter(|s| **s);
        assert_eq!(entries.count() as u64, t.count());
        let began = std::time::Instant::now();
        t.open_down(most.1).unwrap();
        println!("the biggest folder, {}, in {:?}", most.0, began.elapsed());
        let top: Vec<_> = t.top().unwrap().into_iter().map(|r| r.name).collect();
        println!("made up {}, top {top:?}", t.made.len());
    }
}
