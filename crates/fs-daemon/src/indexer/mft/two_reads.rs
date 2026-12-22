//! The file table read twice, so a crawl holds its folders and not its
//! files. The first read keeps folders (about one entry in seven), and the
//! rare file whose record is spread over several. The second read takes the
//! other files a few megabytes of names at a time, sorts them by folder, makes
//! their paths from their folders' and hands them on.
//!
//! One read can't do it: a row goes to the store after its folder's, and a
//! folder's path, and whether exclusions leave it out, are known only once
//! every folder above it has been read, which may be anywhere in the table.

use std::path::{Path, PathBuf};

use super::{
    attributes, base_record, filetime_to_unix, merge_into, read_records, u16_at, u32_at, u64_at,
    Kid, MftFile, Node, Paged, Table, Volume, ATTR_ATTRIBUTE_LIST, ATTR_DATA, ATTR_FILE_NAME,
    ATTR_REPARSE_POINT, ATTR_STANDARD_INFORMATION, NAMESPACE_DOS, NODE_LINK, RECORD_IN_USE,
    RECORD_IS_DIRECTORY, REFERENCE_MASK, REPARSE_MOUNT_POINT, REPARSE_SYMLINK, ROOT_RECORD,
};

const NONE: u32 = u32::MAX;
/// Bytes of names the second read holds before handing its files on, sorted
/// by folder: in record order nearly every file is in another folder than
/// the last, and each change costs a path rebuilt here and a parent looked
/// up by the store.
const HELD_NAMES: usize = 4 << 20;
/// A folder the walk entered: its files are wanted.
const NODE_ENTERED: u8 = 8;

/// The folders of one volume's file table, and the files the second read
/// can't take record by record.
pub struct MftFolders {
    /// Dense: one node per folder or held file, in the order first met.
    table: Table,
    /// Each node's record number.
    number: Paged<u32>,
    /// Each record's node, or `NONE`.
    slot: Paged<u32>,
    /// By record: the names other records give in that folder, and their
    /// bytes, as UTF-16 units. Only until `count_under`.
    files_in: Paged<(u32, u32)>,
    first: Paged<u32>,
    kids: Paged<Kid>,
    bytes: (u64, u64),
}

/// Where the second read's paths are made.
struct Out<'a> {
    top: u32,
    root: &'a Path,
    last: Option<u32>,
    dir: PathBuf,
    file_path: PathBuf,
    chain: Vec<u32>,
}

/// A file of the second read, held until its batch is sorted.
struct Held {
    folder: u32,
    name: (u32, u32),
    file: MftFile,
}

/// A file record the second read takes alone: a base record in use, not a
/// folder, with no attributes in other records.
fn plain_file(record: &[u8]) -> bool {
    let Some(flags) = u16_at(record, 22) else {
        return false;
    };
    flags & RECORD_IN_USE != 0
        && flags & RECORD_IS_DIRECTORY == 0
        && base_record(record) == Some(0)
        && !attributes(record).any(|a| a.kind == ATTR_ATTRIBUTE_LIST)
}

/// The names a record gives itself: (parent record, UTF-16 units).
fn names(record: &[u8]) -> impl Iterator<Item = (u32, &[u8])> {
    attributes(record).filter_map(|attr| {
        if attr.kind != ATTR_FILE_NAME {
            return None;
        }
        let c = attr.content()?;
        if *c.get(65)? == NAMESPACE_DOS {
            return None;
        }
        let parent = (u64_at(c, 0)? & REFERENCE_MASK) as u32;
        Some((parent, c.get(66..66 + 2 * usize::from(*c.get(64)?))?))
    })
}

fn decode(units: &[u8], out: &mut String) {
    out.clear();
    out.extend(
        char::decode_utf16(
            units
                .as_chunks::<2>()
                .0
                .iter()
                .map(|u| u16::from_le_bytes(*u)),
        )
        .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)),
    );
}

/// What the walk sees of a plain file record.
fn plain_file_info(record: &[u8]) -> Option<MftFile> {
    let mut file = MftFile {
        is_dir: false,
        is_symlink: false,
        size: 0,
        mtime: 0,
        ctime: 0,
        attributes: 0,
    };
    for attr in attributes(record) {
        match attr.kind {
            ATTR_STANDARD_INFORMATION => {
                let c = attr.content()?;
                file.ctime = filetime_to_unix(u64_at(c, 0)?);
                file.mtime = filetime_to_unix(u64_at(c, 8)?);
                file.attributes = u32::from(u32_at(c, 32)? as u16);
            }
            ATTR_DATA if !attr.named => {
                if let Some(size) = attr.data_size() {
                    file.size = size;
                }
            }
            ATTR_REPARSE_POINT => {
                if let Some(c) = attr.content() {
                    let tag = u32_at(c, 0)?;
                    file.is_symlink = matches!(tag, REPARSE_SYMLINK | REPARSE_MOUNT_POINT);
                }
            }
            _ => {}
        }
    }
    Some(file)
}

impl MftFolders {
    /// The first read.
    pub fn read(vol: &impl Volume, background: bool) -> Result<Self, String> {
        let mut table = Table::default();
        let mut number = Paged::default();
        let mut slot: Paged<u32> = Paged::default();
        let mut files_in: Paged<(u32, u32)> = Paged::default();
        let grow = |p: &mut Paged<u32>, at: usize| {
            if at >= p.len() {
                p.resize(at + 1, NONE);
            }
        };
        let bytes = read_records(vol, background, |n, rec| {
            let Some(base) = base_record(rec) else { return };
            let at = if base == 0 { n } else { base };
            // An extension record read first already holds its base.
            let held = slot.get(at as usize).is_some_and(|&s| s != NONE);
            if !held && plain_file(rec) {
                for (parent, units) in names(rec) {
                    let p = parent as usize;
                    if p >= files_in.len() {
                        files_in.resize(p + 1, (0, 0));
                    }
                    files_in[p].0 += 1;
                    files_in[p].1 += (units.len() / 2) as u32;
                }
                return;
            }
            grow(&mut slot, at as usize);
            if slot[at as usize] == NONE {
                slot[at as usize] = table.nodes.len() as u32;
                table.nodes.push(Node::default());
                number.push(at);
            }
            let _ = merge_into(&mut table, slot[at as usize], base == 0, rec);
        })?;
        grow(&mut slot, ROOT_RECORD as usize);
        let root = slot[ROOT_RECORD as usize];
        if root == NONE || !table.nodes[root as usize].in_use() {
            return Err("$MFT has no root directory".into());
        }
        table.names.seal();

        let n = table.nodes.len();
        let mut first = Paged::filled(n + 1, 0u32);
        let each_link = |table: &Table, f: &mut dyn FnMut(u32, u32, u32)| {
            for child in 0..n {
                let rec = number[child];
                if !table.nodes[child].in_use() || rec == ROOT_RECORD {
                    continue;
                }
                for link in table.links_of(child as u32) {
                    let parent = table.links[link as usize].parent as usize;
                    if parent < slot.len() && slot[parent] != NONE {
                        f(slot[parent], child as u32, link);
                    }
                }
            }
        };
        each_link(&table, &mut |parent, _, _| first[parent as usize + 1] += 1);
        for i in 1..=n {
            first[i] += first[i - 1];
        }
        let mut kids = Paged::filled(first[n] as usize, Kid { child: 0, link: 0 });
        each_link(&table, &mut |parent, child, link| {
            let at = &mut first[parent as usize];
            kids[*at as usize] = Kid { child, link };
            *at += 1;
        });
        for i in (1..=n).rev() {
            first[i] = first[i - 1];
        }
        first[0] = 0;
        Ok(Self {
            table,
            number,
            slot,
            files_in,
            first,
            kids,
            bytes,
        })
    }

    /// Heap held, by part, for logs and benchmarks.
    pub fn heap_parts(&self) -> [(&'static str, usize); 7] {
        [
            ("records", self.table.nodes.heap_bytes()),
            ("names' places", self.table.links.heap_bytes()),
            ("names", self.table.names.heap_bytes()),
            (
                "record numbers",
                self.number.heap_bytes() + self.slot.heap_bytes(),
            ),
            ("files' counts", self.files_in.heap_bytes()),
            ("folder starts", self.first.heap_bytes()),
            ("children", self.kids.heap_bytes()),
        ]
    }

    /// Bytes of the table read, and its size.
    pub fn bytes_read(&self) -> (u64, u64) {
        self.bytes
    }

    fn children_of(&self, node: u32) -> impl Iterator<Item = Kid> + '_ {
        let d = node as usize;
        let range = if d + 1 < self.first.len() {
            self.first[d] as usize..self.first[d + 1] as usize
        } else {
            0..0
        };
        range.map(|i| self.kids[i])
    }

    fn opens(&self, node: u32) -> bool {
        let n = &self.table.nodes[node as usize];
        n.is_dir() && n.flags & NODE_LINK == 0
    }

    fn file(&self, node: u32) -> MftFile {
        let n = &self.table.nodes[node as usize];
        MftFile {
            is_dir: n.is_dir(),
            is_symlink: n.flags & NODE_LINK != 0,
            size: if n.is_dir() { 0 } else { n.size },
            mtime: n.mtime,
            ctime: n.ctime,
            attributes: u32::from(n.attributes),
        }
    }

    fn find(&self, root: &Path) -> Result<u32, String> {
        let mut at = self.slot[ROOT_RECORD as usize];
        for part in root.components() {
            let std::path::Component::Normal(part) = part else {
                continue;
            };
            let want = part.to_string_lossy().to_lowercase();
            at = self
                .children_of(at)
                .find(|k| self.table.name(k.link).to_lowercase() == want)
                .map(|k| k.child)
                .ok_or_else(|| format!("{} is not in the file table", root.display()))?;
        }
        Ok(at)
    }

    /// Entries the walk would visit under `root`, with no exclusions, and the
    /// bytes of their names (UTF-16 units for files', which is exact for
    /// ASCII names). Frees the files' counts it reads.
    pub fn count_under(&mut self, root: &Path) -> Result<(usize, usize), String> {
        let mut stack = vec![self.find(root)?];
        let (mut entries, mut name_bytes) = (0, 0);
        while let Some(node) = stack.pop() {
            entries += 1;
            if !self.opens(node) {
                continue;
            }
            let rec = self.number[node as usize] as usize;
            if rec < self.files_in.len() {
                let (count, units) = self.files_in[rec];
                entries += count as usize;
                name_bytes += units as usize;
            }
            for kid in self.children_of(node) {
                name_bytes += self.table.name(kid.link).len();
                stack.push(kid.child);
            }
        }
        self.files_in = Paged::default();
        Ok((entries, name_bytes))
    }

    /// Visits `root`'s folders (and held files) each before its contents,
    /// then reads the table again and visits each other file under a folder
    /// it entered. `visit` returns false to leave a path out, and a folder's
    /// subtree; its answer for a file of the second read is not used.
    /// Unlike [`MftIndex::walk`](super::MftIndex::walk), a read that fails
    /// in the second read fails after the folders were visited.
    pub fn walk(
        mut self,
        vol: &impl Volume,
        root: &Path,
        background: bool,
        mut visit: impl FnMut(&Path, &MftFile) -> bool,
    ) -> Result<(), String> {
        let top = self.find(root)?;
        self.files_in = Paged::default();
        let mut stack = vec![(top, root.to_path_buf())];
        while let Some((node, path)) = stack.pop() {
            let file = self.file(node);
            if !visit(&path, &file) || !self.opens(node) {
                continue;
            }
            self.table.nodes[node as usize].flags |= NODE_ENTERED;
            for kid in self.children_of(node) {
                stack.push((kid.child, path.join(self.table.name(kid.link))));
            }
        }
        self.kids = Paged::default();
        self.first = Paged::default();

        let mut out = Out {
            top,
            root,
            last: None,
            dir: PathBuf::new(),
            file_path: PathBuf::new(),
            chain: Vec::new(),
        };
        let mut held: Vec<Held> = Vec::new();
        let mut held_names = String::new();
        let mut name = String::new();
        let mut seen: Vec<(u32, String)> = Vec::new();
        read_records(vol, background, |n, rec| {
            let held_rec = (n as usize) < self.slot.len() && self.slot[n as usize] != NONE;
            if held_rec || !plain_file(rec) {
                return;
            }
            let Some(file) = plain_file_info(rec) else {
                return;
            };
            seen.clear();
            for (parent, units) in names(rec) {
                let p = parent as usize;
                let Some(&folder) = self.slot.get(p) else {
                    continue;
                };
                if folder == NONE || self.table.nodes[folder as usize].flags & NODE_ENTERED == 0 {
                    continue;
                }
                decode(units, &mut name);
                if seen.iter().any(|(f, s)| *f == folder && *s == name) {
                    continue;
                }
                let at = held_names.len() as u32;
                held_names.push_str(&name);
                held.push(Held {
                    folder,
                    name: (at, name.len() as u32),
                    file,
                });
                seen.push((folder, std::mem::take(&mut name)));
            }
            if held_names.len() >= HELD_NAMES {
                self.hand_on(&mut held, &mut held_names, &mut out, &mut visit);
            }
        })?;
        self.hand_on(&mut held, &mut held_names, &mut out, &mut visit);
        Ok(())
    }

    /// Visits the files held, folder by folder.
    fn hand_on(
        &self,
        held: &mut Vec<Held>,
        names: &mut String,
        out: &mut Out<'_>,
        visit: &mut impl FnMut(&Path, &MftFile) -> bool,
    ) {
        held.sort_by_key(|h| h.folder);
        for h in held.drain(..) {
            if out.last != Some(h.folder) {
                self.path_of(h.folder, out.top, out.root, &mut out.chain, &mut out.dir);
                out.last = Some(h.folder);
            }
            let (at, len) = (h.name.0 as usize, h.name.1 as usize);
            out.file_path.clear();
            out.file_path.push(&out.dir);
            out.file_path.push(&names[at..at + len]);
            visit(&out.file_path, &h.file);
        }
        names.clear();
    }

    /// The path of an entered folder, from its names up to `top`, into
    /// `out`; `chain` is room for the names' links.
    fn path_of(
        &self,
        mut node: u32,
        top: u32,
        root: &Path,
        chain: &mut Vec<u32>,
        out: &mut PathBuf,
    ) {
        chain.clear();
        while node != top {
            let Some(link) = self.table.links_of(node).next() else {
                break;
            };
            chain.push(link);
            let parent = self.table.links[link as usize].parent as usize;
            match self.slot.get(parent) {
                Some(&p) if p != NONE && chain.len() < 4096 => node = p,
                _ => break,
            }
        }
        out.clear();
        out.push(root);
        for &link in chain.iter().rev() {
            out.push(self.table.name(link));
        }
    }
}
