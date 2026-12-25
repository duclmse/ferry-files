//! The boxes of HEIC and AVIF photos, and the EXIF blocks changed when a picture is converted.
#![no_main]
use ferry_core::preview::{heif, photo};

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let _ = heif::icc(data);
    if let Some(x) = heif::exif(data) {
        photo::without_place(&x);
    }
    if let Some(x) = photo::without_place(data) {
        // What was taken out isn't found again.
        assert_eq!(photo::without_place(&x).map(|y| y.len()), Some(x.len()));
    }
});
