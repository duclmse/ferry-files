//! Disc images, 7z, tar and the packed tars: listed, and a few files read. The first byte picks
//! the format.
#![no_main]
use ferry_ext_archive::{Format, list_in, read_in};
use std::io::Cursor;

const NAMES: [&str; 7] = [
    "a.iso",
    "a.7z",
    "a.tar",
    "a.tar.gz",
    "a.tar.bz2",
    "a.tar.zst",
    "a.gz",
];

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let Some((&which, data)) = data.split_first() else {
        return;
    };
    let name = NAMES[which as usize % NAMES.len()];
    let format = Format::of(name).expect("a format Ferry reads");
    let Ok(l) = list_in(&mut Cursor::new(data), name, format, 50) else {
        return;
    };
    for i in l.items.iter().filter(|i| !i.dir).take(4) {
        let _ = read_in(&mut Cursor::new(data), name, format, &i.name, 1 << 20);
    }
});
