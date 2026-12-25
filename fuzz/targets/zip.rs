//! A ZIP: listed, read, and copied to a new one as a change to it does. What could be read before
//! must read the same after.
#![no_main]
use std::io::Cursor;

const MAX: u64 = 1 << 20;

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let Ok(mut zip) = ferry_zip::Zip::open(Cursor::new(data)) else {
        return;
    };
    for i in 0..16 {
        let _ = zip.read(i, MAX);
    }
    let Ok(dir) = zip.directory() else { return };
    let mut out = Cursor::new(vec![]);
    let Ok(mut w) = ferry_zip::Writer::new(&mut out) else {
        return;
    };
    let mut n = 0;
    while n < 16 && w.copy(&mut zip, &dir, n, None, &mut |_| Ok(())).is_ok() {
        n += 1;
    }
    if w.finish().is_err() || n == 0 {
        return;
    }
    let mut copy = ferry_zip::Zip::open(out).expect("the ZIP written opens");
    for i in 0..n {
        if let Ok(was) = zip.read(i, MAX) {
            assert_eq!(Some(was), copy.read(i, MAX).ok(), "entry {i} changed");
        }
    }
});
