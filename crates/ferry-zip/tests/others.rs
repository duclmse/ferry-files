//! Zips other programs made (tests/data/README.md), each with the same folder and two files.

use ferry_zip::{Error, Writer, Zip};
use std::fs::File;
use std::io::{Cursor, Read, Seek};

const PASSWORD: Option<&[u8]> = Some(b"sesame");

fn open(name: &str) -> Zip<File> {
    let path = format!("{}/tests/data/{name}", env!("CARGO_MANIFEST_DIR"));
    Zip::open(File::open(path).unwrap()).unwrap()
}

fn words() -> String {
    (0..400)
        .map(|i| format!("line {i} of the words\n"))
        .collect()
}

fn read<R: Read + Seek>(
    z: &mut Zip<R>,
    name: &str,
    password: Option<&[u8]>,
) -> Result<String, Error> {
    let i = z.find(name).unwrap();
    let mut out = String::new();
    z.reader(i, password)?.read_to_string(&mut out)?;
    Ok(out)
}

#[test]
fn info_zips_zip64() {
    let mut z = open("zip64.zip");
    assert_eq!(read(&mut z, "docs/words.txt", None).unwrap(), words());
    assert_eq!(read(&mut z, "short.txt", None).unwrap(), "inside");
    let i = z.find("short.txt").unwrap();
    assert_eq!(z.read(i, 100).unwrap(), b"inside");
    assert!(z.entries[z.find("docs/").unwrap()].is_dir());
    assert!(z.entries[i].modified().is_some());
}

fn locked(mut z: Zip<File>, long: &str) {
    assert_eq!(read(&mut z, long, PASSWORD).unwrap(), words());
    let i = z.find(long).unwrap();
    assert!(z.entries[i].encrypted() && !z.entries[i].plain());
    assert_eq!(read(&mut z, long, None), Err(Error::Encrypted));
    assert_eq!(z.read(i, 1 << 20), Err(Error::Encrypted));
    // Enough wrong ones that some pass ZipCrypto's one-byte check: none may read as damaged.
    for n in 0..if z.entries[i].aes() { 20 } else { 2000 } {
        let wrong = format!("wrong {n}");
        assert_eq!(
            read(&mut z, long, Some(wrong.as_bytes())),
            Err(Error::WrongPassword),
            "{wrong}"
        );
    }
}

#[test]
fn zip_crypto() {
    let mut z = open("zipcrypto.zip");
    assert_eq!(read(&mut z, "short.txt", PASSWORD).unwrap(), "inside");
    assert!(!z.entries[z.find("short.txt").unwrap()].aes());
    locked(z, "docs/words.txt");
    // Its password is checked against its time.
    locked(open("zipcrypto-stream.zip"), "-");
}

#[cfg(feature = "aes")]
#[test]
fn winzips_aes() {
    for name in ["aes128.zip", "aes256.zip"] {
        let mut z = open(name);
        assert_eq!(read(&mut z, "short.txt", PASSWORD).unwrap(), "inside");
        assert!(z.entries[z.find("short.txt").unwrap()].aes());
        locked(z, "docs/words.txt");
    }
}

#[cfg(feature = "aes")]
#[test]
fn aes_says_when_its_data_was_changed() {
    let mut z = open("aes256.zip");
    let i = z.find("short.txt").unwrap();
    // A byte of the data (AE-2, so there's no checksum) and one of the code after it.
    let end = z.data_start(i).unwrap() + z.entries[i].packed;
    let mut all = Vec::new();
    let mut file = z.into_inner();
    file.rewind().unwrap();
    file.read_to_end(&mut all).unwrap();
    for at in [end - 1, end - 11] {
        let mut bad = all.clone();
        bad[at as usize] ^= 1;
        let mut z = Zip::open(std::io::Cursor::new(bad)).unwrap();
        assert!(matches!(
            read(&mut z, "short.txt", PASSWORD),
            Err(Error::Damaged(_))
        ));
    }
}

#[cfg(not(feature = "aes"))]
#[test]
fn aes_is_refused_without_its_feature() {
    let mut z = open("aes256.zip");
    assert_eq!(read(&mut z, "short.txt", PASSWORD), Err(Error::Cipher));
    assert_eq!(read(&mut z, "short.txt", None), Err(Error::Encrypted));
}

/// Every entry of `z` copied to a new zip, `rename` giving the first file another name.
fn copied(z: &mut Zip<File>, rename: Option<&str>) -> Vec<u8> {
    let dir = z.directory().unwrap();
    let mut w = Writer::new(Cursor::new(Vec::new())).unwrap();
    let first = z.entries.iter().position(|e| !e.is_dir()).unwrap();
    for i in 0..z.entries.len() {
        let name = rename.filter(|_| i == first);
        let mut n = 0;
        w.copy(z, &dir, i, name, &mut |k| {
            n += k;
            Ok(())
        })
        .unwrap();
        assert_eq!(n, z.entries[i].packed);
    }
    w.finish().unwrap().into_inner()
}

/// Locked entries stay locked, with the same password, and other programs read the copy.
#[test]
fn copies_entries_without_unpacking_them() {
    for name in [
        "zip64.zip",
        "zipcrypto.zip",
        "zipcrypto-stream.zip",
        "aes128.zip",
        "aes256.zip",
    ] {
        for rename in [None, Some("näme.txt")] {
            let mut z = open(name);
            let made = copied(&mut z, rename);
            let mut got = Zip::open(Cursor::new(&made)).unwrap();
            assert_eq!(got.entries.len(), z.entries.len(), "{name}");
            let first = z.entries.iter().position(|e| !e.is_dir()).unwrap();
            for i in 0..z.entries.len() {
                let (a, b) = (z.entries[i].clone(), got.entries[i].clone());
                let want = rename.filter(|_| i == first).unwrap_or(&a.name);
                assert_eq!(b.name, want, "{name}");
                assert_eq!(
                    (a.crc, a.size, a.packed, a.time, a.date, a.attributes),
                    (b.crc, b.size, b.packed, b.time, b.date, b.attributes)
                );
                assert_eq!(a.encrypted(), b.encrypted(), "{name}");
                if a.aes() && !cfg!(feature = "aes") {
                    continue;
                }
                let (mut old, mut new) = (vec![], vec![]);
                let mut r = z.reader(i, PASSWORD).unwrap();
                r.read_to_end(&mut old).unwrap();
                let mut r = got.reader(i, PASSWORD).unwrap();
                r.read_to_end(&mut new).unwrap();
                assert_eq!(old, new, "{name}");
            }
            // Info-ZIP's own check, where it's installed (it doesn't read AES).
            if !name.starts_with("aes") {
                let file = std::env::temp_dir().join(format!(
                    "ferry-zip-copy-{}-{}-{name}",
                    std::process::id(),
                    rename.is_some()
                ));
                std::fs::write(&file, &made).unwrap();
                let ran = std::process::Command::new("unzip")
                    .args(["-P", "sesame", "-tq"])
                    .arg(&file)
                    .output();
                let _ = std::fs::remove_file(&file);
                if let Ok(out) = ran {
                    let said = String::from_utf8_lossy(&out.stdout).into_owned();
                    assert!(out.status.success(), "{name}: {said}");
                }
            }
        }
    }
}
