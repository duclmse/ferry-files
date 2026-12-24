//! Changing a PDF's outline (its headings, which PDFium only reads): the headings with what each
//! is in the file, the changes made to a list of them, and the PDF saved with them.
//!
//! A PDF is changed by adding to its end (`pdf_file.rs`), so its pages keep their exact bytes, and
//! a heading left alone keeps what it had: the place on its page, its colour, a link to the web.
//! It also means a heading deleted is still in the file for whoever looks into its bytes, and the
//! file grows a little with each save.

use super::pdf::{HEADINGS_MAX, LEVELS_MAX};
use super::pdf_file::{DAMAGED, Dict, Obj, PdfFile, Ref};
use crate::Device;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Read, Seek};
use std::sync::Arc;

/// What a heading is in the file.
#[derive(Debug, PartialEq)]
struct Was {
    at: Ref,
    dict: Dict,
    title: String,
    page: Option<usize>,
}

/// A heading being edited.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub title: String,
    /// 1 for the top level; at most one more than the heading before it.
    pub level: usize,
    /// From 1. None when it goes nowhere in the PDF.
    pub page: Option<usize>,
    /// Where it goes instead: a web address, or "Another file".
    pub link: Option<String>,
    /// None for a heading added.
    was: Option<Arc<Was>>,
}

impl Item {
    /// Whether it goes elsewhere than in the file.
    fn moved(&self) -> bool {
        self.was.as_ref().is_none_or(|w| w.page != self.page)
    }

    pub fn go_to(&mut self, page: usize) {
        self.page = Some(page);
        self.link = None;
    }
}

/// Where the headings under `items[i]` end.
pub fn end(items: &[Item], i: usize) -> usize {
    let level = items[i].level;
    (i + 1..items.len())
        .find(|&k| items[k].level <= level)
        .unwrap_or(items.len())
}

/// The heading before `items[i]` on its level, under the same one.
fn before(items: &[Item], i: usize) -> Option<usize> {
    let level = items[i].level;
    (0..i)
        .rev()
        .find(|&k| items[k].level <= level)
        .filter(|&k| items[k].level == level)
}

/// Adds a heading for `page` after the last one at or before that page, on its level (or on that
/// of the headings under it, which stay under it). Returns where it is.
pub fn add(items: &mut Vec<Item>, title: String, page: usize) -> usize {
    let last = items
        .iter()
        .rposition(|h| h.page.is_some_and(|p| p <= page));
    let at = last.map_or(0, |k| k + 1);
    let level = last
        .map_or(1, |k| items[k].level)
        .max(items.get(at).map_or(1, |h| h.level));
    items.insert(
        at,
        Item {
            title,
            level,
            page: Some(page),
            link: None,
            was: None,
        },
    );
    at
}

/// The changes made to a heading together with those under it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Move {
    /// Before the heading before it on its level.
    Up,
    Down,
    /// Under the heading before it.
    In,
    /// Out of the heading it's under, and after it.
    Out,
}

/// Where `items[i]` would be moved to and by how many levels: the range to turn about, by how
/// much, and where the heading ends up.
fn plan(items: &[Item], i: usize, m: Move) -> Option<(std::ops::Range<usize>, usize, usize)> {
    let to = end(items, i);
    match m {
        Move::Up => before(items, i).map(|b| (b..to, i - b, b)),
        Move::Down => (to < items.len() && items[to].level == items[i].level).then(|| {
            let next = end(items, to);
            (i..next, to - i, i + next - to)
        }),
        Move::In => {
            let deepest = items[i..to].iter().map(|h| h.level).max()?;
            (before(items, i).is_some() && deepest < LEVELS_MAX).then_some((i..to, 0, i))
        }
        Move::Out => {
            let under = (0..i).rev().find(|&k| items[k].level < items[i].level)?;
            let last = end(items, under);
            Some((i..last, to - i, i + last - to))
        }
    }
}

pub fn can_move(items: &[Item], i: usize, m: Move) -> bool {
    plan(items, i, m).is_some()
}

/// Moves `items[i]` with the headings under it. Returns where it is after.
pub fn shift(items: &mut [Item], i: usize, m: Move) -> Option<usize> {
    let (range, by, at) = plan(items, i, m)?;
    let own = i..end(items, i);
    for h in &mut items[own] {
        match m {
            Move::In => h.level += 1,
            Move::Out => h.level -= 1,
            Move::Up | Move::Down => {}
        }
    }
    items[range].rotate_left(by);
    Some(at)
}

/// The PDF's headings, to change.
pub fn read<R: Read + Seek>(r: R) -> Result<Vec<Item>, String> {
    Ok(Parts::of(r)?.items)
}

/// A PDF's headings, and what writing others needs.
struct Parts<R> {
    file: PdfFile<R>,
    root: Ref,
    catalog: Dict,
    pages: Vec<Page>,
    items: Vec<Item>,
}

struct Page {
    at: Ref,
    /// The page's top edge in its own points; None when it's turned or doesn't say, and a heading
    /// then names the page alone.
    top: Option<Obj>,
}

impl<R: Read + Seek> Parts<R> {
    fn of(r: R) -> Result<Self, String> {
        let mut file = PdfFile::open(r)?;
        if file.trailer.get("Encrypt").is_some_and(|e| *e != Obj::Null) {
            return Err(
                "This PDF is encrypted, so Ferry can't change its contents list. A copy saved \
                 without encryption can be changed."
                    .into(),
            );
        }
        let Some(&Obj::Ref(root)) = file.trailer.get("Root") else {
            return Err(DAMAGED.into());
        };
        let Obj::Dict(catalog) = file.object(root)? else {
            return Err(DAMAGED.into());
        };
        if signed(&mut file, &catalog)? {
            return Err(
                "This PDF is digitally signed, and any change would break the signature. Change \
                 a copy without one instead."
                    .into(),
            );
        }
        let mut parts = Parts {
            pages: pages(&mut file, &catalog)?,
            file,
            root,
            catalog,
            items: vec![],
        };
        parts.items = parts.headings()?;
        Ok(parts)
    }

    fn headings(&mut self) -> Result<Vec<Item>, String> {
        let numbers: HashMap<Ref, usize> = (self.pages.iter().enumerate())
            .map(|(i, p)| (p.at, i + 1))
            .collect();
        let mut names = None;
        let mut out = vec![];
        let mut seen = HashSet::new();
        let Obj::Dict(top) = self.file.value(&self.catalog, "Outlines")? else {
            return Ok(out);
        };
        // Those still to read, the next one last.
        let mut todo: Vec<(Obj, usize)> = top
            .get("First")
            .map(|f| (f.clone(), 1))
            .into_iter()
            .collect();
        while let Some((o, level)) = todo.pop() {
            let at = match o {
                Obj::Ref(at) => at,
                Obj::Null => continue,
                _ => return Err(DAMAGED.into()),
            };
            // A list going round in circles, or one bigger than is shown: saving would lose some.
            if !seen.insert(at) {
                return Err(DAMAGED.into());
            }
            if out.len() >= HEADINGS_MAX || level > LEVELS_MAX {
                return Err("This PDF's contents list is too big to change here.".into());
            }
            let dict = match self.file.object(at)? {
                Obj::Dict(d) => d,
                Obj::Null => continue,
                _ => return Err(DAMAGED.into()),
            };
            todo.extend(dict.get("Next").map(|n| (n.clone(), level)));
            todo.extend(dict.get("First").map(|n| (n.clone(), level + 1)));
            let title = match self.file.value(&dict, "Title")? {
                // A heading is one line, and PDFium has a space for a line break too.
                Obj::Str(s) => (text(&s).replace(|c: char| c < ' ', " "))
                    .trim()
                    .to_string(),
                _ => String::new(),
            };
            let (page, link) = self.goes_to(&dict, &numbers, &mut names)?;
            out.push(Item {
                title: title.clone(),
                level,
                page,
                link,
                was: Some(Arc::new(Was {
                    at,
                    dict,
                    title,
                    page,
                })),
            });
        }
        Ok(out)
    }

    /// The page a heading goes to, or where else.
    fn goes_to(
        &mut self,
        d: &Dict,
        numbers: &HashMap<Ref, usize>,
        names: &mut Option<HashMap<Vec<u8>, Obj>>,
    ) -> Result<(Option<usize>, Option<String>), String> {
        let mut to = self.file.value(d, "Dest")?;
        if to == Obj::Null
            && let Obj::Dict(a) = self.file.value(d, "A")?
        {
            let kind = self.file.value(&a, "S")?;
            if kind.is_name("GoTo") {
                to = self.file.value(&a, "D")?;
            } else if kind.is_name("URI") {
                return Ok(match self.file.value(&a, "URI")? {
                    Obj::Str(s) => (None, Some(String::from_utf8_lossy(&s).into_owned())),
                    _ => (None, None),
                });
            } else if kind.is_name("GoToR") || kind.is_name("Launch") {
                return Ok((None, Some("Another file".into())));
            }
        }
        if let Obj::Name(n) | Obj::Str(n) = &to {
            if names.is_none() {
                *names = Some(self.named_places()?);
            }
            let named = names.as_ref().and_then(|m| m.get(n)).cloned();
            to = self.file.resolve(&named.unwrap_or(Obj::Null))?;
            if let Obj::Dict(d) = &to {
                to = self.file.value(d, "D")?;
            }
        }
        let page = match to {
            Obj::Arr(a) => match a.first() {
                Some(Obj::Ref(r)) => numbers.get(r).copied(),
                Some(Obj::Int(n)) => usize::try_from(*n)
                    .ok()
                    .filter(|n| *n < self.pages.len())
                    .map(|n| n + 1),
                _ => None,
            },
            _ => None,
        };
        Ok((page, None))
    }

    /// The places the PDF gives names to.
    fn named_places(&mut self) -> Result<HashMap<Vec<u8>, Obj>, String> {
        let mut out = HashMap::new();
        if let Obj::Dict(d) = self.file.value(&self.catalog, "Dests")? {
            out.extend(d.0);
        }
        let Obj::Dict(names) = self.file.value(&self.catalog, "Names")? else {
            return Ok(out);
        };
        let mut todo: Vec<Obj> = names.get("Dests").cloned().into_iter().collect();
        let mut seen = HashSet::new();
        while let Some(o) = todo.pop() {
            if let Obj::Ref(r) = o
                && !seen.insert(r)
            {
                continue;
            }
            let Obj::Dict(node) = self.file.resolve(&o)? else {
                continue;
            };
            if let Obj::Arr(kids) = self.file.value(&node, "Kids")? {
                todo.extend(kids);
            }
            if let Obj::Arr(pairs) = self.file.value(&node, "Names")? {
                for p in pairs.as_chunks::<2>().0 {
                    if let Obj::Str(k) = self.file.resolve(&p[0])? {
                        out.insert(k, p[1].clone());
                    }
                }
            }
        }
        Ok(out)
    }

    /// The bytes to add to the file for its outline to be `items`; None when it is already.
    fn update(&mut self, items: &[Item]) -> Result<Option<Vec<u8>>, String> {
        let mut free = self.file.next;
        let mut new = || {
            let n = free;
            free += 1;
            (n, 0)
        };
        let refs: Vec<Ref> = items
            .iter()
            .map(|h| h.was.as_ref().map_or_else(&mut new, |w| w.at))
            .collect();
        let mut objs = BTreeMap::new();

        let was_top = self.catalog.get("Outlines").cloned();
        let top_dict = match self.file.value(&self.catalog, "Outlines")? {
            Obj::Dict(d) => d,
            _ => Dict::default(),
        };
        let top = match (&was_top, items.is_empty()) {
            (Some(Obj::Ref(r)), _) => *r,
            (None, true) => return Ok(None),
            _ => {
                let top = new();
                self.catalog.set("Outlines", Obj::Ref(top));
                objs.insert(self.root, Obj::Dict(self.catalog.clone()));
                top
            }
        };

        // Each heading's place among the others: the headings right under each, the top last.
        let mut under: Vec<Vec<usize>> = vec![vec![]; items.len() + 1];
        let mut parents = Vec::with_capacity(items.len());
        let mut path: Vec<usize> = vec![];
        for (i, h) in items.iter().enumerate() {
            path.truncate(h.level.max(1) - 1);
            let parent = path.last().copied().unwrap_or(items.len());
            parents.push(parent);
            under[parent].push(i);
            path.push(i);
        }
        // How many show under each when it's open. One that was closed with headings under it
        // stays closed.
        let mut shown = vec![0i64; items.len() + 1];
        let closed = |i: usize| {
            (items[i].was.as_ref())
                .is_some_and(|w| matches!(w.dict.get("Count"), Some(Obj::Int(n)) if *n < 0))
        };
        for i in (0..items.len()).rev() {
            shown[parents[i]] += 1 + if closed(i) { 0 } else { shown[i] };
        }
        let links = |d: &mut Dict, i: usize| {
            let at = |k: Option<&usize>| k.map(|&k| Obj::Ref(refs[k]));
            d.put("First", at(under[i].first()));
            d.put("Last", at(under[i].last()));
        };

        for (i, h) in items.iter().enumerate() {
            let mut d = h
                .was
                .as_ref()
                .map_or_else(Dict::default, |w| w.dict.clone());
            if h.was.as_ref().is_none_or(|w| w.title != h.title) {
                d.set("Title", Obj::Str(text_bytes(&h.title)));
            }
            let parent = refs.get(parents[i]).copied().unwrap_or(top);
            d.set("Parent", Obj::Ref(parent));
            let beside = &under[parents[i]];
            // The headings under one are in order, so this finds it.
            let k = beside.partition_point(|&k| k < i);
            let at = |k: Option<&usize>| k.map(|&k| Obj::Ref(refs[k]));
            d.put("Prev", at(k.checked_sub(1).and_then(|k| beside.get(k))));
            d.put("Next", at(beside.get(k + 1)));
            links(&mut d, i);
            let count = if closed(i) { -shown[i] } else { shown[i] };
            // A 0 written for none is as good as leaving it out.
            if count != 0 || d.get("Count") != Some(&Obj::Int(0)) {
                d.put("Count", (count != 0).then_some(Obj::Int(count)));
            }
            if h.moved()
                && let Some(n) = h.page
            {
                let page = (n.checked_sub(1))
                    .and_then(|n| self.pages.get(n))
                    .ok_or_else(|| format!("This PDF has no page {n}."))?;
                let top = page.top.clone().unwrap_or(Obj::Null);
                d.remove("A");
                d.remove("SE");
                d.set(
                    "Dest",
                    Obj::Arr(vec![
                        Obj::Ref(page.at),
                        Obj::name("XYZ"),
                        Obj::Null,
                        top,
                        Obj::Null,
                    ]),
                );
            }
            if h.was.as_ref().is_none_or(|w| w.dict != d) {
                objs.insert(refs[i], Obj::Dict(d));
            }
        }
        let mut d = top_dict.clone();
        if d.0.is_empty() {
            d.set("Type", Obj::name("Outlines"));
        }
        links(&mut d, items.len());
        let count = shown[items.len()];
        d.put("Count", (count != 0).then_some(Obj::Int(count)));
        if d != top_dict {
            objs.insert(top, Obj::Dict(d));
        }
        if objs.is_empty() {
            return Ok(None);
        }
        self.file.update(&objs).map(Some)
    }
}

fn signed<R: Read + Seek>(f: &mut PdfFile<R>, catalog: &Dict) -> Result<bool, String> {
    if f.value(catalog, "Perms")? != Obj::Null {
        return Ok(true);
    }
    let Obj::Dict(form) = f.value(catalog, "AcroForm")? else {
        return Ok(false);
    };
    // The first bit: there's a signature.
    Ok(matches!(f.value(&form, "SigFlags")?, Obj::Int(n) if n & 1 == 1))
}

/// The pages in order.
fn pages<R: Read + Seek>(f: &mut PdfFile<R>, catalog: &Dict) -> Result<Vec<Page>, String> {
    let mut out = vec![];
    let mut seen = HashSet::new();
    let first = catalog.get("Pages").cloned().unwrap_or(Obj::Null);
    // A page takes its size and turn from what it's in when it doesn't say.
    let mut todo = vec![(first, Obj::Null, Obj::Null)];
    while let Some((o, size, turn)) = todo.pop() {
        let Obj::Ref(at) = o else {
            return Err(DAMAGED.into());
        };
        let Obj::Dict(d) = f.object(at)? else {
            return Err(DAMAGED.into());
        };
        let own = |v: Obj, or: Obj| if v == Obj::Null { or } else { v };
        let size = own(f.value(&d, "MediaBox")?, size);
        let turn = own(f.value(&d, "Rotate")?, turn);
        if let Obj::Arr(kids) = f.value(&d, "Kids")? {
            // The same pages twice in it would go round for ever.
            if !seen.insert(at) {
                return Err(DAMAGED.into());
            }
            let kids = kids.into_iter().rev();
            todo.extend(kids.map(|k| (k, size.clone(), turn.clone())));
            continue;
        }
        let shown = own(f.value(&d, "CropBox")?, size);
        let top = match shown {
            Obj::Arr(a) if a.len() == 4 && matches!(turn, Obj::Null | Obj::Int(0)) => {
                let (b, t) = (f.resolve(&a[1])?, f.resolve(&a[3])?);
                match (b.number(), t.number()) {
                    (Some(x), Some(y)) => Some(if x > y { b } else { t }),
                    _ => None,
                }
            }
            _ => None,
        };
        out.push(Page { at, top });
    }
    Ok(out)
}

/// A text string of a PDF: UTF-16 or UTF-8 when it says so, else PDF's own one-byte letters.
fn text(b: &[u8]) -> String {
    let wide = |b: &[u8], of: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = b.as_chunks::<2>().0.iter().map(|c| of(*c)).collect();
        String::from_utf16_lossy(&units)
    };
    match b {
        [0xFE, 0xFF, b @ ..] => wide(b, u16::from_be_bytes),
        [0xFF, 0xFE, b @ ..] => wide(b, u16::from_le_bytes),
        [0xEF, 0xBB, 0xBF, b @ ..] => String::from_utf8_lossy(b).into_owned(),
        b => b
            .iter()
            .map(|&b| match b {
                0x18..=0x1F => LOW[(b - 0x18) as usize],
                0x80..=0xA0 => HIGH[(b - 0x80) as usize],
                b => b as char,
            })
            .collect(),
    }
}

/// The letters of PDFDocEncoding that aren't Latin-1's.
const LOW: [char; 8] = ['˘', 'ˇ', 'ˆ', '˙', '˝', '˛', '˚', '˜'];
const HIGH: [char; 33] = [
    '•', '†', '‡', '…', '—', '–', 'ƒ', '⁄', '‹', '›', '−', '‰', '„', '“', '”', '‘', '’', '‚', '™',
    'ﬁ', 'ﬂ', 'Ł', 'Œ', 'Š', 'Ÿ', 'Ž', 'ı', 'ł', 'œ', 'š', 'ž', '\u{FFFD}', '€',
];

fn text_bytes(s: &str) -> Vec<u8> {
    if s.bytes().all(|b| (0x20..0x7f).contains(&b)) {
        return s.as_bytes().to_vec();
    }
    [0xFE, 0xFF]
        .into_iter()
        .chain(s.encode_utf16().flat_map(u16::to_be_bytes))
        .collect()
}

/// A file in the temporary folder, deleted when this is dropped.
struct Temp(std::path::PathBuf);

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// The headings of the PDF at `path` on `dev`, and the version of it they're from, for `save`.
pub fn open(dev: &Device, path: &str) -> Result<(Vec<Item>, String), String> {
    let gone = || "This PDF isn't there any more.".to_string();
    let version = dev
        .version(path)
        .map_err(|e| e.to_string())?
        .ok_or_else(gone)?;
    let super::pdfium::Input::Reader(r) = super::pdfium::reader_of(dev, path)? else {
        return Err(gone());
    };
    Ok((read(std::io::BufReader::new(r))?, version))
}

/// What `save` did.
pub struct Saved {
    pub version: String,
    /// The PDF's size and time now.
    pub entry: Option<crate::Entry>,
}

/// Writes `items` as the outline of the PDF at `path`, whose `version` they were read from. The
/// PDF is made in the temporary folder and read back first, so a mistake here can't reach the
/// file; the device keeps a backup of the old one.
pub fn save(dev: &Device, path: &str, items: &[Item], version: &str) -> Result<Saved, String> {
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let tmp = Temp(std::env::temp_dir().join(format!(
        "ferry-files-pdf-outline-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    )));
    let read_version = dev
        .read_to(path, &tmp.0, &mut |_| {}, &AtomicBool::new(false))
        .map_err(|e| e.to_string())?;
    if read_version != version {
        return Err(
            "The PDF was changed elsewhere since you started editing its contents, so nothing \
             was saved. Discard your changes and edit them again."
                .into(),
        );
    }
    let failed = |e: std::io::Error| format!("Couldn't make the changed PDF: {e}");
    let opened = || std::fs::File::open(&tmp.0).map_err(failed);
    let pages = {
        let mut parts = Parts::of(std::io::BufReader::new(opened()?))?;
        if let Some(more) = parts.update(items)? {
            // Let go of before it's written to, for Windows.
            let pages = parts.pages.len();
            drop(parts);
            let mut f = std::fs::OpenOptions::new()
                .append(true)
                .open(&tmp.0)
                .map_err(failed)?;
            std::io::Write::write_all(&mut f, &more).map_err(failed)?;
            Some(pages)
        } else {
            None
        }
    };
    if let Some(pages) = pages {
        check(&tmp.0, items, pages)?;
        let r = dev
            .write_from(path, &tmp.0, Some(version), false)
            .map_err(|e| e.to_string())?;
        return Ok(Saved {
            version: r.version,
            entry: dev.stat(path).ok().flatten(),
        });
    }
    Ok(Saved {
        version: read_version,
        entry: dev.stat(path).ok().flatten(),
    })
}

/// Whether the PDF written at `tmp` has `items` as its outline, as read here and by PDFium.
fn check(tmp: &std::path::Path, items: &[Item], pages: usize) -> Result<(), String> {
    const WRONG: &str =
        "The changed PDF didn't read back right, so it wasn't saved. Your PDF is as it was.";
    let opened = || {
        std::fs::File::open(tmp)
            .map(std::io::BufReader::new)
            .map_err(|e| format!("Couldn't read the changed PDF: {e}"))
    };
    let again = read(opened()?)?;
    let same = |a: &Item, b: &Item| (&a.title, a.level, a.page) == (&b.title, b.level, b.page);
    if again.len() != items.len() || !again.iter().zip(items).all(|(a, b)| same(a, b)) {
        return Err(WRONG.into());
    }
    if super::pdfium::pdfium().is_none() {
        return Ok(());
    }
    let doc = super::pdfium::open_input(super::pdfium::Input::Reader(Box::new(opened()?)))?;
    let shown = super::pdf::bookmarks(&doc);
    let there = doc.hold().page_count(&doc);
    // Only what was changed must read the same there: PDFium may read an odd heading left alone
    // differently.
    let same = |(title, level, page): &(String, usize, Option<usize>), h: &Item| {
        *level == h.level
            && (h.was.as_ref().is_some_and(|w| w.title == h.title) || *title == h.title)
            && (!h.moved() || *page == h.page)
    };
    if there != pages
        || shown.len() != items.len()
        || !shown.iter().zip(items).all(|(a, b)| same(a, b))
    {
        return Err(WRONG.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests;
