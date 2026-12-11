//! ferry-logic for fsd's web page (`web/`, `npm run wasm` builds it). Without wasm-bindgen, so
//! building needs only Rust's wasm32 target and the module imports nothing: text or bytes go in
//! at memory the page got from `alloc`, and the answer comes back as one byte saying what it is
//! (`J` JSON, `B` bytes) and then it, its place and length packed in one number (place in the
//! high 32 bits), which the page reads and hands back to `dealloc`. A failure is
//! `{"error"}`. `web/src/js/wasm/logic.js` is the other side.
//!
//! A file on the server is read in pieces: the page opens it by its length (`file_open`) and
//! puts in the ranges it fetched (`file_put`); an answer `{"need": [{start, len}]}` asks for
//! the ranges it lacked, which the page fetches together and then asks again. A reader names
//! all it can in one pass: the parts it will read are asked for before it reads them, and what
//! it reads past (a picture) is noted as it goes.

mod docx;
mod epub;

use ferry_logic::find::FindOpts;
use ferry_logic::zip::{Pieces, Shared, Zip};
use serde::Deserialize;
use serde_json::{json, Value};
use std::cell::RefCell;

/// Room for `len` bytes, for the page to write into.
#[no_mangle]
pub extern "C" fn alloc(len: usize) -> *mut u8 {
    let mut v = Vec::<u8>::with_capacity(len);
    let p = v.as_mut_ptr();
    std::mem::forget(v);
    p
}

/// Frees what `alloc` gave, or an answer, `len` bytes at `p`.
///
/// # Safety
/// `p` and `len` are what `alloc` was asked for or an answer was given as, freed once.
#[no_mangle]
pub unsafe extern "C" fn dealloc(p: *mut u8, len: usize) {
    // SAFETY: as the caller promises, `p` came from a Vec of capacity `len`.
    drop(unsafe { Vec::from_raw_parts(p, 0, len) });
}

/// The bytes the page wrote: `len` at `p`, freed here when dropped.
///
/// # Safety
/// `p` is from `alloc(len)`, with `len` bytes written.
unsafe fn take_bytes(p: *mut u8, len: usize) -> Vec<u8> {
    // SAFETY: as the caller promises, `len` bytes at `p` were written into an `alloc(len)`.
    unsafe { Vec::from_raw_parts(p, len, len) }
}

/// The text the page wrote, as `take_bytes`.
///
/// # Safety
/// As `take_bytes`.
unsafe fn take_text(p: *mut u8, len: usize) -> String {
    // SAFETY: passed on as the caller promises.
    String::from_utf8_lossy(&unsafe { take_bytes(p, len) }).into_owned()
}

/// An answer: JSON, or bytes as they are.
pub enum Answer {
    Json(Value),
    Bytes(Vec<u8>),
}

impl From<Value> for Answer {
    fn from(v: Value) -> Answer {
        Answer::Json(v)
    }
}

/// `a` in memory the page reads, its place and length packed in one number.
fn give(a: Answer) -> u64 {
    let mut b = match a {
        Answer::Json(v) => {
            let mut b = vec![b'J'];
            serde_json::to_writer(&mut b, &v).unwrap_or_default();
            b
        }
        Answer::Bytes(mut bytes) => {
            bytes.insert(0, b'B');
            bytes
        }
    };
    b.shrink_to_fit();
    let b = b.into_boxed_slice();
    let len = b.len() as u64;
    let p = Box::into_raw(b) as *mut u8 as usize as u64;
    (p << 32) | len
}

/// An answer, or `{"error"}`.
fn answer(r: Result<Answer, String>) -> u64 {
    give(r.unwrap_or_else(|e| json!({ "error": e }).into()))
}

/// HTML's escapes for text and attribute values.
pub(crate) fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// `bytes` as a `data:` URL of type `media`.
pub(crate) fn data_url(media: &str, bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = format!("data:{};base64,", esc(media));
    out.reserve(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16
            | (*c.get(1).unwrap_or(&0) as u32) << 8
            | *c.get(2).unwrap_or(&0) as u32;
        for (i, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            out.push(if i <= c.len() {
                ABC[(n >> shift & 63) as usize] as char
            } else {
                '='
            });
        }
    }
    out
}

// ---- Search ----

/// The answer to `complete`: what the last word can become, or null.
pub fn complete_json(text: &str) -> Value {
    match ferry_logic::fsd_query::complete(text) {
        None => Value::Null,
        Some(c) => json!({
            "start": text[..c.start].encode_utf16().count(),
            "hints": c.hints.iter().map(|h| json!({"word": h.word, "about": h.about})).collect::<Vec<_>>(),
        }),
    }
}

/// What the last word of the search being typed can become (`ferry_logic::fsd_query::complete`):
/// `{"start", "hints": [{"word", "about"}]}`, `start` counted in UTF-16 units as JavaScript's
/// strings are, or null.
///
/// # Safety
/// As `take_text`.
#[no_mangle]
pub unsafe extern "C" fn complete(p: *mut u8, len: usize) -> u64 {
    // SAFETY: passed on as the caller promises.
    give(complete_json(&unsafe { take_text(p, len) }).into())
}

/// A search's words and the find options, as the page sends them.
#[derive(Deserialize)]
struct Words {
    text: String,
    #[serde(default)]
    case: bool,
    #[serde(default)]
    word: bool,
    #[serde(default)]
    regex: bool,
}

/// The answer to `fsd_query`: the words in fsd's syntax, the options as its modifiers.
pub fn fsd_query_json(input: &str) -> Result<Value, String> {
    let w: Words = serde_json::from_str(input).map_err(|e| e.to_string())?;
    let o = FindOpts {
        case: w.case,
        word: w.word,
        regex: w.regex,
    };
    Ok(Value::String(ferry_logic::fsd_query::fsd_query(&w.text, o)))
}

/// What fsd is asked for the words of a search (`ferry_logic::fsd_query::fsd_query`), from
/// `{"text", "case", "word", "regex"}`: the query as a JSON string.
///
/// # Safety
/// As `take_text`.
#[no_mangle]
pub unsafe extern "C" fn fsd_query(p: *mut u8, len: usize) -> u64 {
    // SAFETY: passed on as the caller promises.
    answer(fsd_query_json(&unsafe { take_text(p, len) }).map(Answer::from))
}

/// The answer to `name_order`: the places of `names` in the order Ferry lists them.
pub fn name_order_json(input: &str) -> Result<Value, String> {
    let names: Vec<String> = serde_json::from_str(input).map_err(|e| e.to_string())?;
    let mut order: Vec<usize> = (0..names.len()).collect();
    order.sort_by(|&a, &b| ferry_logic::entry::name_order(&names[a], &names[b]));
    Ok(json!(order))
}

/// Names (a JSON list) in Ferry's order (`ferry_logic::entry::name_order`: ignoring case,
/// numbers by value), as the places in the list.
///
/// # Safety
/// As `take_text`.
#[no_mangle]
pub unsafe extern "C" fn name_order(p: *mut u8, len: usize) -> u64 {
    // SAFETY: passed on as the caller promises.
    answer(name_order_json(&unsafe { take_text(p, len) }).map(Answer::from))
}

// ---- Files read in pieces ----

/// A file on the server: the pieces fetched so far, and what has been read from them.
pub struct File {
    pieces: Shared,
    zip: Option<Zip<Shared>>,
    book: Option<ferry_logic::books::epub::Book>,
}

/// Open things by number: a place is used again once closed.
struct Slots<T>(Vec<Option<T>>);

impl<T> Slots<T> {
    fn add(&mut self, t: T) -> usize {
        match self.0.iter().position(Option::is_none) {
            Some(i) => {
                self.0[i] = Some(t);
                i
            }
            None => {
                self.0.push(Some(t));
                self.0.len() - 1
            }
        }
    }
}

thread_local! {
    static FILES: RefCell<Slots<File>> = const { RefCell::new(Slots(Vec::new())) };
    static TARS: RefCell<Slots<ferry_logic::tar::Scan>> = const { RefCell::new(Slots(Vec::new())) };
}

/// Ranges this close together are fetched as one.
const NEED_GAP: u64 = 32 * 1024;

/// Runs `f` on file `n`. If it read past what's been fetched (even where it then went on
/// without it), the answer is `{"need": [{start, len}]}` for those ranges, to fetch and ask
/// again.
pub fn with_file(
    n: usize,
    f: impl FnOnce(&mut File) -> Result<Answer, String>,
) -> Result<Answer, String> {
    FILES.with_borrow_mut(|files| {
        let file = files
            .0
            .get_mut(n)
            .and_then(Option::as_mut)
            .ok_or("The file isn't open.")?;
        file.pieces.0.borrow_mut().take_needs(0);
        let r = f(file);
        let needs = file.pieces.0.borrow_mut().take_needs(NEED_GAP);
        if needs.is_empty() {
            return r;
        }
        let needs: Vec<Value> = needs
            .iter()
            .map(|n| json!({ "start": n.start, "len": n.len }))
            .collect();
        Ok(json!({ "need": needs }).into())
    })
}

impl File {
    /// The file's zip directory, read once.
    pub fn zip(&mut self) -> Result<&mut Zip<Shared>, String> {
        if self.zip.is_none() {
            self.zip = Some(
                Zip::open(self.pieces.clone())
                    .map_err(|e| format!("This zip file can't be read: {e}."))?,
            );
        }
        Ok(self.zip.as_mut().expect("just read"))
    }

    /// Asks for the entries `names` picks that aren't fetched yet, together, before they're
    /// read one after another: an error (the answer then says what's needed) unless all are
    /// there.
    pub fn want(&mut self, names: impl Fn(&str) -> bool) -> Result<(), String> {
        let zip = self.zip()?;
        let spans: Vec<_> = (0..zip.entries.len())
            .filter(|&i| names(&zip.entries[i].name))
            .filter_map(|i| zip.span(i))
            .collect();
        let mut pieces = self.pieces.0.borrow_mut();
        let mut all = true;
        for (start, len) in spans {
            all &= pieces.want(start, len);
        }
        if all {
            Ok(())
        } else {
            Err("Fetching the file's parts.".into())
        }
    }
}

/// Opens a file of `len` bytes to read in pieces; its number.
#[no_mangle]
pub extern "C" fn file_open(len: f64) -> usize {
    let pieces = Shared::default();
    *pieces.0.borrow_mut() = Pieces::new(len as u64);
    FILES.with_borrow_mut(|f| {
        f.add(File {
            pieces,
            zip: None,
            book: None,
        })
    })
}

/// Puts the `len` bytes at `p`, fetched from `start` in file `n`, in with its pieces.
///
/// # Safety
/// As `take_bytes`.
#[no_mangle]
pub unsafe extern "C" fn file_put(n: usize, start: f64, p: *mut u8, len: usize) {
    // SAFETY: passed on as the caller promises.
    let bytes = unsafe { take_bytes(p, len) };
    FILES.with_borrow_mut(|files| {
        if let Some(Some(f)) = files.0.get_mut(n) {
            f.pieces.0.borrow_mut().put(start as u64, &bytes);
        }
    });
}

#[no_mangle]
pub extern "C" fn file_close(n: usize) {
    FILES.with_borrow_mut(|files| {
        if let Some(f) = files.0.get_mut(n) {
            *f = None;
        }
    });
}

/// The entries of the zip that file `n` is, but folders: `{"entries": [{"index", "filename",
/// "compression", "compressedSize", "uncompressedSize"}]}`, as the page's zip viewer has them.
#[no_mangle]
pub extern "C" fn zip_list(n: usize) -> u64 {
    answer(with_file(n, |f| {
        let zip = f.zip()?;
        let entries: Vec<Value> = zip
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| !e.is_dir())
            .map(|(i, e)| {
                json!({
                    "index": i,
                    "filename": e.name,
                    "compression": e.method,
                    "compressedSize": e.packed,
                    "uncompressedSize": e.size,
                })
            })
            .collect();
        Ok(json!({ "entries": entries }).into())
    }))
}

/// Entry `index` of the zip that file `n` is, unpacked, as bytes.
#[no_mangle]
pub extern "C" fn zip_read(n: usize, index: usize) -> u64 {
    answer(with_file(n, |f| {
        let zip = f.zip()?;
        let name = zip
            .entries
            .get(index)
            .map(|e| e.name.clone())
            .unwrap_or_default();
        zip.read(index, u32::MAX as u64)
            .map(Answer::Bytes)
            .map_err(|e| format!("{name} can't be read: {e}."))
    }))
}

/// A zip entry's packed data, which the page fetched itself (fsd lists the zip): unpacked
/// (`method` 0 stored, 8 deflated) to `size` bytes and checked against `crc`, as bytes.
///
/// # Safety
/// As `take_bytes`.
#[no_mangle]
pub unsafe extern "C" fn zip_unpack(
    method: u32,
    size: f64,
    crc: u32,
    p: *mut u8,
    len: usize,
) -> u64 {
    // SAFETY: passed on as the caller promises.
    let data = unsafe { take_bytes(p, len) };
    let method = u16::try_from(method).unwrap_or(u16::MAX);
    answer(
        ferry_logic::zip::unpack(method, size as u64, crc, data)
            .map(Answer::Bytes)
            .map_err(|e| format!("It can't be unpacked: {e}.")),
    )
}

/// A zip of the files the page wrote at `p`: each a name's length (4 bytes, little-endian), the
/// name, the data's length and the data, then 1 to deflate it or 0 to store it. The zip's bytes.
///
/// # Safety
/// As `take_bytes`.
#[no_mangle]
pub unsafe extern "C" fn zip_write(p: *mut u8, len: usize) -> u64 {
    // SAFETY: passed on as the caller promises.
    let b = unsafe { take_bytes(p, len) };
    answer(zip_write_from(&b).map(Answer::Bytes))
}

pub fn zip_write_from(b: &[u8]) -> Result<Vec<u8>, String> {
    let bad = || "The files to zip are cut short.".to_string();
    let mut files = vec![];
    let mut at = 0;
    let part = |at: &mut usize| -> Result<&[u8], String> {
        let n = u32::from_le_bytes(
            b.get(*at..*at + 4)
                .ok_or_else(bad)?
                .try_into()
                .map_err(|_| bad())?,
        ) as usize;
        let s = b.get(*at + 4..*at + 4 + n).ok_or_else(bad)?;
        *at += 4 + n;
        Ok(s)
    };
    while at < b.len() {
        let name =
            std::str::from_utf8(part(&mut at)?).map_err(|_| "A name isn't UTF-8.".to_string())?;
        let data = part(&mut at)?;
        let deflate = *b.get(at).ok_or_else(bad)? == 1;
        at += 1;
        files.push((name, data, deflate));
    }
    ferry_logic::zip::write(files).map_err(|e| format!("Can't write the zip: {e}."))
}

/// A Word document (file `n`) as HTML: `{"html"}`.
#[no_mangle]
pub extern "C" fn docx(n: usize) -> u64 {
    answer(with_file(n, |f| {
        // The parts read before the text's pictures, each needing the one before.
        f.want(|name| {
            matches!(
                name,
                "word/document.xml"
                    | "word/_rels/document.xml.rels"
                    | "word/styles.xml"
                    | "word/numbering.xml"
            ) || name.starts_with("word/theme/")
        })?;
        let len = f.pieces.0.borrow().len();
        let doc = ferry_logic::office::read_doc_from(f.pieces.clone(), len)?;
        Ok(json!({ "html": docx::html(&doc) }).into())
    }))
}

/// Opens file `n` as an EPUB book: `{"title", "creators", "chapters"}`.
#[no_mangle]
pub extern "C" fn epub_open(n: usize) -> u64 {
    answer(with_file(n, |f| epub::open(f).map(Answer::from)))
}

/// A chapter (its path in the book) of the book file `n` is: `{"html"}`.
///
/// # Safety
/// As `take_text`.
#[no_mangle]
pub unsafe extern "C" fn epub_chapter(n: usize, p: *mut u8, len: usize) -> u64 {
    // SAFETY: passed on as the caller promises.
    let path = unsafe { take_text(p, len) };
    answer(with_file(n, |f| epub::chapter(f, &path).map(Answer::from)))
}

// ---- Tar archives, read as they stream ----

/// Starts reading a tar archive's entries; its number. The first step wants the first header:
/// 512 bytes, nothing skipped.
#[no_mangle]
pub extern "C" fn tar_open() -> usize {
    TARS.with_borrow_mut(|t| t.add(ferry_logic::tar::Scan::new()))
}

/// Hands scan `n` the bytes it asked for (fewer, or none, where the stream ended):
/// `{"entry"?, "next": {"skip", "want"} | null}`, or `{"error"}` for what isn't a tar archive.
///
/// # Safety
/// As `take_bytes`.
#[no_mangle]
pub unsafe extern "C" fn tar_step(n: usize, p: *mut u8, len: usize) -> u64 {
    // SAFETY: passed on as the caller promises.
    let b = unsafe { take_bytes(p, len) };
    answer(TARS.with_borrow_mut(|t| {
        let scan = t
            .0
            .get_mut(n)
            .and_then(Option::as_mut)
            .ok_or("The archive isn't open.")?;
        let (entry, want) = scan.step(&b).map_err(|e| e.to_string())?;
        let entry = entry.map(|e| {
            json!({ "name": e.name, "size": e.size, "mtime": e.mtime, "isDir": e.dir, "offset": e.offset })
        });
        let next = want.map(|w| json!({ "skip": w.skip, "want": w.want }));
        Ok(json!({ "entry": entry, "next": next }).into())
    }))
}

#[no_mangle]
pub extern "C" fn tar_close(n: usize) {
    TARS.with_borrow_mut(|t| {
        if let Some(s) = t.0.get_mut(n) {
            *s = None;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_urls_pad_as_base64_does() {
        assert_eq!(data_url("a/b", b""), "data:a/b;base64,");
        assert_eq!(data_url("a/b", b"f"), "data:a/b;base64,Zg==");
        assert_eq!(data_url("a/b", b"fo"), "data:a/b;base64,Zm8=");
        assert_eq!(data_url("a/b", b"foobar"), "data:a/b;base64,Zm9vYmFy");
    }

    #[test]
    fn completions_count_in_javascripts_units() {
        let v = complete_json("été si");
        assert_eq!(v["start"], 4);
        assert_eq!(v["hints"][0]["word"], "size:");
        assert_eq!(complete_json("x"), Value::Null);
    }

    #[test]
    fn queries_and_orders_names_as_ferry_does() {
        let q = fsd_query_json(r#"{"text": "a \"b c\"", "case": true}"#).unwrap();
        assert_eq!(q, json!("case: a case: \"b c\""));
        let r = fsd_query_json(r#"{"text": "say \"hi\"", "regex": true}"#).unwrap();
        assert_eq!(r, json!(r#"regex: "say \x22hi\x22""#));
        let o = name_order_json(r#"["file 10", "File 9", "a"]"#).unwrap();
        assert_eq!(o, json!([2, 1, 0]));
        assert!(fsd_query_json("nope").is_err());
    }

    #[test]
    fn writes_the_zip_the_page_describes() {
        let mut b = vec![];
        for (name, data, deflate) in [("a.txt", &b"hello"[..], 1u8), ("b", &b""[..], 0)] {
            b.extend((name.len() as u32).to_le_bytes());
            b.extend(name.as_bytes());
            b.extend((data.len() as u32).to_le_bytes());
            b.extend(data);
            b.push(deflate);
        }
        let zip = zip_write_from(&b).unwrap();
        let mut z = Zip::open(std::io::Cursor::new(zip)).unwrap();
        assert_eq!(z.read_name("a.txt", 10).unwrap().unwrap(), b"hello");
        assert!(zip_write_from(&b[..3]).is_err());
    }
}
