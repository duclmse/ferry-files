use super::*;
use crate::preview::pdf::pages::tests::sample;
use crate::preview::pdf::pdfium::{open_bytes, pdfium};
use crate::preview::pdf::shrink::tests::{WATCH, unlike};
use lopdf::encryption::crypt_filters::{Aes128CryptFilter, Aes256CryptFilter, CryptFilter};
use lopdf::{Document, EncryptionState, EncryptionVersion, Object, Permissions};
use std::io::Cursor;
use std::sync::Arc;

/// How `lock` can encrypt.
#[derive(Clone, Copy, Debug)]
enum How {
    Rc4_40,
    Rc4_128,
    Aes128,
    Aes256,
}

const HOWS: [How; 4] = [How::Rc4_40, How::Rc4_128, How::Aes128, How::Aes256];

/// `file` encrypted, opened with `password`, which may be "".
fn lock(file: &[u8], how: How, password: &str) -> Option<Vec<u8>> {
    let mut doc = Document::load_mem(file).ok()?;
    let id = || Object::string_literal("0123456789abcdef");
    doc.trailer.set("ID", vec![id(), id()]);
    let name = || b"StdCF".to_vec();
    let filter = |f: Arc<dyn CryptFilter>| [(name(), f)].into();
    let (owner_password, user_password) = ("owner", password);
    let permissions = Permissions::empty();
    let version = match how {
        How::Rc4_40 => EncryptionVersion::V1 {
            document: &doc,
            owner_password,
            user_password,
            permissions,
        },
        How::Rc4_128 => EncryptionVersion::V2 {
            document: &doc,
            owner_password,
            user_password,
            key_length: 128,
            permissions,
        },
        How::Aes128 => EncryptionVersion::V4 {
            document: &doc,
            encrypt_metadata: true,
            crypt_filters: filter(Arc::new(Aes128CryptFilter)),
            stream_filter: name(),
            string_filter: name(),
            owner_password,
            user_password,
            permissions,
        },
        How::Aes256 => EncryptionVersion::V5 {
            encrypt_metadata: true,
            crypt_filters: filter(Arc::new(Aes256CryptFilter)),
            file_encryption_key: &[7u8; 32],
            stream_filter: name(),
            string_filter: name(),
            owner_password,
            user_password,
            permissions,
        },
    };
    let state = EncryptionState::try_from(version).ok()?;
    doc.encrypt(&state).ok()?;
    let mut out = vec![];
    doc.save_to(&mut out).ok()?;
    Some(out)
}

fn temp(b: &[u8]) -> Temp {
    let t = Temp::new("pdf-test");
    std::fs::write(&t.0, b).unwrap();
    t
}

fn open(b: &[u8], password: Option<&str>) -> Result<Doc, String> {
    open_locked(Input::Reader(Box::new(Cursor::new(b.to_vec()))), password)
}

/// `b` without its password, and whether it's signed.
fn unlocked(b: &[u8], password: Option<&str>) -> Result<(Vec<u8>, bool), String> {
    let (to, signed) = unlock(&temp(b).0, password, WATCH)?;
    Ok((std::fs::read(&to.0).unwrap(), signed))
}

#[test]
fn every_kind_opens_with_its_password_and_loses_it() {
    if pdfium().is_none() {
        return;
    }
    let plain = sample("");
    for how in HOWS {
        let locked = lock(&plain, how, "sesame").unwrap();
        for (given, wrong) in [(None, false), (Some("simsim"), true)] {
            let said = open(&locked, given).err().unwrap();
            assert!(password::asks_for_pdf(&said), "{how:?}: {said}");
            assert_eq!(password::wrong(&said), wrong, "{how:?}: {said}");
            assert_eq!(unlocked(&locked, given).err(), Some(said));
        }
        for given in ["sesame", "owner"] {
            assert!(open(&locked, Some(given)).is_ok(), "{how:?} {given}");
            let (out, signed) = unlocked(&locked, Some(given)).unwrap();
            assert_eq!(unlike(&plain, &out, 9), None, "{how:?} {given}");
            assert!(!signed);
            assert!(!crate::preview::pdf::info(&open_bytes(&out).unwrap()).encrypted);
            // Its fields, tags and links are still there, no longer encrypted.
            let doc = Document::load_mem(&out).unwrap();
            let all = format!("{:?}", doc.objects);
            for text in ["value3", "tag5"] {
                assert!(all.contains(text), "{how:?}: no {text}");
            }
        }
    }
}

#[test]
fn a_password_beyond_ascii_opens() {
    if pdfium().is_none() {
        return;
    }
    let locked = lock(&sample(""), How::Aes256, "mật khẩu").unwrap();
    assert!(open(&locked, Some("mật khẩu")).is_ok());
    assert!(open(&locked, Some("mat khau")).is_err());
}

#[test]
fn limits_on_printing_go_too_and_an_open_pdf_is_refused() {
    if pdfium().is_none() {
        return;
    }
    let plain = sample("");
    let limited = lock(&plain, How::Aes128, "").unwrap();
    let (out, _) = unlocked(&limited, None).unwrap();
    assert_eq!(unlike(&plain, &out, 9), None);
    let why = unlocked(&out, None).err().unwrap();
    assert!(why.contains("no password"), "{why}");
    assert!(!password::asks(&why));
}

#[test]
fn a_signature_is_noticed_and_stopping_stops() {
    if pdfium().is_none() {
        return;
    }
    let mut doc = Document::load_mem(&sample("")).unwrap();
    let root = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
    let form = lopdf::dictionary! { "Fields" => Vec::<Object>::new(), "SigFlags" => 3 };
    doc.get_dictionary_mut(root).unwrap().set("AcroForm", form);
    let mut b = vec![];
    doc.save_to(&mut b).unwrap();
    let locked = lock(&b, How::Aes256, "x").unwrap();
    assert!(unlocked(&locked, Some("x")).unwrap().1);

    let stop = std::sync::atomic::AtomicBool::new(true);
    let watch = Watch {
        stop: &stop,
        ..WATCH
    };
    assert!(unlock(&temp(&locked).0, Some("x"), watch).is_err());
}

#[test]
fn a_locked_pdf_is_unlocked_on_its_device() {
    if pdfium().is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let dev = Arc::new(Device::new(Box::new(crate::local::Local)));
    let path = crate::platform::app_path(&dir.path().join("a.pdf"));
    let plain = sample("");
    let locked = lock(&plain, How::Aes256, "x").unwrap();
    std::fs::write(dir.path().join("a.pdf"), &locked).unwrap();
    let has = |n: &str| {
        let file = dir.path().join(n);
        let size = std::fs::metadata(&file).map_or(0, |m| m.len());
        is_locked(&dev, &crate::platform::app_path(&file), size)
    };
    assert!(has("a.pdf"));
    // With its end cut off, PDFium still finds its way.
    let cut = locked.windows(9).rposition(|w| w == b"startxref").unwrap();
    std::fs::write(dir.path().join("cut.pdf"), &locked[..cut]).unwrap();
    assert!(has("cut.pdf"));
    std::fs::write(dir.path().join("plain.pdf"), &plain).unwrap();
    std::fs::write(dir.path().join("words.pdf"), "words").unwrap();
    for n in ["plain.pdf", "words.pdf", "none.pdf"] {
        assert!(!has(n), "{n}");
    }
    assert!(password::asks_for_pdf(
        &make(&dev, &path, WATCH).err().unwrap()
    ));
    password::remember(&dev, &path, "x");
    let got = make(&dev, &path, WATCH).unwrap();
    got.made.save_beside(&dev, &path, "unlocked").unwrap();
    let beside = std::fs::read(dir.path().join("a (unlocked).pdf")).unwrap();
    assert_eq!(unlike(&plain, &beside, 9), None);
    assert_eq!(std::fs::read(dir.path().join("a.pdf")).unwrap(), locked);
    got.made.replace(&dev, &path).unwrap();
    assert!(!has("a.pdf"));
    assert_eq!(std::fs::read(dir.path().join("a.pdf")).unwrap(), beside);
    password::forget(&dev, &path);
}

/// Real PDFs (FERRY_TEST_PDFS names a folder, only read): one that's encrypted but opens without a
/// password must look the same unlocked; so must any other, locked here each way in turn, which
/// lopdf can read. FERRY_TEST_PAGES is how many pages of each are drawn (20).
#[test]
#[ignore]
fn real_pdfs() {
    use rayon::prelude::*;
    let dir = std::env::var_os("FERRY_TEST_PDFS").unwrap();
    let most = std::env::var("FERRY_TEST_PAGES").map_or(20, |n| n.parse().unwrap());
    let mut files: Vec<_> = (std::fs::read_dir(dir).unwrap().flatten())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "pdf"))
        .collect();
    files.sort();
    let done: Vec<_> = (files.par_iter().enumerate())
        .map(|(i, p)| {
            let b = std::fs::read(p).unwrap();
            let name = p.file_name().unwrap().to_string_lossy();
            let how = HOWS[i % 4];
            let was = match open(&b, None) {
                Ok(doc) => doc.hold().encrypted(&doc),
                Err(e) => return (false, format!("{name}: {e}")),
            };
            let (locked, given) = match was {
                true => (Some(b.clone()), None),
                false => (lock(&b, how, "x"), Some("x")),
            };
            let Some(locked) = locked else {
                return (false, format!("{name}: lopdf can't lock it"));
            };
            let start = std::time::Instant::now();
            let kind = if was {
                "its own".into()
            } else {
                format!("{how:?}")
            };
            let out = match unlocked(&locked, given) {
                Ok((out, _)) => out,
                Err(e) => return (true, format!("{name}: {kind}: {e}")),
            };
            let took = start.elapsed().as_millis();
            let odd = unlike(&b, &out, most);
            let (from, to) = (b.len(), out.len());
            let said = odd.as_deref().unwrap_or("same");
            (
                odd.is_some(),
                format!("{name}: {kind}: {from} to {to} in {took} ms, {said}"),
            )
        })
        .collect();
    for (_, said) in &done {
        println!("{said}");
    }
    let bad = done.iter().filter(|d| d.0).count();
    println!("{} PDFs, {bad} wrong", done.len());
    assert_eq!(bad, 0);
}
