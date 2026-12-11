//! ferry-logic for fsd's web page (`web/`, `npm run wasm` builds it). Without wasm-bindgen, so
//! building needs only Rust's wasm32 target: text or a file's bytes go in at memory the page got
//! from `alloc`, and the answer comes back as JSON, its place and length packed in one number
//! (place in the high 32 bits), which the page reads and hands back to `dealloc`. A failure is
//! `{"error"}`. `web/src/js/wasm/logic.js` is the other side.
//!
//! zip (for EPUB and Word files) brings in getrandom's browser backend, which links
//! wasm-bindgen's few imports; nothing here reads them (reading a zip takes no random numbers),
//! and the page fills them with functions that throw.

mod docx;
mod epub;

use ferry_logic::find::FindOpts;
use serde::Deserialize;
use serde_json::{json, Value};

/// Room for `len` bytes, for the page to write text into.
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

/// `v` as JSON in memory the page reads, its place and length packed in one number.
fn give(v: &Value) -> u64 {
    let b = v.to_string().into_bytes().into_boxed_slice();
    let len = b.len() as u64;
    let p = Box::into_raw(b) as *mut u8 as usize as u64;
    (p << 32) | len
}

/// An answer, or `{"error"}`.
fn answer(r: Result<Value, String>) -> u64 {
    give(&r.unwrap_or_else(|e| json!({ "error": e })))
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
    let text = unsafe { take_text(p, len) };
    give(&complete_json(&text))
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
    answer(fsd_query_json(&unsafe { take_text(p, len) }))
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
    answer(name_order_json(&unsafe { take_text(p, len) }))
}

/// A Word document (a .docx file's bytes) as HTML: `{"html"}`.
///
/// # Safety
/// As `take_bytes`.
#[no_mangle]
pub unsafe extern "C" fn docx(p: *mut u8, len: usize) -> u64 {
    // SAFETY: passed on as the caller promises.
    let bytes = unsafe { take_bytes(p, len) };
    answer(ferry_logic::office::read_doc(bytes).map(|d| json!({ "html": docx::html(&d) })))
}

/// Opens an EPUB book (its bytes): `{"book", "title", "creators", "chapters"}`.
///
/// # Safety
/// As `take_bytes`.
#[no_mangle]
pub unsafe extern "C" fn epub_open(p: *mut u8, len: usize) -> u64 {
    // SAFETY: passed on as the caller promises.
    answer(epub::open(&unsafe { take_bytes(p, len) }))
}

/// A chapter (its path in the book) of book `book`: `{"html"}`.
///
/// # Safety
/// As `take_text`.
#[no_mangle]
pub unsafe extern "C" fn epub_chapter(book: usize, p: *mut u8, len: usize) -> u64 {
    // SAFETY: passed on as the caller promises.
    answer(epub::chapter(book, &unsafe { take_text(p, len) }))
}

/// Closes book `book`.
#[no_mangle]
pub extern "C" fn epub_close(book: usize) {
    epub::close(book)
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
    fn completions_count_in_javascripts_units() {
        let v = complete_json("été si");
        assert_eq!(v["start"], 4);
        assert_eq!(v["hints"][0]["word"], "size:");
        assert_eq!(complete_json("x"), Value::Null);
    }
}
