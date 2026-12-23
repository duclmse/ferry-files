//! Zips other programs made (tests/data/README.md), each with the same folder and two files.

use ferry_zip::{Error, Zip};
use std::fs::File;
use std::io::{Read, Seek};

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
