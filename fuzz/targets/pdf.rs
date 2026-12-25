//! What Ferry reads and writes of a PDF itself (PDFium, which shows them, has its own fuzzing):
//! its headings, its pages in another order, and it made smaller.
#![no_main]
use ferry_core::preview::pdf::{outline, pages, shrink, write::Watch};
use std::io::Cursor;
use std::sync::atomic::AtomicBool;

static STOP: AtomicBool = AtomicBool::new(false);
const WATCH: Watch = Watch {
    stop: &STOP,
    far: &|_| {},
};

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let _ = outline::read(Cursor::new(data));
    let _ = pages::reversed(Cursor::new(data), &mut vec![], WATCH);
    let _ = shrink::smaller(Cursor::new(data), &mut vec![], WATCH);
});
