//! A PDF written whole from the objects of one or more others: only those its trailer leads to,
//! numbered anew. For a PDF made smaller (`pdf_shrink.rs`) and one of other pages
//! (`pdf_pages.rs`).

use super::pdf_file::{DAMAGED, Dict, Obj, Objects, PdfFile, Ref, Res};
use super::pdf_shrink::{Shrunk, compressed, deflate, duplicates, last};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek, Write};
use std::sync::atomic::{AtomicBool, Ordering};

/// How many small objects are packed together: more pack better, but a reader unpacks them all to
/// get one.
const PACK: usize = 100;

/// Tells how far it is (0 to 1), and whether to stop.
#[derive(Clone, Copy)]
pub struct Watch<'a> {
    pub stop: &'a AtomicBool,
    pub far: &'a dyn Fn(f64),
}

impl Watch<'_> {
    pub fn go_on(&self) -> Res<()> {
        match self.stop.load(Ordering::Relaxed) {
            true => Err("Stopped.".into()),
            false => Ok(()),
        }
    }
}

/// A PDF made from another, in the temporary folder till it's saved or this is dropped.
pub struct Made {
    pub(super) file: super::pdf_outline::Temp,
    /// The version of the PDF it's made from.
    pub(super) version: String,
}

impl Made {
    /// Saves it beside the PDF at `path`, as "a (`what`).pdf", never over a file there. Its path.
    pub fn save_beside(&self, dev: &crate::Device, path: &str, what: &str) -> Res<String> {
        let stem = super::pdf_pages::stem(crate::device::basename(path));
        crate::files::put_beside(dev, path, &format!("{stem} ({what}).pdf"), &self.file.0)
    }

    /// Saves it over the PDF at `path`, which the device backs up.
    pub fn replace(&self, dev: &crate::Device, path: &str) -> Res<()> {
        dev.write_from(path, &self.file.0, Some(&self.version), false)
            .map(drop)
            .map_err(|e| e.to_string())
    }
}

/// Where a stream's bytes are: the file, and where in it.
type Place = (usize, (u64, u64));

/// The objects of one or more files, those of each after the first with numbers past those of the
/// ones before it, and what was changed of them.
pub struct Files<R> {
    /// With what's added to its numbers.
    files: Vec<(u32, PdfFile<R>)>,
    next: u32,
    /// Those changed or added.
    pub changed: HashMap<Ref, Obj>,
    /// Those left out: what refers to them says null.
    pub gone: HashSet<Ref>,
}

/// Names what `o` refers to by `f`.
pub fn renamed(o: &mut Obj, f: &impl Fn(Ref) -> Obj) {
    match o {
        Obj::Ref(r) => *o = f(*r),
        Obj::Arr(a) => a.iter_mut().for_each(|o| renamed(o, f)),
        Obj::Dict(d) => d.0.iter_mut().for_each(|(_, o)| renamed(o, f)),
        _ => {}
    }
}

/// An object of a file whose numbers have `by` added, and end before `next` in the file itself:
/// one past that is there in no file, and mustn't become one of the next's.
fn moved(mut o: Obj, by: u32, next: u32) -> Obj {
    if by > 0 {
        renamed(&mut o, &|(n, g)| match n < next {
            true => Obj::Ref((n + by, g)),
            false => Obj::Null,
        });
    }
    o
}

impl<R> Default for Files<R> {
    fn default() -> Self {
        Files {
            files: vec![],
            next: 1,
            changed: HashMap::new(),
            gone: HashSet::new(),
        }
    }
}

impl<R: Read + Seek> Files<R> {
    /// Adds a file's objects. Its trailer, with the numbers they have here, and its version.
    pub fn add_file(&mut self, mut file: PdfFile<R>) -> Res<(Dict, u32)> {
        let by = if self.files.is_empty() { 0 } else { self.next };
        let next = file.next;
        self.next = by.checked_add(next).ok_or(DAMAGED)?;
        let version = file.version()?;
        let Obj::Dict(trailer) = moved(Obj::Dict(file.trailer.clone()), by, next) else {
            return Err(DAMAGED.into());
        };
        self.files.push((by, file));
        Ok((trailer, version))
    }

    pub fn add(&mut self, o: Obj) -> Ref {
        let r = self.new_ref();
        self.changed.insert(r, o);
        r
    }

    /// Which file has `r`, and its number there.
    fn whose(&self, r: Ref) -> Option<(usize, Ref)> {
        let i = self.files.partition_point(|(by, _)| *by <= r.0);
        let i = i.checked_sub(1)?;
        let n = r.0 - self.files[i].0;
        (n < self.files[i].1.next).then_some((i, (n, r.1)))
    }

    /// The object to be written: with where its stream is, and an error where `object` would make
    /// do with null.
    fn whole(&mut self, r: Ref) -> Res<(Obj, Option<Place>)> {
        let changed = self.changed.get(&r).cloned();
        let Some((i, own)) = self.whose(r) else {
            return Ok((changed.unwrap_or(Obj::Null), None));
        };
        let (by, file) = &mut self.files[i];
        let (o, place) = file.whole(own)?;
        let o = changed.unwrap_or_else(|| moved(o, *by, file.next));
        Ok((o, place.map(|p| (i, p))))
    }

    fn stream_bytes(&mut self, (i, place): Place) -> Res<Vec<u8>> {
        self.files[i].1.stream_bytes(place)
    }
}

impl<R: Read + Seek> Objects for Files<R> {
    fn object(&mut self, r: Ref) -> Res<Obj> {
        if self.gone.contains(&r) {
            return Ok(Obj::Null);
        }
        if let Some(o) = self.changed.get(&r) {
            return Ok(o.clone());
        }
        let Some((i, own)) = self.whose(r) else {
            return Ok(Obj::Null);
        };
        let (by, file) = &mut self.files[i];
        Ok(moved(file.object(own)?, *by, file.next))
    }

    fn new_ref(&mut self) -> Ref {
        let n = self.next;
        self.next += 1;
        (n, 0)
    }
}

pub(super) struct Item {
    pub obj: Obj,
    /// Where its stream's bytes are, and their hash when it's looked for twice.
    pub stream: Option<(Place, Option<blake3::Hash>)>,
}

/// What's written, and how.
pub struct Job {
    /// Root, Info and ID.
    pub trailer: Dict,
    /// As 17 for 1.7.
    pub version: u32,
    /// Streams compressed better, and what's there twice written once. It takes longer.
    pub tight: bool,
}

/// Writes the PDF `job` tells of. `Shrunk`'s `before` and `after` are left 0.
pub fn write<R: Read + Seek, W: Write>(
    files: &mut Files<R>,
    job: Job,
    w: W,
    watch: Watch,
) -> Res<Shrunk> {
    let old = old_archive(files, &job.trailer)?;
    let (order, items) = in_use(files, &job, watch)?;
    let same = match job.tight {
        true => duplicates(&order, &items),
        false => HashMap::new(),
    };
    let kept: Vec<Ref> = (order.iter().copied())
        .filter(|r| !same.contains_key(r))
        .collect();
    let mut names: HashMap<Ref, u32> = kept.iter().zip(1..).map(|(r, n)| (*r, n)).collect();
    for r in same.keys() {
        names.insert(*r, names[&last(&same, *r)]);
    }
    let rename = |o: &mut Obj| {
        renamed(o, &|r| {
            names.get(&r).map_or(Obj::Null, |n| Obj::Ref((*n, 0)))
        })
    };

    let mut out = Out {
        w,
        at: 0,
        hash: blake3::Hasher::new(),
        rows: vec![(0, 0, 65535)],
    };
    // Packed objects came with 1.5.
    let head = if old {
        job.version
    } else {
        job.version.max(15)
    };
    // The bytes over 127 tell programs that it isn't text.
    out.put(format!("%PDF-{}.{}\n%", head / 10, head % 10).as_bytes())?;
    out.put(b"\xe2\xe3\xcf\xd3\n")?;
    out.rows.resize(kept.len() + 1, (0, 0, 0));
    let mut done = Shrunk {
        merged: same.len(),
        ..Default::default()
    };
    let size = |r: &Ref| items[r].stream.map_or(0, |((_, (_, len)), _)| len);
    let total: u64 = kept.iter().map(size).sum();
    let mut written = 0;
    let mut small = vec![];
    for (r, n) in kept.iter().zip(1u32..) {
        let item = &items[r];
        let mut obj = item.obj.clone();
        let Some((place, _)) = item.stream else {
            rename(&mut obj);
            let mut b = vec![];
            obj.write(&mut b);
            if old {
                out.object(n, &b, None)?;
            } else {
                small.push((n, b));
            }
            continue;
        };
        watch.go_on()?;
        let Obj::Dict(d) = &mut obj else {
            return Err(DAMAGED.into());
        };
        let mut raw = files.stream_bytes(place)?;
        let was = raw.len() as u64;
        if job.tight {
            raw = compressed(files, d, raw)?;
            done.packed += was.saturating_sub(raw.len() as u64);
        }
        d.set("Length", Obj::Int(raw.len() as i64));
        rename(&mut obj);
        let mut b = vec![];
        obj.write(&mut b);
        out.object(n, &b, Some(&raw))?;
        written += was;
        (watch.far)(written as f64 / total.max(1) as f64);
    }
    for pack in small.chunks(PACK) {
        watch.go_on()?;
        let (mut heads, mut body) = (String::new(), vec![]);
        let n = out.rows.len() as u32;
        for (i, (num, b)) in pack.iter().enumerate() {
            heads += &format!("{num} {} ", body.len());
            body.extend(b);
            body.push(b'\n');
            out.rows[*num as usize] = (2, n as u64, i as u64);
        }
        let mut d = Dict::default();
        d.set("Type", Obj::name("ObjStm"));
        d.set("N", Obj::Int(pack.len() as i64));
        d.set("First", Obj::Int(heads.len() as i64));
        out.rows.push((0, 0, 0));
        out.stream(n, d, &[heads.as_bytes(), &body].concat())?;
    }
    let mut trailer = Obj::Dict(job.trailer);
    rename(&mut trailer);
    let Obj::Dict(mut trailer) = trailer else {
        return Err(DAMAGED.into());
    };
    // The second half of the ID says which version of the file this is.
    if let Some(Obj::Arr(id)) = trailer.get("ID").cloned()
        && let [first, _] = &id[..]
    {
        let new = out.hash.finalize().as_bytes()[..16].to_vec();
        trailer.set("ID", Obj::Arr(vec![first.clone(), Obj::Str(new)]));
    }
    out.end(trailer, old)?;
    out.w.flush().map_err(unwritten)?;
    Ok(done)
}

fn unwritten(e: std::io::Error) -> String {
    format!("Couldn't write the new PDF: {e}")
}

/// The objects the trailer leads to, in the order they're met.
fn in_use<R: Read + Seek>(
    files: &mut Files<R>,
    job: &Job,
    watch: Watch,
) -> Res<(Vec<Ref>, HashMap<Ref, Item>)> {
    let mut order = vec![];
    let mut items = HashMap::new();
    let mut seen = files.gone.clone();
    refs(&Obj::Dict(job.trailer.clone()), &mut |r| {
        if seen.insert(r) {
            order.push(r)
        }
    });
    let mut at = 0;
    while let Some(&r) = order.get(at) {
        at += 1;
        watch.go_on()?;
        let (mut obj, place) = files.whole(r)?;
        let mut stream = None;
        if let (Obj::Dict(d), Some(place)) = (&mut obj, place) {
            // It's written anew, in the dictionary itself: an object that said it isn't needed.
            d.remove("Length");
            let hash = match job.tight {
                true => Some(blake3::hash(&files.stream_bytes(place)?)),
                false => None,
            };
            stream = Some((place, hash));
        }
        refs(&obj, &mut |r| {
            if seen.insert(r) {
                order.push(r)
            }
        });
        items.insert(r, Item { obj, stream });
    }
    Ok((order, items))
}

pub fn refs(o: &Obj, met: &mut impl FnMut(Ref)) {
    match o {
        Obj::Ref(r) => met(*r),
        Obj::Arr(a) => a.iter().for_each(|o| refs(o, met)),
        Obj::Dict(d) => d.0.iter().for_each(|(_, o)| refs(o, met)),
        _ => {}
    }
}

/// Whether it says it's PDF/A-1, whose files may not pack objects.
fn old_archive<R: Read + Seek>(files: &mut Files<R>, trailer: &Dict) -> Res<bool> {
    let (_, catalog) = super::pdf_file::catalog(files, trailer)?;
    let Some(&Obj::Ref(r)) = catalog.get("Metadata") else {
        return Ok(false);
    };
    let (_, Some(place)) = files.whole(r)? else {
        return Ok(false);
    };
    let b = files.stream_bytes(place)?;
    let text = String::from_utf8_lossy(&b);
    Ok(["<pdfaid:part>1", "pdfaid:part=\"1", "pdfaid:part='1"]
        .iter()
        .any(|s| text.contains(s)))
}

struct Out<W> {
    w: W,
    at: u64,
    hash: blake3::Hasher,
    /// Each object's row in the index: its kind and its two numbers.
    rows: Vec<(u8, u64, u64)>,
}

impl<W: Write> Out<W> {
    fn put(&mut self, b: &[u8]) -> Result<(), String> {
        self.w.write_all(b).map_err(unwritten)?;
        self.hash.update(b);
        self.at += b.len() as u64;
        Ok(())
    }

    fn object(&mut self, n: u32, b: &[u8], stream: Option<&[u8]>) -> Result<(), String> {
        self.rows[n as usize] = (1, self.at, 0);
        self.put(format!("{n} 0 obj\n").as_bytes())?;
        self.put(b)?;
        if let Some(s) = stream {
            self.put(b"\nstream\n")?;
            self.put(s)?;
            self.put(b"\nendstream")?;
        }
        self.put(b"\nendobj\n")
    }

    /// A stream of the file's own, compressed.
    fn stream(&mut self, n: u32, mut d: Dict, b: &[u8]) -> Result<(), String> {
        let b = deflate(b);
        d.set("Filter", Obj::name("FlateDecode"));
        d.set("Length", Obj::Int(b.len() as i64));
        let mut head = vec![];
        Obj::Dict(d).write(&mut head);
        self.object(n, &head, Some(&b))
    }

    /// The index and what leads to it.
    fn end(&mut self, mut trailer: Dict, table: bool) -> Result<(), String> {
        let at = self.at;
        if table {
            // The places in a table have ten digits.
            if at > 9_999_999_999 {
                return Err("This PDF is too big to change here.".into());
            }
            let mut b = format!("xref\n0 {}\n0000000000 65535 f \n", self.rows.len());
            for r in &self.rows[1..] {
                b += &format!("{:010} 00000 n \n", r.1);
            }
            trailer.set("Size", Obj::Int(self.rows.len() as i64));
            self.put(b.as_bytes())?;
            self.put(b"trailer\n")?;
            let mut b = vec![];
            Obj::Dict(trailer).write(&mut b);
            self.put(&b)?;
            self.put(b"\n")?;
        } else {
            // The index is an object itself, and lists itself.
            let n = self.rows.len() as u32;
            self.rows.push((1, at, 0));
            let bytes = |most: u64| (8 - most.leading_zeros() as usize / 8).max(1);
            let wide = [
                1,
                bytes(self.rows.iter().map(|r| r.1).max().unwrap_or(0)),
                bytes(self.rows.iter().map(|r| r.2).max().unwrap_or(0)),
            ];
            let row = wide.iter().sum::<usize>();
            // Each row less the one before it: they're alike, and pack to little.
            let (mut b, mut up) = (vec![], vec![0u8; row]);
            for (kind, a, c) in &self.rows {
                let mut now = vec![*kind];
                now.extend(&a.to_be_bytes()[8 - wide[1]..]);
                now.extend(&c.to_be_bytes()[8 - wide[2]..]);
                b.push(2);
                b.extend(now.iter().zip(&up).map(|(n, u)| n.wrapping_sub(*u)));
                up = now;
            }
            let mut parms = Dict::default();
            parms.set("Predictor", Obj::Int(12));
            parms.set("Columns", Obj::Int(row as i64));
            let mut d = Dict::default();
            d.set("Type", Obj::name("XRef"));
            d.set("Size", Obj::Int(self.rows.len() as i64));
            d.set("W", Obj::Arr(wide.map(|w| Obj::Int(w as i64)).to_vec()));
            d.set("DecodeParms", Obj::Dict(parms));
            d.0.extend(trailer.0);
            self.stream(n, d, &b)?;
        }
        self.put(format!("startxref\n{at}\n%%EOF\n").as_bytes())
    }
}
