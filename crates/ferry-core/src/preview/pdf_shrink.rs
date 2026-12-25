//! A PDF written again in fewer bytes, with nothing on its pages changed: only the objects in use
//! (each change saved to a PDF leaves the old ones in it), streams compressed as well as deflate
//! can, the same picture or font once however many copies there are, and small objects packed
//! together. Pictures already compressed another way (JPEG and the like) keep their bytes.

use super::pdf_file::{Dict, Obj, Objects, PdfFile, Ref, catalog, encrypted};
use super::pdf_outline::Temp;
use super::pdf_write::{Files, Item, Job, Watch, write};
use crate::Device;
use std::collections::HashMap;
use std::io::{Read, Seek, Write};
use std::path::Path;

/// The most a stream is unpacked to, to compress it better; a bigger one is copied as it is.
const UNPACK_MAX: u64 = 256 << 20;

/// What was saved, and how.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Shrunk {
    pub before: u64,
    pub after: u64,
    /// Bytes saved in streams compressed better.
    pub packed: u64,
    /// Objects that were the same as another.
    pub merged: usize,
}

/// A PDF made smaller, in the temporary folder till it's saved or this is dropped.
pub struct Smaller {
    made: Temp,
    /// The version of the PDF it's made from.
    version: String,
    pub was: u64,
    pub now: u64,
}

impl Smaller {
    /// Whether it saves enough to be worth it: a hundredth.
    pub fn worth_it(&self) -> bool {
        self.now < self.was - self.was / 100
    }

    /// Saves it beside the PDF at `path`, never over a file there. Its path.
    pub fn save_beside(&self, dev: &Device, path: &str) -> Result<String, String> {
        let name = crate::device::basename(path);
        let stem = super::pdf_pages::stem(name);
        crate::files::put_beside(dev, path, &format!("{stem} (smaller).pdf"), &self.made.0)
    }

    /// Saves it over the PDF at `path`, which the device backs up.
    pub fn replace(&self, dev: &Device, path: &str) -> Result<(), String> {
        dev.write_from(path, &self.made.0, Some(&self.version), false)
            .map(drop)
            .map_err(|e| e.to_string())
    }
}

/// Makes the PDF at `path` smaller, in the temporary folder, and checks that it still has the same
/// pages and contents.
pub fn make(dev: &Device, path: &str, watch: Watch) -> Result<Smaller, String> {
    let size = dev.stat(path).ok().flatten().map_or(0, |e| e.size);
    let from = Temp::new("pdf-from");
    let version = super::pdf_pages::fetch(dev, path, &from, size, watch, (0.0, 0.3))?;
    let made = Temp::new("pdf-smaller");
    let far = |f: f64| (watch.far)(0.3 + 0.7 * f);
    let s = shrink(&from.0, &made.0, Watch { far: &far, ..watch })?;
    if s.after < s.before && super::pdfium::pdfium().is_some() {
        let doc = |t: &Temp| super::pdf_pages::shown(&t.0);
        let (a, b) = (doc(&from)?, doc(&made)?);
        if a != b {
            return Err(
                "The smaller PDF didn't read back right, so it wasn't saved. Your PDF is \
                        as it was."
                    .into(),
            );
        }
    }
    Ok(Smaller {
        made,
        version,
        was: s.before,
        now: s.after,
    })
}

/// Writes the PDF at `from` to `to`, smaller. It can come out bigger, when there was nothing to
/// save: `to` isn't worth keeping then.
pub fn shrink(from: &Path, to: &Path, watch: Watch) -> Result<Shrunk, String> {
    let failed = |e: std::io::Error| format!("Couldn't write the smaller PDF: {e}");
    let read = std::fs::File::open(from).map_err(|e| format!("Couldn't read the PDF: {e}"))?;
    let before = read.metadata().map_err(failed)?.len();
    let out = std::io::BufWriter::new(std::fs::File::create(to).map_err(failed)?);
    let mut done = smaller(std::io::BufReader::new(read), out, watch)?;
    done.before = before;
    done.after = std::fs::metadata(to).map_err(failed)?.len();
    Ok(done)
}

fn smaller<R: Read + Seek, W: Write>(r: R, w: W, watch: Watch) -> Result<Shrunk, String> {
    let mut files = Files::default();
    let (from, version) = files.add_file(PdfFile::open(r)?)?;
    if encrypted(&from) {
        return Err(
            "This PDF is encrypted, so Ferry can't make it smaller. A copy saved without \
                    encryption can be."
                .into(),
        );
    }
    let (_, root) = catalog(&mut files, &from)?;
    if super::pdf_outline::signed(&mut files, &root)? {
        return Err(
            "This PDF is digitally signed, and writing it again would break the signature.".into(),
        );
    }
    let mut trailer = Dict::default();
    for k in ["Root", "Info", "ID"] {
        trailer.put(k, from.get(k).cloned());
    }
    let job = Job {
        trailer,
        version,
        tight: true,
    };
    write(&mut files, job, w, watch)
}

/// The one `r` is the same as, through those in between.
pub(super) fn last(same: &HashMap<Ref, Ref>, mut r: Ref) -> Ref {
    while let Some(to) = same.get(&r) {
        r = *to;
    }
    r
}

/// Whether two objects like this one can be one. Two pages, notes or form fields that say the same
/// are still two.
fn can_merge(i: &Item) -> bool {
    if i.stream.is_some() {
        return true;
    }
    match &i.obj {
        Obj::Dict(d) => d.get("Type").is_some_and(|t| {
            ["Font", "FontDescriptor", "Encoding", "ExtGState"]
                .iter()
                .any(|n| t.is_name(n))
        }),
        // A font's widths.
        Obj::Arr(a) => a.iter().all(|o| o.number().is_some()),
        _ => false,
    }
}

/// The objects that say the same as another, and which. Fonts come to be the same once what they
/// refer to is, so it's gone over till nothing more is.
pub(super) fn duplicates(order: &[Ref], items: &HashMap<Ref, Item>) -> HashMap<Ref, Ref> {
    let mut same: HashMap<Ref, Ref> = HashMap::new();
    let mut left: Vec<Ref> = (order.iter().copied())
        .filter(|r| can_merge(&items[r]))
        .collect();
    loop {
        let mut first: HashMap<blake3::Hash, Ref> = HashMap::new();
        let mut found = vec![];
        for r in &left {
            let i = &items[r];
            let mut h = blake3::Hasher::new();
            if let Some((_, Some(bytes))) = &i.stream {
                h.update(bytes.as_bytes());
            }
            let mut b = vec![];
            as_merged(&i.obj, &same).write(&mut b);
            h.update(&b);
            match first.entry(h.finalize()) {
                std::collections::hash_map::Entry::Occupied(e) => found.push((*r, *e.get())),
                std::collections::hash_map::Entry::Vacant(e) => {
                    e.insert(*r);
                }
            }
        }
        if found.is_empty() {
            return same;
        }
        same.extend(found);
        left.retain(|r| !same.contains_key(r));
    }
}

fn as_merged(o: &Obj, same: &HashMap<Ref, Ref>) -> Obj {
    match o {
        Obj::Ref(r) => Obj::Ref(last(same, *r)),
        Obj::Arr(a) => Obj::Arr(a.iter().map(|o| as_merged(o, same)).collect()),
        Obj::Dict(d) => {
            let each = |(k, o): &(Vec<u8>, Obj)| (k.clone(), as_merged(o, same));
            Obj::Dict(Dict(d.0.iter().map(each).collect()))
        }
        o => o.clone(),
    }
}

/// A stream's bytes, compressed better if they can be, with its dictionary saying how. What they
/// unpack to is the same.
pub(super) fn compressed(
    file: &mut impl Objects,
    d: &mut Dict,
    raw: Vec<u8>,
) -> Result<Vec<u8>, String> {
    // Its bytes are in another file; or it's what other programs look for in the file as it is.
    if d.get("F").is_some() || d.get("Type").is_some_and(|t| t.is_name("Metadata")) {
        return Ok(raw);
    }
    let mut list = |key: &str| -> Result<Vec<Obj>, String> {
        Ok(match file.value(d, key)? {
            Obj::Null => vec![],
            Obj::Arr(a) => (a.iter())
                .map(|o| file.resolve(o))
                .collect::<Result<_, _>>()?,
            o => vec![o],
        })
    };
    let mut filters = list("Filter")?;
    let mut parms = list("DecodeParms")?;
    parms.resize(filters.len(), Obj::Null);
    let is = |f: Option<&Obj>, a: &str, b: &str| f.is_some_and(|f| f.is_name(a) || f.is_name(b));
    let mut now = None;
    // Bytes written as text, for mail that no longer needs it.
    loop {
        let b = now.as_ref().unwrap_or(&raw);
        let plain = if is(filters.first(), "ASCII85Decode", "A85") {
            ascii85(b)
        } else if is(filters.first(), "ASCIIHexDecode", "AHx") {
            hex(b)
        } else {
            None
        };
        let Some(plain) = plain else { break };
        now = Some(plain);
        filters.remove(0);
        parms.remove(0);
    }
    let b = now.as_ref().unwrap_or(&raw);
    if is(filters.first(), "FlateDecode", "Fl") {
        if let Some(better) = inflate(b).map(|b| deflate(&b))
            && better.len() < b.len()
        {
            now = Some(better);
        }
    } else if filters.is_empty() {
        let better = deflate(b);
        // Not for a few bytes: naming the filter takes some too.
        if better.len() + 24 < b.len() {
            now = Some(better);
            filters.push(Obj::name("FlateDecode"));
            parms.push(Obj::Null);
        }
    }
    let Some(now) = now.filter(|n| n.len() < raw.len()) else {
        return Ok(raw);
    };
    let one = |mut a: Vec<Obj>| match a.len() {
        0 => None,
        1 => a.pop(),
        _ => Some(Obj::Arr(a)),
    };
    let none = parms.iter().all(|p| *p == Obj::Null);
    d.put("Filter", one(filters));
    d.put("DecodeParms", if none { None } else { one(parms) });
    Ok(now)
}

pub(super) fn deflate(b: &[u8]) -> Vec<u8> {
    let mut z = flate2::write::ZlibEncoder::new(vec![], flate2::Compression::best());
    // Writing to memory doesn't fail.
    let _ = z.write_all(b);
    z.finish().unwrap_or_default()
}

/// None when it's damaged or too big.
fn inflate(b: &[u8]) -> Option<Vec<u8>> {
    let mut out = vec![];
    flate2::read::ZlibDecoder::new(b)
        .take(UNPACK_MAX + 1)
        .read_to_end(&mut out)
        .ok()?;
    (out.len() as u64 <= UNPACK_MAX).then_some(out)
}

/// None for anything not as it should be: the stream is left alone then.
fn hex(b: &[u8]) -> Option<Vec<u8>> {
    let mut digits = vec![];
    for c in b {
        match c {
            b'>' => break,
            0 | b'\t' | b'\n' | 12 | b'\r' | b' ' => {}
            c => digits.push((*c as char).to_digit(16)? as u8),
        }
    }
    if digits.len() % 2 == 1 {
        digits.push(0);
    }
    Some(
        digits
            .as_chunks::<2>()
            .0
            .iter()
            .map(|d| d[0] << 4 | d[1])
            .collect(),
    )
}

/// As `hex`.
fn ascii85(b: &[u8]) -> Option<Vec<u8>> {
    let (mut out, mut group) = (vec![], vec![]);
    let number = |g: &[u8]| {
        let n = g.iter().fold(0u64, |n, d| n * 85 + *d as u64);
        u32::try_from(n).ok().map(u32::to_be_bytes)
    };
    for c in b {
        match c {
            b'~' => break,
            0 | b'\t' | b'\n' | 12 | b'\r' | b' ' => {}
            b'z' if group.is_empty() => out.extend([0; 4]),
            b'!'..=b'u' => group.push(c - b'!'),
            _ => return None,
        }
        if group.len() == 5 {
            out.extend(number(&group)?);
            group.clear();
        }
    }
    match group.len() {
        0 => {}
        1 => return None,
        n => {
            group.resize(5, 84);
            out.extend(&number(&group)?[..n - 1]);
        }
    }
    Some(out)
}

#[cfg(test)]
pub(crate) mod tests;
