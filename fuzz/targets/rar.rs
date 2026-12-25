//! RAR: its headers read by Ferry, and by UnRAR (C++), which takes only a file on the disk.
#![no_main]
use ferry_ext_archive::{Format, list, list_in, read};
use std::io::Cursor;
use std::path::PathBuf;
use std::sync::LazyLock;

/// One file for all the runs of this process, in memory where the computer has such a folder.
static FILE: LazyLock<PathBuf> = LazyLock::new(|| {
    let shm = PathBuf::from("/dev/shm");
    let dir = match shm.is_dir() {
        true => shm,
        false => std::env::temp_dir(),
    };
    dir.join(format!("ferry-fuzz-{}.rar", std::process::id()))
});

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let _ = list_in(&mut Cursor::new(data), "a.rar", Format::Rar, 50);
    std::fs::write(&*FILE, data).expect("the scratch file is written");
    let Ok(l) = list(&FILE, Format::Rar, 50) else {
        return;
    };
    for i in l.items.iter().filter(|i| !i.dir).take(4) {
        let _ = read(&FILE, Format::Rar, &i.name, 1 << 20);
    }
});
