//! ferry-logic for fsd's web page (`web/`, `npm run wasm` builds it). Without wasm-bindgen, so
//! building needs only Rust's wasm32 target: text goes in as UTF-8 at memory the page got from
//! `alloc`, and comes back as JSON, its place and length packed in one number (place in the high
//! 32 bits), which the page reads and hands back to `dealloc`. `web/src/js/wasm/logic.js` is
//! the other side.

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

/// The text the page wrote: `len` bytes at `p`, given back with `dealloc` here.
///
/// # Safety
/// `p` is from `alloc(len)`, with `len` bytes written.
unsafe fn take_text(p: *mut u8, len: usize) -> String {
    // SAFETY: as the caller promises, `len` bytes at `p` were written into an `alloc(len)`.
    let bytes = unsafe { Vec::from_raw_parts(p, len, len) };
    String::from_utf8_lossy(&bytes).into_owned()
}

/// `v` as JSON in memory the page reads, its place and length packed in one number.
fn give(v: &Value) -> u64 {
    let b = v.to_string().into_bytes().into_boxed_slice();
    let len = b.len() as u64;
    let p = Box::into_raw(b) as *mut u8 as usize as u64;
    (p << 32) | len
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completions_count_in_javascripts_units() {
        let v = complete_json("été si");
        assert_eq!(v["start"], 4);
        assert_eq!(v["hints"][0]["word"], "size:");
        assert_eq!(complete_json("x"), Value::Null);
    }
}
