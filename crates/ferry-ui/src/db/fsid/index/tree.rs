//! An index as a tree, for the preview: which entries are in which folder, found by reading every
//! entry once, and a folder's rows made only when it's opened. 8 bytes are kept for an entry.
//!
//! An entry mostly names the folder it's in. The rest are put in theirs by path: what fsd met
//! before its folder, what's in a folder that was removed, and all of a list. A folder that has
//! no entry is made up.
//!
//! Opening a folder with only a folder in it opens that one too, for the view to show the two on
//! one row.

use super::{
    DIR, Entry, Index, NO_ATTRIBUTES, NO_PARENT, Reader, SKIPPED, UNKNOWN_SIZE, folder,
    last_separator,
};
use ferry_core::device::name_order;
use std::borrow::Cow;
use std::collections::HashMap;
use std::path::Path;

const NONE: u32 = u32::MAX;
/// A path deeper than any real one, in a damaged file, isn't followed up.
const DEEPEST: usize = 512;

pub struct Tree {
    index: Index,
    /// By node, an entry's number or, from the index's length on, a made-up folder's: the first
    /// thing in it, and the next in the folder it's in itself.
    first: Vec<u32>,
    next: Vec<u32>,
    /// The paths of the folders made up.
    made: Vec<String>,
    top: Vec<u32>,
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
    pub fn open(path: &Path) -> Result<Tree, String> {
        Tree::of(Index::open(path)?)
    }

    fn of(index: Index) -> Result<Tree, String> {
        let (r, count) = (&mut Reader::new(), index.count);
        let n = count as usize;
        let mut t = Tree {
            index,
            first: vec![NONE; n],
            next: vec![NONE; n],
            made: vec![],
            top: vec![],
        };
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
        for i in (0..self.index.count).filter(|i| alive[*i as usize]) {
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
            let kids = self.kids(one);
            for k in &kids {
                if !self.row(r, *k, false)?.dir {
                    return Ok(());
                }
            }
            self.top = kids;
        }
        Ok(())
    }

    fn kids(&self, node: u32) -> Vec<u32> {
        let mut at = self.first[node as usize];
        let mut out = vec![];
        while at != NONE {
            out.push(at);
            at = self.next[at as usize];
        }
        out
    }

    fn path(&self, r: &mut Reader, node: u32) -> Result<String, String> {
        if let Some(i) = node.checked_sub(self.index.count) {
            return Ok(self.made[i as usize].clone());
        }
        let e = self.index.get(r, node)?;
        e.map_or(Ok(String::new()), |e| self.index.path(r, &e))
    }

    fn row(&self, r: &mut Reader, node: u32, whole: bool) -> Result<Row, String> {
        let opens = self.first[node as usize] != NONE;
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

    /// The one thing in `node`, when that's all.
    fn only(&self, node: u32) -> Option<u32> {
        let one = self.first[node as usize];
        (one != NONE && self.next[one as usize] == NONE).then_some(one)
    }

    fn rows(&self, nodes: &[u32], whole: bool) -> Result<Vec<Row>, String> {
        let r = &mut Reader::new();
        let mut rows = nodes
            .iter()
            .map(|n| self.row(r, *n, whole))
            .collect::<Result<Vec<_>, String>>()?;
        rows.sort_by(|a, b| b.dir.cmp(&a.dir).then_with(|| name_order(&a.name, &b.name)));
        Ok(rows)
    }

    /// The rows the tree starts with, named by their paths.
    pub fn top(&self) -> Result<Vec<Row>, String> {
        self.rows(&self.top, true)
    }

    /// What's in the folder `node`, or while that's only a folder, in that one. A file or an
    /// archive isn't gone into.
    pub fn open_down(&self, node: u32) -> Result<Opened, String> {
        let r = &mut Reader::new();
        let (mut at, mut inner) = (node, vec![]);
        let dir = self.row(r, node, false)?.dir;
        while let Some(one) = self.only(at).filter(|_| dir && inner.len() < DEEPEST) {
            let row = self.row(r, one, false)?;
            if !row.dir {
                break;
            }
            let path = self.path(r, one)?;
            let sep = last_separator(&path).map_or('/', |k| path.as_bytes()[k] as char);
            inner.push((sep, row));
            at = one;
        }
        let kids = self.rows(&self.kids(at), false)?;
        Ok(Opened { inner, kids })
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
        let t = Tree::of(sample()).unwrap();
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
        let t = Tree::of(list_sample()).unwrap();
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
        let t = Tree::of(open(list).unwrap()).unwrap();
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
        let t = Tree::of(open(list).unwrap()).unwrap();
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
        assert!(drawn(&Tree::of(open(b"Filename\n").unwrap()).unwrap()).is_empty());
    }

    /// Every entry of an index fsd wrote is in the tree once.
    #[test]
    #[ignore = "needs an index: FERRY_TEST_FSID"]
    fn a_real_index_is_a_tree() {
        let path = std::env::var("FERRY_TEST_FSID").expect("FERRY_TEST_FSID=/path/to/index.fsid");
        let kept = tempfile::tempdir().unwrap();
        let index = Index::open_in(Path::new(&path), kept.path()).unwrap();
        let began = std::time::Instant::now();
        let t = Tree::of(index).unwrap();
        println!("{} entries in {:?}", t.count(), began.elapsed());
        let mut seen = vec![false; t.first.len()];
        let (mut left, mut most) = (t.top.clone(), (0, 0));
        while let Some(n) = left.pop() {
            assert!(!std::mem::replace(&mut seen[n as usize], true));
            let kids = t.kids(n);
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
