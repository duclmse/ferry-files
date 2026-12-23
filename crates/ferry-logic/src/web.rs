//! This crate for fsd's web page (`web/`, `npm run wasm` builds it), feature `web`: the module's
//! exports, built as a cdylib for wasm32 alone (`cargo rustc --crate-type cdylib`), as the app
//! builds this crate without them and would only be slowed by a cdylib. Without wasm-bindgen, so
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
mod json;
mod rename;
mod sheet;

use crate::find::FindOpts;
use crate::zip::{Pieces, Shared, Zip};
use json::{Json, obj};
use std::cell::RefCell;

/// Room for `len` bytes, for the page to write into.
#[unsafe(no_mangle)]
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
#[unsafe(no_mangle)]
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
    Json(Json),
    Bytes(Vec<u8>),
}

impl From<Json> for Answer {
    fn from(v: Json) -> Answer {
        Answer::Json(v)
    }
}

/// `a` in memory the page reads, its place and length packed in one number.
fn give(a: Answer) -> u64 {
    let mut b = match a {
        Answer::Json(v) => format!("J{v}").into_bytes(),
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
    give(r.unwrap_or_else(|e| obj! { "error" => e }.into()))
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
pub fn complete_json(text: &str) -> Json {
    match crate::fsd_query::complete(text) {
        None => Json::Null,
        Some(c) => obj! {
            "start" => text[..c.start].encode_utf16().count(),
            "hints" => c.hints.iter().map(|h| obj! { "word" => &h.word, "about" => h.about }).collect::<Json>(),
        },
    }
}

/// What the last word of the search being typed can become (`crate::fsd_query::complete`):
/// `{"start", "hints": [{"word", "about"}]}`, `start` counted in UTF-16 units as JavaScript's
/// strings are, or null.
///
/// # Safety
/// As `take_text`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn complete(p: *mut u8, len: usize) -> u64 {
    // SAFETY: passed on as the caller promises.
    give(complete_json(&unsafe { take_text(p, len) }).into())
}

/// The find options of `fsd_query`'s `flags`.
const CASE: u32 = 1;
const WORD: u32 = 2;
const REGEX: u32 = 4;

/// The answer to `fsd_query`: the words in fsd's syntax, the options as its modifiers.
pub fn fsd_query_json(text: &str, flags: u32) -> Json {
    let o = FindOpts {
        case: flags & CASE != 0,
        word: flags & WORD != 0,
        regex: flags & REGEX != 0,
    };
    crate::fsd_query::fsd_query(text, o).into()
}

/// What fsd is asked for the words of a search (`crate::fsd_query::fsd_query`), the find
/// options in `flags` (1 match case, 2 whole words, 4 regular expressions): the query as a
/// JSON string.
///
/// # Safety
/// As `take_text`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fsd_query(flags: u32, p: *mut u8, len: usize) -> u64 {
    // SAFETY: passed on as the caller promises.
    give(fsd_query_json(&unsafe { take_text(p, len) }, flags).into())
}

/// The answer to `name_order`: the places of `names` (separated by NUL, which no name has) in
/// the order Ferry lists them.
pub fn name_order_json(names: &str) -> Json {
    let names: Vec<&str> = names.split('\0').collect();
    let mut order: Vec<usize> = (0..names.len()).collect();
    order.sort_by(|&a, &b| crate::entry::name_order(names[a], names[b]));
    order.into()
}

/// Names, separated by NUL, in Ferry's order (`crate::entry::name_order`: ignoring case,
/// numbers by value), as the places in the list.
///
/// # Safety
/// As `take_text`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn name_order(p: *mut u8, len: usize) -> u64 {
    // SAFETY: passed on as the caller promises.
    give(name_order_json(&unsafe { take_text(p, len) }).into())
}

/// The new names Rename many would give (`rename::rename_plan_json`, which says what the page
/// sends): `[{"new", "problem"}]`, or `{"error"}` when a find's pattern doesn't work.
///
/// # Safety
/// As `take_text`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rename_plan(p: *mut u8, len: usize) -> u64 {
    // SAFETY: passed on as the caller promises.
    answer(rename::rename_plan_json(&unsafe { take_text(p, len) }).map(Answer::from))
}

// ---- Files read in pieces ----

/// A file on the server: the pieces fetched so far, and what has been read from them.
pub struct File {
    pieces: Shared,
    zip: Option<Zip<Shared>>,
    book: Option<crate::books::epub::Book>,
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
    static TARS: RefCell<Slots<crate::tar::Scan>> = const { RefCell::new(Slots(Vec::new())) };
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
        let needs: Json = needs
            .iter()
            .map(|n| obj! { "start" => n.start, "len" => n.len })
            .collect();
        Ok(obj! { "need" => needs }.into())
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
#[unsafe(no_mangle)]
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
#[unsafe(no_mangle)]
pub unsafe extern "C" fn file_put(n: usize, start: f64, p: *mut u8, len: usize) {
    // SAFETY: passed on as the caller promises.
    let bytes = unsafe { take_bytes(p, len) };
    FILES.with_borrow_mut(|files| {
        if let Some(Some(f)) = files.0.get_mut(n) {
            f.pieces.0.borrow_mut().put(start as u64, &bytes);
        }
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn file_close(n: usize) {
    FILES.with_borrow_mut(|files| {
        if let Some(f) = files.0.get_mut(n) {
            *f = None;
        }
    });
}

/// The entries of the zip that file `n` is, but folders: `{"entries": [{"index", "filename",
/// "compression", "compressedSize", "uncompressedSize"}]}`, as the page's zip viewer has them.
#[unsafe(no_mangle)]
pub extern "C" fn zip_list(n: usize) -> u64 {
    answer(with_file(n, |f| {
        let zip = f.zip()?;
        let entries: Json = zip
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| !e.is_dir())
            .map(|(i, e)| {
                obj! {
                    "index" => i,
                    "filename" => &e.name,
                    "compression" => e.method,
                    "compressedSize" => e.packed,
                    "uncompressedSize" => e.size,
                }
            })
            .collect();
        Ok(obj! { "entries" => entries }.into())
    }))
}

/// Entry `index` of the zip that file `n` is, unpacked, as bytes.
#[unsafe(no_mangle)]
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
#[unsafe(no_mangle)]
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
        crate::zip::unpack(method, size as u64, crc, data)
            .map(Answer::Bytes)
            .map_err(|e| format!("It can't be unpacked: {e}.")),
    )
}

/// Delimited text the page wrote at `p` as a workbook of one sheet, as `xlsx` gives one: `tsv`
/// 1 for tab-separated, 2 for "|", otherwise a .csv, its separator guessed.
///
/// # Safety
/// As `take_bytes`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn delimited(tsv: u32, p: *mut u8, len: usize) -> u64 {
    // SAFETY: passed on as the caller promises.
    let bytes = unsafe { take_bytes(p, len) };
    let ext = match tsv {
        1 => "tsv",
        2 => "psv",
        _ => "csv",
    };
    let wb = crate::office::read_delimited(&bytes, ext, "");
    give(sheet::json(&wb).into())
}

/// A Word document (file `n`) as HTML: `{"html"}`.
#[unsafe(no_mangle)]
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
        let doc = crate::office::read_doc_from(f.pieces.clone(), len)?;
        Ok(obj! { "html" => docx::html(&doc) }.into())
    }))
}

/// A spreadsheet (file `n`): its sheets as `sheet::json` gives them.
#[unsafe(no_mangle)]
pub extern "C" fn xlsx(n: usize) -> u64 {
    answer(with_file(n, |f| {
        // All the parts it reads, fetched together: the sheets are named only in the workbook.
        f.want(|name| {
            matches!(
                name,
                "xl/workbook.xml"
                    | "xl/_rels/workbook.xml.rels"
                    | "xl/sharedStrings.xml"
                    | "xl/styles.xml"
            ) || name.starts_with("xl/worksheets/") && !name.contains("/_rels/")
        })?;
        let len = f.pieces.0.borrow().len();
        let wb = crate::office::read_sheet_from(f.pieces.clone(), len)?;
        Ok(sheet::json(&wb).into())
    }))
}

/// Opens file `n` as an EPUB book: `{"title", "creators", "chapters"}`.
#[unsafe(no_mangle)]
pub extern "C" fn epub_open(n: usize) -> u64 {
    answer(with_file(n, |f| epub::open(f).map(Answer::from)))
}

/// A chapter (its path in the book) of the book file `n` is: `{"html"}`.
///
/// # Safety
/// As `take_text`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn epub_chapter(n: usize, p: *mut u8, len: usize) -> u64 {
    // SAFETY: passed on as the caller promises.
    let path = unsafe { take_text(p, len) };
    answer(with_file(n, |f| epub::chapter(f, &path).map(Answer::from)))
}

// ---- Tar archives, read as they stream ----

/// Starts reading a tar archive's entries; its number. The first step wants the first header:
/// 512 bytes, nothing skipped.
#[unsafe(no_mangle)]
pub extern "C" fn tar_open() -> usize {
    TARS.with_borrow_mut(|t| t.add(crate::tar::Scan::new()))
}

/// Hands scan `n` the bytes it asked for (fewer, or none, where the stream ended):
/// `{"entry"?, "next": {"skip", "want"} | null}`, or `{"error"}` for what isn't a tar archive.
///
/// # Safety
/// As `take_bytes`.
#[unsafe(no_mangle)]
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
            obj! { "name" => e.name, "size" => e.size, "mtime" => e.mtime, "isDir" => e.dir, "offset" => e.offset }
        });
        let next = want.map(|w| obj! { "skip" => w.skip, "want" => w.want });
        Ok(obj! { "entry" => entry, "next" => next }.into())
    }))
}

#[unsafe(no_mangle)]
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
    use crate::web::json::parsed;
    use serde_json::{Value, json};

    #[test]
    fn data_urls_pad_as_base64_does() {
        assert_eq!(data_url("a/b", b""), "data:a/b;base64,");
        assert_eq!(data_url("a/b", b"f"), "data:a/b;base64,Zg==");
        assert_eq!(data_url("a/b", b"fo"), "data:a/b;base64,Zm8=");
        assert_eq!(data_url("a/b", b"foobar"), "data:a/b;base64,Zm9vYmFy");
    }

    #[test]
    fn completions_count_in_javascripts_units() {
        let v = parsed(&complete_json("été si"));
        assert_eq!(v["start"], 4);
        assert_eq!(v["hints"][0]["word"], "size:");
        assert_eq!(parsed(&complete_json("x")), Value::Null);
    }

    #[test]
    fn queries_and_orders_names_as_ferry_does() {
        let q = parsed(&fsd_query_json("a \"b c\"", CASE));
        assert_eq!(q, json!("case: a case: \"b c\""));
        let r = parsed(&fsd_query_json("say \"hi\"", REGEX));
        assert_eq!(r, json!(r#"regex: "say \x22hi\x22""#));
        let o = parsed(&name_order_json("file 10\0File 9\0a"));
        assert_eq!(o, json!([2, 1, 0]));
    }
}
