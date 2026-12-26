//! RAR: its headers read by Ferry, and its files unpacked by rarchive, which takes only a file on
//! the disk. The password is one of the examples'.
#![no_main]
use ferry_ext_archive::rar::{From, start};
use ferry_ext_archive::{Format, list, list_in, read, with_password};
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
    // In a program, as Open as archive looks for it.
    if let Ok(Some(at)) = start(&mut Cursor::new(data))
        && let Ok(mut r) = From::new(Cursor::new(data), at)
    {
        let _ = list_in(&mut r, "a.exe", Format::Rar, 50);
    }
    std::fs::write(&*FILE, data).expect("the scratch file is written");
    with_password(Some("şifre 123"), || {
        let Ok(l) = list(&FILE, Format::Rar, 50) else {
            return;
        };
        for i in l.items.iter().filter(|i| !i.dir).take(4) {
            let _ = read(&FILE, Format::Rar, &i.name, 1 << 23);
        }
    });
});
