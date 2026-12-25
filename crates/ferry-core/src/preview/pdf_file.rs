//! A PDF's objects, read by their number from the file's own index (its cross-reference table or
//! stream), and new ones added at its end as an update: what changing the outline needs, as PDFium
//! can't write one (`pdf_outline.rs`). Everything shown comes from PDFium; this reads only what is
//! about to be changed, and gives up on a file whose index is damaged (PDFium guesses at those)
//! rather than write into it.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom};

pub const DAMAGED: &str =
    "This PDF's own index is damaged, so Ferry can't change it. Nothing was changed.";

/// An object's number and generation.
pub type Ref = (u32, u16);

#[derive(Clone, Debug, PartialEq)]
pub enum Obj {
    Null,
    Bool(bool),
    Int(i64),
    /// As it's written, so it's written back the same.
    Real(String),
    Str(Vec<u8>),
    Name(Vec<u8>),
    Arr(Vec<Obj>),
    Dict(Dict),
    Ref(Ref),
}

/// The keys in the order they're written.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Dict(pub Vec<(Vec<u8>, Obj)>);

impl Dict {
    pub fn get(&self, key: &str) -> Option<&Obj> {
        self.0
            .iter()
            .find(|(k, _)| k == key.as_bytes())
            .map(|(_, v)| v)
    }

    pub fn set(&mut self, key: &str, v: Obj) {
        match self.0.iter_mut().find(|(k, _)| k == key.as_bytes()) {
            Some(at) => at.1 = v,
            None => self.0.push((key.as_bytes().to_vec(), v)),
        }
    }

    pub fn remove(&mut self, key: &str) {
        self.0.retain(|(k, _)| k != key.as_bytes());
    }

    pub fn put(&mut self, key: &str, v: Option<Obj>) {
        match v {
            Some(v) => self.set(key, v),
            None => self.remove(key),
        }
    }
}

impl Obj {
    pub fn name(s: &str) -> Obj {
        Obj::Name(s.as_bytes().to_vec())
    }

    pub fn is_name(&self, s: &str) -> bool {
        matches!(self, Obj::Name(n) if n == s.as_bytes())
    }

    pub fn number(&self) -> Option<f64> {
        match self {
            Obj::Int(i) => Some(*i as f64),
            Obj::Real(r) => r.parse().ok(),
            _ => None,
        }
    }

    pub fn write(&self, out: &mut Vec<u8>) {
        match self {
            Obj::Null => out.extend(b"null"),
            Obj::Bool(b) => out.extend(b.to_string().bytes()),
            Obj::Int(i) => out.extend(i.to_string().bytes()),
            Obj::Real(r) => out.extend(r.bytes()),
            Obj::Ref((n, g)) => out.extend(format!("{n} {g} R").bytes()),
            Obj::Name(n) => {
                out.push(b'/');
                for &b in n {
                    if b.is_ascii_graphic() && !is_delimiter(b) && b != b'#' {
                        out.push(b);
                    } else {
                        out.extend(format!("#{b:02X}").bytes());
                    }
                }
            }
            Obj::Str(s) if s.iter().all(|b| (0x20..0x7f).contains(b)) => {
                out.push(b'(');
                for &b in s {
                    if matches!(b, b'(' | b')' | b'\\') {
                        out.push(b'\\');
                    }
                    out.push(b);
                }
                out.push(b')');
            }
            Obj::Str(s) => {
                out.push(b'<');
                for b in s {
                    out.extend(format!("{b:02X}").bytes());
                }
                out.push(b'>');
            }
            Obj::Arr(a) => {
                out.push(b'[');
                for (i, o) in a.iter().enumerate() {
                    if i > 0 {
                        out.push(b' ');
                    }
                    o.write(out);
                }
                out.push(b']');
            }
            Obj::Dict(d) => {
                out.extend(b"<<");
                for (k, v) in &d.0 {
                    out.push(b' ');
                    Obj::Name(k.clone()).write(out);
                    out.push(b' ');
                    v.write(out);
                }
                out.extend(b" >>");
            }
        }
    }
}

fn is_space(b: u8) -> bool {
    matches!(b, 0 | 9 | 10 | 12 | 13 | 32)
}

fn is_delimiter(b: u8) -> bool {
    matches!(
        b,
        b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
    )
}

/// How deep arrays and dictionaries may go in each other: a file made to overflow the stack
/// stops here.
const DEPTH: usize = 100;

/// Reads objects from bytes. None where they aren't a PDF's, or end too soon.
struct Parser<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<u8> {
        self.b.get(self.at).copied()
    }

    fn skip_space(&mut self) {
        while let Some(b) = self.peek() {
            if b == b'%' {
                while self.peek().is_some_and(|b| b != b'\n' && b != b'\r') {
                    self.at += 1;
                }
            } else if is_space(b) {
                self.at += 1;
            } else {
                break;
            }
        }
    }

    /// The word here (a number, `obj`, `true`): what's before a space or a delimiter.
    fn word(&mut self) -> &'a [u8] {
        self.skip_space();
        let s = self.at;
        while self
            .peek()
            .is_some_and(|b| !is_space(b) && !is_delimiter(b))
        {
            self.at += 1;
        }
        &self.b[s..self.at]
    }

    fn eat(&mut self, w: &[u8]) -> Option<()> {
        let was = self.at;
        if self.word() == w {
            return Some(());
        }
        self.at = was;
        None
    }

    fn int(&mut self) -> Option<i64> {
        let was = self.at;
        let n = std::str::from_utf8(self.word()).ok()?.parse().ok();
        if n.is_none() {
            self.at = was;
        }
        n
    }

    fn obj(&mut self, depth: usize) -> Option<Obj> {
        if depth > DEPTH {
            return None;
        }
        self.skip_space();
        match self.peek()? {
            b'/' => {
                self.at += 1;
                self.name().map(Obj::Name)
            }
            b'(' => self.literal().map(Obj::Str),
            b'<' if self.b.get(self.at + 1) == Some(&b'<') => {
                self.at += 2;
                let mut d = Dict::default();
                loop {
                    self.skip_space();
                    match self.peek()? {
                        b'>' => {
                            (self.b.get(self.at + 1) == Some(&b'>')).then_some(())?;
                            self.at += 2;
                            return Some(Obj::Dict(d));
                        }
                        b'/' => {
                            self.at += 1;
                            let k = self.name()?;
                            let v = self.obj(depth + 1)?;
                            // Of a key given twice, the last counts, as for most readers. Not
                            // looked for in a huge one (names of places), which would take long.
                            if d.0.len() < 64 {
                                d.0.retain(|(had, _)| *had != k);
                            }
                            d.0.push((k, v));
                        }
                        _ => return None,
                    }
                }
            }
            b'<' => self.hex().map(Obj::Str),
            b'[' => {
                self.at += 1;
                let mut a = vec![];
                loop {
                    self.skip_space();
                    if self.peek()? == b']' {
                        self.at += 1;
                        return Some(Obj::Arr(a));
                    }
                    a.push(self.obj(depth + 1)?);
                }
            }
            _ => {
                let w = std::str::from_utf8(self.word()).ok()?;
                match w {
                    "" => return None,
                    "null" => return Some(Obj::Null),
                    "true" => return Some(Obj::Bool(true)),
                    "false" => return Some(Obj::Bool(false)),
                    _ => {}
                }
                let Ok(n) = w.parse::<i64>() else {
                    let number = w
                        .bytes()
                        .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'-' | b'+'));
                    return number.then(|| Obj::Real(w.to_string()));
                };
                // "12 0 R" is a reference; "12 0" two numbers.
                let after = self.at;
                if let (Ok(num), Some(g)) = (u32::try_from(n), self.int())
                    && let Ok(g) = u16::try_from(g)
                    && self.eat(b"R").is_some()
                {
                    return Some(Obj::Ref((num, g)));
                }
                self.at = after;
                Some(Obj::Int(n))
            }
        }
    }

    fn name(&mut self) -> Option<Vec<u8>> {
        let mut out = vec![];
        while let Some(b) = self.peek() {
            if is_space(b) || is_delimiter(b) {
                break;
            }
            self.at += 1;
            let code = (b == b'#')
                .then(|| self.b.get(self.at..self.at + 2))
                .flatten()
                .and_then(|h| u8::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok());
            match code {
                Some(c) => {
                    out.push(c);
                    self.at += 2;
                }
                None => out.push(b),
            }
        }
        Some(out)
    }

    fn hex(&mut self) -> Option<Vec<u8>> {
        self.at += 1;
        let mut digits = vec![];
        loop {
            let b = self.peek()?;
            self.at += 1;
            match b {
                b'>' => break,
                b if is_space(b) => {}
                b => digits.push((b as char).to_digit(16)? as u8),
            }
        }
        // An odd last digit counts as followed by 0.
        Some(
            digits
                .chunks(2)
                .map(|c| c[0] << 4 | c.get(1).unwrap_or(&0))
                .collect(),
        )
    }

    fn literal(&mut self) -> Option<Vec<u8>> {
        self.at += 1;
        let (mut out, mut open) = (vec![], 1);
        loop {
            let b = self.peek()?;
            self.at += 1;
            match b {
                b'(' => open += 1,
                b')' => {
                    open -= 1;
                    if open == 0 {
                        return Some(out);
                    }
                }
                // A line's end in the string is "\n", however it's written.
                b'\r' => {
                    if self.peek()? == b'\n' {
                        self.at += 1;
                    }
                    out.push(b'\n');
                    continue;
                }
                b'\\' => {
                    let e = self.peek()?;
                    self.at += 1;
                    match e {
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'b' => out.push(8),
                        b'f' => out.push(12),
                        b'\n' => {}
                        b'\r' => {
                            if self.peek()? == b'\n' {
                                self.at += 1;
                            }
                        }
                        b'0'..=b'7' => {
                            let mut n = (e - b'0') as u32;
                            for _ in 0..2 {
                                match self.peek()? {
                                    d @ b'0'..=b'7' => {
                                        n = n * 8 + (d - b'0') as u32;
                                        self.at += 1;
                                    }
                                    _ => break,
                                }
                            }
                            out.push(n as u8);
                        }
                        other => out.push(other),
                    }
                    continue;
                }
                _ => {}
            }
            out.push(b);
        }
    }
}

/// Where an object is.
#[derive(Clone, Copy, Debug, PartialEq)]
enum At {
    Free,
    /// This far from the PDF's start, with this generation.
    File(u64, u16),
    /// In this object stream, at this place among its objects.
    Stream(u32, usize),
}

/// The most an object read, or a stream unpacked, may take.
const OBJECT_MAX: u64 = 64 << 20;
const STREAM_MAX: u64 = 256 << 20;
/// Object streams kept unpacked, in bytes: a page tree reads the same few over and over.
const KEPT_MAX: usize = 64 << 20;

pub struct PdfFile<R> {
    r: R,
    len: u64,
    /// Where "%PDF" is: some files have a few bytes before it, and places count from it.
    start: u64,
    index: HashMap<u32, At>,
    /// The newest trailer.
    pub trailer: Dict,
    /// Where the newest index is, and whether it's a stream.
    newest: u64,
    streamed: bool,
    /// The first object number free.
    pub next: u32,
    /// With their numbers; None for one that can't be read.
    kept: HashMap<u32, Vec<(u32, Option<Obj>)>>,
    kept_size: usize,
}

pub(super) type Res<T> = Result<T, String>;

/// What objects are read from: one file, or those being written as one (`pdf_write.rs`).
pub trait Objects {
    /// The object `r` names; null when there's none.
    fn object(&mut self, r: Ref) -> Res<Obj>;

    /// A number no object has yet.
    fn new_ref(&mut self) -> Ref;

    /// `o`, or what it refers to.
    fn resolve(&mut self, o: &Obj) -> Res<Obj> {
        let mut o = o.clone();
        for _ in 0..16 {
            match o {
                Obj::Ref(r) => o = self.object(r)?,
                _ => return Ok(o),
            }
        }
        Err(DAMAGED.into())
    }

    /// `key` of `d`, or what it refers to; null when it's missing.
    fn value(&mut self, d: &Dict, key: &str) -> Res<Obj> {
        d.get(key).map_or(Ok(Obj::Null), |o| self.resolve(o))
    }

    /// `value` when it's a dictionary, else an empty one.
    fn dict(&mut self, d: &Dict, key: &str) -> Res<Dict> {
        Ok(match self.value(d, key)? {
            Obj::Dict(d) => d,
            _ => Dict::default(),
        })
    }

    /// `value` when it's an array, else an empty one.
    fn array(&mut self, d: &Dict, key: &str) -> Res<Vec<Obj>> {
        Ok(match self.value(d, key)? {
            Obj::Arr(a) => a,
            _ => vec![],
        })
    }
}

/// The catalog of the file whose trailer this is.
pub fn catalog(f: &mut impl Objects, trailer: &Dict) -> Res<(Ref, Dict)> {
    match trailer.get("Root") {
        Some(&Obj::Ref(root)) => match f.object(root)? {
            Obj::Dict(d) => Ok((root, d)),
            _ => Err(DAMAGED.into()),
        },
        _ => Err(DAMAGED.into()),
    }
}

pub fn encrypted(trailer: &Dict) -> bool {
    trailer.get("Encrypt").is_some_and(|e| *e != Obj::Null)
}

fn damaged<T>(o: Option<T>) -> Res<T> {
    o.ok_or_else(|| DAMAGED.to_string())
}

impl<R: Read + Seek> Objects for PdfFile<R> {
    /// The object `r` names; null when there's none, as a PDF means it.
    fn object(&mut self, r: Ref) -> Res<Obj> {
        match self.index.get(&r.0).copied() {
            None | Some(At::Free) => Ok(Obj::Null),
            Some(At::File(_, g)) if g != r.1 => Ok(Obj::Null),
            Some(At::File(at, _)) => Ok(self.object_at(at, Some(r))?.0),
            Some(At::Stream(..)) if r.1 != 0 => Ok(Obj::Null),
            Some(At::Stream(s, i)) => {
                if !self.kept.contains_key(&s) {
                    self.keep_stream(s)?;
                }
                // One that can't be read is null: that changes nothing, as what's changed must be a
                // dictionary.
                let o = damaged(self.kept.get(&s).and_then(|k| k.get(i)))?;
                Ok(o.1.clone().unwrap_or(Obj::Null))
            }
        }
    }

    fn new_ref(&mut self) -> Ref {
        let n = self.next;
        self.next += 1;
        (n, 0)
    }
}

impl<R: Read + Seek> PdfFile<R> {
    pub fn open(mut r: R) -> Res<Self> {
        let len = r.seek(SeekFrom::End(0)).map_err(unread)?;
        let mut f = PdfFile {
            r,
            len,
            start: 0,
            index: HashMap::new(),
            trailer: Dict::default(),
            newest: 0,
            streamed: false,
            next: 0,
            kept: HashMap::new(),
            kept_size: 0,
        };
        let head = f.bytes(0, 1024)?;
        f.start = damaged(find(&head, b"%PDF-"))? as u64;
        let tail_at = len.saturating_sub(2048).max(f.start) - f.start;
        let tail = f.bytes(tail_at, 2048)?;
        let at = damaged(rfind(&tail, b"startxref"))? + b"startxref".len();
        let newest = damaged(Parser { b: &tail, at }.int())?;
        f.newest = damaged(u64::try_from(newest).ok())?;
        f.read_index()?;
        Ok(f)
    }

    /// Up to `len` bytes from `at`, fewer at the file's end.
    fn bytes(&mut self, at: u64, len: u64) -> Res<Vec<u8>> {
        self.r
            .seek(SeekFrom::Start(self.start.saturating_add(at)))
            .map_err(unread)?;
        let mut out = vec![];
        (&mut self.r)
            .take(len)
            .read_to_end(&mut out)
            .map_err(unread)?;
        Ok(out)
    }

    /// What `read` makes of the bytes from `at`, given more of them until it can. What it made of
    /// the very end of the bytes given isn't believed until more are read: a number may go on.
    fn read_at<T>(&mut self, at: u64, mut read: impl FnMut(&mut Parser) -> Option<T>) -> Res<T> {
        let mut len = 2048;
        loop {
            let b = self.bytes(at, len)?;
            let whole = (b.len() as u64) < len;
            let mut p = Parser { b: &b, at: 0 };
            let got = read(&mut p);
            if whole || p.at + 64 < b.len() && got.is_some() {
                return damaged(got);
            }
            len *= 4;
            if len > OBJECT_MAX {
                return Err(DAMAGED.into());
            }
        }
    }

    /// The object at `at`, whose number and generation are checked when `is` names them, and where
    /// its stream starts if it has one.
    fn object_at(&mut self, at: u64, is: Option<Ref>) -> Res<(Obj, Option<u64>)> {
        let (o, stream) = self.read_at(at, |p| {
            let n = (p.int()?, p.int()?);
            p.eat(b"obj")?;
            if is.is_some_and(|(num, g)| n != (num as i64, g as i64)) {
                return None;
            }
            let o = p.obj(0)?;
            let mut stream = None;
            if p.eat(b"stream").is_some() {
                if p.peek() == Some(b'\r') {
                    p.at += 1;
                }
                if p.peek() == Some(b'\n') {
                    p.at += 1;
                }
                stream = Some(p.at as u64);
            }
            Some((o, stream))
        })?;
        Ok((o, stream.map(|s| at + s)))
    }

    /// The dictionary and unpacked bytes of the stream at `at`.
    fn stream_at(&mut self, at: u64, is: Option<Ref>) -> Res<(Dict, Vec<u8>)> {
        let (Obj::Dict(d), Some(from)) = self.object_at(at, is)? else {
            return Err(DAMAGED.into());
        };
        let len = match d.get("Length") {
            Some(o) => self.resolve(&o.clone())?,
            None => Obj::Null,
        };
        let Obj::Int(len) = len else {
            return Err(DAMAGED.into());
        };
        let len = damaged(u64::try_from(len).ok().filter(|l| *l <= STREAM_MAX))?;
        let raw = self.bytes(from, len)?;
        let out = damaged(unpack(&d, raw))?;
        Ok((d, out))
    }

    /// Reads the index: the newest part, then the older ones it names. What's found first counts.
    fn read_index(&mut self) -> Res<()> {
        let mut todo = vec![self.newest];
        let mut seen = HashSet::new();
        let mut first = true;
        while let Some(at) = todo.pop() {
            if !seen.insert(at) {
                continue;
            }
            let table = self.read_at(at, |p| Some(p.eat(b"xref").is_some()))?;
            let trailer = if table {
                let (rows, d) = self.read_at(at, table_at)?;
                let mut rows: HashMap<u32, At> = rows.into_iter().collect();
                // The objects in streams, which the table itself says are free for readers that
                // don't know those.
                if let Some(Obj::Int(also)) = d.get("XRefStm") {
                    let also = damaged(u64::try_from(*also).ok())?;
                    let (sd, bytes) = self.stream_at(also, None)?;
                    for (n, a) in damaged(stream_rows(&sd, &bytes))? {
                        let row = rows.entry(n).or_insert(At::Free);
                        if *row == At::Free {
                            *row = a;
                        }
                    }
                }
                for (n, a) in rows {
                    self.index.entry(n).or_insert(a);
                }
                d
            } else {
                let (d, bytes) = self.stream_at(at, None)?;
                if !d.get("Type").is_some_and(|t| t.is_name("XRef")) {
                    return Err(DAMAGED.into());
                }
                for (n, a) in damaged(stream_rows(&d, &bytes))? {
                    self.index.entry(n).or_insert(a);
                }
                d
            };
            match trailer.get("Prev") {
                Some(Obj::Int(n)) => todo.push(damaged(u64::try_from(*n).ok())?),
                None => {}
                _ => return Err(DAMAGED.into()),
            }
            if std::mem::take(&mut first) {
                self.streamed = !table;
                self.trailer = trailer;
            }
        }
        let size = match self.trailer.get("Size") {
            Some(Obj::Int(n)) => u32::try_from(*n).unwrap_or(0),
            _ => 0,
        };
        let last = self.index.keys().max().copied().unwrap_or(0);
        self.next = damaged(last.checked_add(1))?.max(size);
        Ok(())
    }

    /// The object `r` names, to be written in another file: with where its stream's bytes are and
    /// how many, and an error where `object` would make do with null.
    pub fn whole(&mut self, r: Ref) -> Res<(Obj, Option<(u64, u64)>)> {
        match self.index.get(&r.0).copied() {
            Some(At::File(at, g)) if g == r.1 => {
                let (o, from) = self.object_at(at, Some(r))?;
                let Some(from) = from else {
                    return Ok((o, None));
                };
                let Obj::Dict(d) = &o else {
                    return Err(DAMAGED.into());
                };
                let Obj::Int(len) = self.value(d, "Length")? else {
                    return Err(DAMAGED.into());
                };
                let len = damaged(u64::try_from(len).ok())?;
                // A wrong length would cut the stream short, or take in what follows it.
                let end = self.bytes(from.saturating_add(len), 32)?;
                damaged(Parser { b: &end, at: 0 }.eat(b"endstream"))?;
                Ok((o, Some((from, len))))
            }
            Some(At::Stream(s, i)) if r.1 == 0 => {
                self.object(r)?;
                let k = damaged(self.kept.get(&s).and_then(|k| k.get(i)))?;
                Ok((damaged(k.1.clone().filter(|_| k.0 == r.0))?, None))
            }
            _ => Ok((Obj::Null, None)),
        }
    }

    /// The bytes of a stream `whole` found.
    pub fn stream_bytes(&mut self, (from, len): (u64, u64)) -> Res<Vec<u8>> {
        let b = self.bytes(from, len)?;
        damaged((b.len() as u64 == len).then_some(b))
    }

    /// The version the file's first line names, as 17 for 1.7.
    pub fn version(&mut self) -> Res<u32> {
        let b = self.bytes(5, 3)?;
        let digit = |i: usize| b.get(i).and_then(|b| (*b as char).to_digit(10));
        damaged(digit(0).zip(digit(2)).map(|(a, b)| a * 10 + b))
    }

    fn keep_stream(&mut self, s: u32) -> Res<()> {
        let Some(At::File(at, g)) = self.index.get(&s).copied() else {
            return Err(DAMAGED.into());
        };
        let (d, bytes) = self.stream_at(at, Some((s, g)))?;
        let (Some(Obj::Int(n)), Some(Obj::Int(first))) = (d.get("N"), d.get("First")) else {
            return Err(DAMAGED.into());
        };
        let first = damaged(usize::try_from(*first).ok())?;
        let mut p = Parser { b: &bytes, at: 0 };
        let mut objs = vec![];
        for _ in 0..*n {
            let n = damaged(p.int().and_then(|n| u32::try_from(n).ok()))?;
            let at = damaged(p.int().and_then(|a| usize::try_from(a).ok()))?;
            let mut o = Parser {
                b: &bytes,
                at: first.saturating_add(at),
            };
            objs.push((n, o.obj(0)));
        }
        if self.kept_size > KEPT_MAX {
            self.kept.clear();
            self.kept_size = 0;
        }
        self.kept_size += bytes.len();
        self.kept.insert(s, objs);
        Ok(())
    }

    /// The bytes that, added at the file's end, change or add `objs`. What's there stays as it is:
    /// the new index comes first for a reader and names the old one.
    pub fn update(&mut self, objs: &BTreeMap<Ref, Obj>) -> Res<Vec<u8>> {
        let end = self.len - self.start;
        let mut out = vec![b'\n'];
        let mut rows: Vec<(u32, u16, u64)> = vec![];
        for ((n, g), o) in objs {
            rows.push((*n, *g, end + out.len() as u64));
            out.extend(format!("{n} {g} obj\n").bytes());
            o.write(&mut out);
            out.extend(b"\nendobj\n");
        }
        let at = end + out.len() as u64;
        let mut size = rows
            .iter()
            .map(|r| r.0 + 1)
            .max()
            .unwrap_or(0)
            .max(self.next);
        let mut d = Dict::default();
        for k in ["Root", "Info", "ID"] {
            if let Some(v) = self.trailer.get(k) {
                d.set(k, v.clone());
            }
        }
        // The second half of the ID says which version of the file this is.
        if let Some(Obj::Arr(id)) = d.get("ID").cloned()
            && let [first, _] = &id[..]
        {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            (&out, end).hash(&mut h);
            let one = h.finish().to_be_bytes();
            at.hash(&mut h);
            let new = [one, h.finish().to_be_bytes()].concat();
            d.set("ID", Obj::Arr(vec![first.clone(), Obj::Str(new)]));
        }
        d.set("Prev", Obj::Int(self.newest as i64));
        if self.streamed {
            // The index is an object itself, and lists itself.
            let n = size;
            size += 1;
            rows.push((n, 0, at));
            let mut b = vec![];
            for (_, g, at) in &rows {
                b.push(1);
                b.extend(at.to_be_bytes());
                b.extend(g.to_be_bytes());
            }
            let runs = runs(&rows)
                .into_iter()
                .flat_map(|r| [Obj::Int(rows[r.start].0 as i64), Obj::Int(r.len() as i64)]);
            let mut s = Dict::default();
            s.set("Type", Obj::name("XRef"));
            s.set("Size", Obj::Int(size as i64));
            s.set("W", Obj::Arr(vec![Obj::Int(1), Obj::Int(8), Obj::Int(2)]));
            s.set("Index", Obj::Arr(runs.collect()));
            s.0.extend(d.0);
            s.set("Length", Obj::Int(b.len() as i64));
            out.extend(format!("{n} 0 obj\n").bytes());
            Obj::Dict(s).write(&mut out);
            out.extend(b"\nstream\n");
            out.extend(b);
            out.extend(b"\nendstream\nendobj\n");
        } else {
            out.extend(b"xref\n");
            for r in runs(&rows) {
                out.extend(format!("{} {}\n", rows[r.start].0, r.len()).bytes());
                for (_, g, at) in &rows[r] {
                    out.extend(format!("{at:010} {g:05} n \n").bytes());
                }
            }
            d.set("Size", Obj::Int(size as i64));
            out.extend(b"trailer\n");
            Obj::Dict(d).write(&mut out);
            out.push(b'\n');
        }
        out.extend(format!("startxref\n{at}\n%%EOF\n").bytes());
        // The places in a table have ten digits.
        if end + out.len() as u64 > 9_999_999_999 {
            return Err("This PDF is too big to change here.".into());
        }
        Ok(out)
    }
}

fn unread(e: std::io::Error) -> String {
    format!("Couldn't read the PDF: {e}")
}

fn find(b: &[u8], what: &[u8]) -> Option<usize> {
    b.windows(what.len()).position(|w| w == what)
}

fn rfind(b: &[u8], what: &[u8]) -> Option<usize> {
    b.windows(what.len()).rposition(|w| w == what)
}

/// The runs of rows whose object numbers follow each other.
fn runs(rows: &[(u32, u16, u64)]) -> Vec<std::ops::Range<usize>> {
    let mut out: Vec<std::ops::Range<usize>> = vec![];
    for (i, r) in rows.iter().enumerate() {
        match out.last_mut() {
            Some(run) if rows[run.end - 1].0 + 1 == r.0 => run.end = i + 1,
            _ => out.push(i..i + 1),
        }
    }
    out
}

/// A cross-reference table and its trailer.
fn table_at(p: &mut Parser) -> Option<(Vec<(u32, At)>, Dict)> {
    p.eat(b"xref")?;
    let mut rows = vec![];
    while p.eat(b"trailer").is_none() {
        let (first, n) = (u32::try_from(p.int()?).ok()?, p.int()?);
        for i in 0..u32::try_from(n).ok()? {
            let (at, g) = (u64::try_from(p.int()?).ok()?, p.int()?);
            let a = match p.word() {
                // The highest generation there is marks a number never used again.
                b"n" => At::File(at, u16::try_from(g).ok()?),
                b"f" => At::Free,
                _ => return None,
            };
            rows.push((first.checked_add(i)?, a));
        }
    }
    match p.obj(0)? {
        Obj::Dict(d) => Some((rows, d)),
        _ => None,
    }
}

/// A cross-reference stream's rows.
fn stream_rows(d: &Dict, b: &[u8]) -> Option<Vec<(u32, At)>> {
    let ints = |o: &Obj| match o {
        Obj::Arr(a) => a
            .iter()
            .map(|o| match o {
                Obj::Int(i) => usize::try_from(*i).ok(),
                _ => None,
            })
            .collect::<Option<Vec<_>>>(),
        _ => None,
    };
    let w = ints(d.get("W")?)?;
    let [w0, w1, w2] = w[..] else { return None };
    if [w0, w1, w2].iter().any(|w| *w > 8) || w0 + w1 + w2 == 0 {
        return None;
    }
    let index = match d.get("Index") {
        Some(o) => ints(o)?,
        None => match d.get("Size")? {
            Obj::Int(n) => vec![0, usize::try_from(*n).ok()?],
            _ => return None,
        },
    };
    let number = |b: &[u8]| b.iter().fold(0u64, |n, b| n << 8 | *b as u64);
    let mut rows = b.chunks_exact(w0 + w1 + w2);
    let mut out = vec![];
    for run in index.as_chunks::<2>().0 {
        for (i, r) in rows.by_ref().take(run[1]).enumerate() {
            let kind = if w0 == 0 { 1 } else { number(&r[..w0]) };
            let (a, b) = (number(&r[w0..w0 + w1]), number(&r[w0 + w1..]));
            let at = match kind {
                0 => At::Free,
                1 => At::File(a, u16::try_from(b).ok()?),
                2 => At::Stream(u32::try_from(a).ok()?, usize::try_from(b).ok()?),
                // Kinds to come mean null.
                _ => At::Free,
            };
            out.push((u32::try_from(run[0].checked_add(i)?).ok()?, at));
        }
    }
    Some(out)
}

/// A stream's bytes unpacked: only deflate, which every index and object stream met uses.
fn unpack(d: &Dict, raw: Vec<u8>) -> Option<Vec<u8>> {
    let one = |o: Option<&Obj>| match o {
        Some(Obj::Arr(a)) if a.len() == 1 => Some(a[0].clone()),
        Some(Obj::Arr(a)) if a.is_empty() => Some(Obj::Null),
        Some(Obj::Arr(_)) => None,
        Some(o) => Some(o.clone()),
        None => Some(Obj::Null),
    };
    match one(d.get("Filter"))? {
        Obj::Null => return Some(raw),
        f if f.is_name("FlateDecode") || f.is_name("Fl") => {}
        _ => return None,
    }
    let mut out = vec![];
    // What was unpacked before damage at the end is kept, as readers do: rows missing show then.
    let r = flate2::read::ZlibDecoder::new(&raw[..])
        .take(STREAM_MAX)
        .read_to_end(&mut out);
    if r.is_err() && out.is_empty() {
        return None;
    }
    let parms = match one(d.get("DecodeParms"))? {
        Obj::Null => return Some(out),
        Obj::Dict(p) => p,
        _ => return None,
    };
    let of = |k: &str, or: usize| match parms.get(k) {
        Some(Obj::Int(n)) => usize::try_from(*n).ok(),
        None => Some(or),
        _ => None,
    };
    let predictor = of("Predictor", 1)?;
    if predictor == 1 {
        return Some(out);
    }
    let (colors, bits, columns) = (
        of("Colors", 1)?,
        of("BitsPerComponent", 8)?,
        of("Columns", 1)?,
    );
    if predictor < 10 || bits != 8 || colors == 0 || columns == 0 {
        return None;
    }
    unfilter(&out, colors, colors.checked_mul(columns)?)
}

/// Undoes PNG's row filters: each row starts with which one it has. `px` bytes a pixel.
fn unfilter(b: &[u8], px: usize, row: usize) -> Option<Vec<u8>> {
    let mut out: Vec<u8> = Vec::with_capacity(b.len());
    let mut up = vec![0u8; row];
    for r in b.chunks(row.checked_add(1)?) {
        let (kind, r) = r.split_first()?;
        let mut now = vec![0u8; row];
        now[..r.len()].copy_from_slice(r);
        for i in 0..r.len() {
            let left = if i >= px { now[i - px] } else { 0 };
            let corner = if i >= px { up[i - px] } else { 0 };
            let add = match kind {
                0 => 0,
                1 => left,
                2 => up[i],
                3 => ((left as u16 + up[i] as u16) / 2) as u8,
                4 => {
                    let (a, b, c) = (left as i16, up[i] as i16, corner as i16);
                    let p = a + b - c;
                    let (pa, pb, pc) = ((p - a).abs(), (p - b).abs(), (p - c).abs());
                    if pa <= pb && pa <= pc {
                        left
                    } else if pb <= pc {
                        up[i]
                    } else {
                        corner
                    }
                }
                _ => return None,
            };
            now[i] = now[i].wrapping_add(add);
        }
        out.extend(&now[..r.len()]);
        up = now;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(s: &str) -> Option<Obj> {
        Parser {
            b: s.as_bytes(),
            at: 0,
        }
        .obj(0)
    }

    fn again(s: &str) -> String {
        let mut out = vec![];
        parsed(s).unwrap().write(&mut out);
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn objects_are_written_back_as_they_mean() {
        assert_eq!(
            again("<</A[1 0 R 2 3 -.50 true null]/B#20C(a\\(b\\)(c)\\\\)%x\n/D<48 656>>>"),
            r"<< /A [1 0 R 2 3 -.50 true null] /B#20C (a\(b\)\(c\)\\) /D (He`) >>"
        );
        assert_eq!(
            parsed("(a\\\nb\\101\\7x\r\ny)"),
            Some(Obj::Str(b"abA\x07x\ny".to_vec()))
        );
        assert_eq!(again("<FEFF0041>"), "<FEFF0041>");
        for bad in ["<< /A", "[1 2", "(a", "<zz>", ")", "", "<< 1 2 >>"] {
            assert_eq!(parsed(bad), None, "{bad}");
        }
        assert_eq!(parsed(&"[".repeat(5000)), None);
    }

    #[test]
    fn png_rows_are_unfiltered() {
        // None, left, up, average and Paeth, two bytes a pixel.
        let b = [
            [0, 1, 2, 3, 4],
            [1, 1, 1, 1, 1],
            [2, 1, 1, 1, 1],
            [3, 1, 1, 1, 1],
            [4, 1, 1, 1, 1],
        ]
        .concat();
        assert_eq!(
            unfilter(&b, 2, 4).unwrap(),
            [1, 2, 3, 4, 1, 1, 2, 2, 2, 2, 3, 3, 2, 2, 3, 3, 3, 3, 4, 4]
        );
        assert_eq!(unfilter(&[9, 1], 1, 1), None);
    }

    #[test]
    fn a_file_that_is_not_a_pdf_is_refused() {
        for b in [
            &b""[..],
            b"%PDF-1.7\nstartxref\n999999\n%%EOF",
            b"%PDF-1.7\nstartxref\n0\n%%EOF",
            b"startxref\n-1\n%PDF-",
        ] {
            assert!(PdfFile::open(std::io::Cursor::new(b)).is_err());
        }
    }
}
