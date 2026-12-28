use super::*;
use std::io::{Cursor, Write};

#[test]
fn writes_and_reads_entries_back() {
    let long = "words ".repeat(200);
    let zip = write([
        ("mimetype", &b"application/epub+zip"[..], false),
        ("a/long.txt", long.as_bytes(), true),
        ("é.txt", &b"x"[..], true),
    ])
    .unwrap();
    let mut z = Zip::open(Cursor::new(&zip)).unwrap();
    assert_eq!(z.entries.len(), 3);
    assert_eq!(z.entries[0].method, 0);
    assert_eq!(z.entries[1].method, 8);
    assert_eq!(z.entries[2].method, 0, "deflating one byte doesn't help");
    assert_eq!(z.read(0, 100).unwrap(), b"application/epub+zip");
    assert_eq!(
        z.read_name("a/long.txt", 10_000).unwrap().unwrap(),
        long.as_bytes()
    );
    assert_eq!(z.read_name("é.txt", 1).unwrap().unwrap(), b"x");
    assert_eq!(z.read_name("nope", 1).unwrap(), None);
    assert_eq!(z.read(1, 10), Err(Error::TooBig(long.len() as u64)));
}

#[test]
fn unpacks_an_entry_from_its_bytes_alone() {
    let long = "words ".repeat(200);
    let zip = write([("a.txt", long.as_bytes(), true)]).unwrap();
    let e = Zip::open(Cursor::new(&zip)).unwrap().entries[0].clone();
    let local = &zip[e.offset as usize..];
    let head = local_header_len(local).unwrap() as usize;
    let data = local[head..head + e.packed as usize].to_vec();
    assert_eq!(
        unpack(e.method, e.size, e.crc, data.clone()).unwrap(),
        long.as_bytes()
    );
    assert!(matches!(
        unpack(e.method, e.size, e.crc ^ 1, data.clone()),
        Err(Error::Damaged(_))
    ));
    assert_eq!(unpack(12, e.size, e.crc, data), Err(Error::Method(12)));
    assert!(local_header_len(&local[head..]).is_err());
}

#[test]
fn says_what_isnt_a_zip_or_is_damaged() {
    assert_eq!(
        Zip::open(Cursor::new(b"hello".to_vec())).err(),
        Some(Error::NotZip)
    );
    let mut zip = write([("a", &b"abc"[..], false)]).unwrap();
    // The data's last byte, before the directory: the checksum no longer matches.
    zip[30 + 1 + 2] = b'x';
    let mut z = Zip::open(Cursor::new(zip)).unwrap();
    assert!(matches!(z.read(0, 10), Err(Error::Damaged(_))));
}

#[test]
fn a_size_the_data_cant_reach_isnt_made_room_for() {
    let text = b"abc".repeat(1000);
    let mut zip = write([("a", &text[..], true)]).unwrap();
    let packed = zip.len();
    // The directory's unpacked size (after its signature, versions, flags, method, time,
    // date, crc and packed size) says 4 GB.
    let dir = (0..packed)
        .find(|&i| u32_at(&zip, i) == Some(CENTRAL))
        .unwrap();
    zip[dir + 24..dir + 28].copy_from_slice(&u32::MAX.to_le_bytes());
    let mut z = Zip::open(Cursor::new(zip)).unwrap();
    assert!(matches!(z.read(0, u64::MAX), Err(Error::Damaged(_))));
    // A big one the data does reach, a thousand times its packed size, unpacks.
    let big = vec![7u8; 1 << 20];
    let zip = write([("b", &big[..], true)]).unwrap();
    assert_eq!(
        Zip::open(Cursor::new(zip))
            .unwrap()
            .read(0, 1 << 20)
            .unwrap(),
        big
    );
}

#[test]
fn pieces_ask_for_what_they_lack() {
    let zip = write([("a.txt", &b"some text"[..], true)]).unwrap();
    let shared = Shared::default();
    *shared.0.borrow_mut() = Pieces::new(zip.len() as u64);
    let mut tries = 0;
    let got = loop {
        tries += 1;
        match Zip::open(shared.clone()).and_then(|mut z| z.read(0, 100)) {
            Ok(b) => break b,
            Err(_) => {
                let needs = shared.0.borrow_mut().take_needs(0);
                assert!(!needs.is_empty(), "it says what it needs");
                for n in needs {
                    let (s, e) = (n.start as usize, (n.start + n.len) as usize);
                    shared.0.borrow_mut().put(n.start, &zip[s..e]);
                }
            }
        }
    };
    assert_eq!(got, b"some text");
    assert!(tries <= 4, "{tries} tries");
}

#[test]
fn a_reader_that_goes_on_names_all_it_lacks_in_one_pass() {
    let files: Vec<(String, Vec<u8>)> = (0..5)
        .map(|i| (format!("{i}.bin"), vec![i as u8; 30_000]))
        .collect();
    let zip = write(files.iter().map(|(n, d)| (n.as_str(), d.as_slice(), false))).unwrap();
    let shared = Shared::default();
    let mut p = Pieces::new(zip.len() as u64);
    // What `open` reads: the longest tail a zip can have, the last two entries and some.
    let tail = zip.len() - TAIL as usize;
    p.put(tail as u64, &zip[tail..]);
    *shared.0.borrow_mut() = p;
    let mut z = Zip::open(shared.clone()).unwrap();
    let got: Vec<_> = (0..5).map(|i| z.read(i, 30_000).is_ok()).collect();
    assert_eq!(got, [false, false, false, true, true]);
    let needs = shared.0.borrow_mut().take_needs(0);
    assert_eq!(needs.len(), 1, "the entries side by side: {needs:?}");
    let n = needs[0];
    shared
        .0
        .borrow_mut()
        .put(n.start, &zip[n.start as usize..(n.start + n.len) as usize]);
    for (i, (_, d)) in files.iter().enumerate() {
        assert_eq!(&z.read(i, 30_000).unwrap(), d);
    }
    assert!(shared.0.borrow_mut().take_needs(0).is_empty());
}

/// `z`'s entry `name` through its reader, in reads of `step` bytes.
fn stream<R: Read + Seek>(
    z: &mut Zip<R>,
    name: &str,
    password: Option<&str>,
    step: usize,
) -> Result<Vec<u8>, Error> {
    let i = z.find(name).expect("it's in the zip");
    let mut r = z.reader(i, password.map(str::as_bytes))?;
    let (mut out, mut buf) = (Vec::new(), vec![0; step]);
    loop {
        match r.read(&mut buf)? {
            0 => return Ok(out),
            n => out.extend_from_slice(&buf[..n]),
        }
    }
}

/// Bytes deflate packs some, but not to nothing.
fn mixed(len: usize) -> Vec<u8> {
    let mut x = 1u32;
    (0..len)
        .map(|i| {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            if i % 3 == 0 { b'a' } else { (x >> 27) as u8 }
        })
        .collect()
}

#[test]
fn writes_as_it_goes_and_reads_as_it_goes() {
    let big = mixed(300_000);
    let mut w = Writer::new(Cursor::new(Vec::new())).unwrap();
    let how = How {
        deflate: true,
        modified: Some(1_709_618_828),
        big: false,
        attributes: None,
    };
    w.start("big.bin", how).unwrap();
    big.chunks(7777).for_each(|c| w.write_all(c).unwrap());
    w.folder("a folder", Some(1_709_618_828)).unwrap();
    w.start(
        "é/stored.bin",
        How {
            big: true,
            ..How::default()
        },
    )
    .unwrap();
    w.write_all(&big).unwrap();
    w.start("empty", how).unwrap();
    w.start("empty too", How::default()).unwrap();
    assert!(w.start("big.bin", how).is_err(), "it's in there already");
    let zip = w.finish().unwrap().into_inner();

    let mut z = Zip::open(Cursor::new(&zip)).unwrap();
    let names: Vec<_> = z.entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(
        names,
        ["big.bin", "a folder/", "é/stored.bin", "empty", "empty too"]
    );
    assert!(z.entries[0].packed < big.len() as u64);
    assert_eq!(z.entries[0].modified(), Some(1_709_618_828));
    assert_eq!(
        z.entries[2].modified(),
        Some(315_532_800),
        "1980 without one"
    );
    assert!(z.entries[1].is_dir() && z.entries[2].plain() && !z.entries[0].plain());
    for step in [1000, 65_536, 1 << 20] {
        assert_eq!(stream(&mut z, "big.bin", None, step).unwrap(), big);
        // A password given for what has none is no matter.
        assert_eq!(
            stream(&mut z, "é/stored.bin", Some("x"), step).unwrap(),
            big
        );
        assert_eq!(stream(&mut z, "empty", None, step).unwrap(), b"");
        assert_eq!(stream(&mut z, "empty too", None, step).unwrap(), b"");
        assert_eq!(stream(&mut z, "a folder/", None, step).unwrap(), b"");
    }
    let at = z.data_start(2).unwrap() as usize;
    assert_eq!(&zip[at..at + big.len()], big);
    for i in 0..5 {
        z.read(i, 1 << 20).unwrap();
    }
}

#[test]
fn reading_as_it_goes_says_whats_damaged() {
    let text = mixed(100_000);
    let good = write([("a", &text[..], true), ("b", &text[..], false)]).unwrap();
    let z = Zip::open(Cursor::new(&good)).unwrap();
    let (a, b) = (z.entries[0].clone(), z.entries[1].clone());
    let dir = (0..good.len())
        .find(|&i| u32_at(&good, i) == Some(CENTRAL))
        .unwrap();
    let fails = |zip: &[u8], name| {
        matches!(
            Zip::open(Cursor::new(zip)).and_then(|mut z| stream(&mut z, name, None, 4096)),
            Err(Error::Damaged(_))
        )
    };
    assert!(!fails(&good, "a") && !fails(&good, "b"));
    // A byte of the data, in the middle.
    for (e, name) in [(&a, "a"), (&b, "b")] {
        let mut zip = good.clone();
        zip[(e.offset + e.packed / 2) as usize] ^= 1;
        assert!(fails(&zip, name), "{name}");
    }
    // The directory's size, either way, and its packed size: past the file's end, and cut.
    for (at, v) in [
        (24, text.len() as u32 - 1),
        (24, text.len() as u32 + 1),
        (20, u32::MAX - 1),
        (20, a.packed as u32 - 100),
    ] {
        let mut zip = good.clone();
        zip[dir + at..dir + at + 4].copy_from_slice(&v.to_le_bytes());
        assert!(fails(&zip, "a"), "{at} {v}");
        let mut z = Zip::open(Cursor::new(&zip)).unwrap();
        assert!(matches!(z.read(0, 1 << 20), Err(Error::Damaged(_))));
    }
}

/// `zip` with `f` done to the first central record (its start) or the end record.
fn changed(zip: &[u8], sig: u32, f: impl Fn(&mut [u8])) -> Vec<u8> {
    let mut zip = zip.to_vec();
    let at = (0..zip.len())
        .find(|&i| u32_at(&zip, i) == Some(sig))
        .unwrap();
    f(&mut zip[at..]);
    zip
}

#[test]
fn reads_a_zip_behind_something_and_before_something() {
    let zip = write([("a", &b"abc"[..], false), ("b", &b"def"[..], false)]).unwrap();
    // A program in front, its length not in the offsets.
    let mut exe = b"MZ and the rest of a program".to_vec();
    exe.extend_from_slice(&zip);
    let mut z = Zip::open(Cursor::new(&exe)).unwrap();
    assert_eq!(z.read(1, 10).unwrap(), b"def");
    assert_eq!(stream(&mut z, "a", None, 10).unwrap(), b"abc");
    // Something after it.
    let mut after = zip.clone();
    after.extend_from_slice(b"\nsent by mail");
    let mut z = Zip::open(Cursor::new(&after)).unwrap();
    assert_eq!(z.read(0, 10).unwrap(), b"abc");
    // A comment that has an end record's signature in it, and room for one after it.
    let comment = [&b"PK\x05\x06"[..], &[0; 40]].concat();
    let mut said = changed(&zip, END, |e| e[20] = comment.len() as u8);
    said.extend_from_slice(&comment);
    let mut z = Zip::open(Cursor::new(&said)).unwrap();
    assert_eq!(z.read(0, 10).unwrap(), b"abc");
}

#[test]
fn an_entry_says_its_own_name_in_utf_8() {
    let raw = b"caf\x82";
    let utf8 = "café";
    let mut block = vec![0x75, 0x70, 5 + utf8.len() as u8, 0, 1];
    block.extend_from_slice(&crc32(raw).to_le_bytes());
    block.extend_from_slice(utf8.as_bytes());
    assert_eq!(name_of(raw, 0, &[]), "café", "MS-DOS's own");
    let raw = b"caf\xff";
    block[5..9].copy_from_slice(&crc32(raw).to_le_bytes());
    assert_eq!(name_of(raw, 0, &block), "café");
    // Renamed since: the checksum is another name's.
    assert_eq!(name_of(b"new", 0, &block), "new");
    // Cut short: the name there is.
    for n in 0..block.len() {
        assert_eq!(name_of(raw, 0, &block[..n]), "caf\u{a0}");
    }
}

#[test]
fn a_name_with_backslashes_is_found_with_slashes() {
    let zip = write([("a\\b.txt", &b"x"[..], false)]).unwrap();
    let z = Zip::open(Cursor::new(&zip)).unwrap();
    assert_eq!(z.find("a/b.txt"), Some(0));
    assert_eq!(z.find("a\\b.txt"), Some(0));
    assert_eq!(z.find("b.txt"), None);
}

#[test]
fn what_surrounds_the_entries_can_be_kept() {
    let zip = write([("a", &b"abc"[..], false), ("b/", b"", false)]).unwrap();
    let mut said = b"#!/bin/sh\n".to_vec();
    said.extend(changed(&zip, END, |e| e[20] = 5));
    said.extend(b"hello");
    let mut z = Zip::open(Cursor::new(&said)).unwrap();
    assert_eq!((z.comment(), z.front()), (&b"hello"[..], 10));
    let dir = z.directory().unwrap();
    let mut out = Cursor::new(Vec::new());
    z.copy_front(&mut out).unwrap();
    let mut w = Writer::new(out).unwrap();
    w.comment(z.comment());
    let mut go = |_: u64| Ok(());
    w.copy(&mut z, &dir, 0, None, &mut go).unwrap();
    // A new name that's there already is refused; the entry's own, twice, isn't.
    assert!(w.copy(&mut z, &dir, 1, Some("a"), &mut go).is_err());
    w.copy(&mut z, &dir, 0, None, &mut go).unwrap();
    let made = w.finish().unwrap().into_inner();
    assert!(made.starts_with(b"#!/bin/sh\nPK"));
    let mut z = Zip::open(Cursor::new(&made)).unwrap();
    assert_eq!((z.comment(), z.front()), (&b"hello"[..], 10));
    assert_eq!(z.entries.len(), 2);
    assert_eq!(z.read(0, 10).unwrap(), b"abc");
}

/// A file written in place of another keeps its permissions, and one renamed keeps a comment
/// that was in the old code page.
#[test]
fn attributes_and_comments_stay() {
    let zip = write([("run.sh", &b"echo"[..], false)]).unwrap();
    // 0755, and a comment of one byte: é in code page 437.
    let at = (0..zip.len())
        .find(|&i| u32_at(&zip, i) == Some(CENTRAL))
        .unwrap();
    let mut said = zip.clone();
    said[at + 38..at + 42].copy_from_slice(&(0o100_755u32 << 16).to_le_bytes());
    said[at + 32] = 1;
    said.insert(at + 46 + 6, 0x82);
    let end = said.len() - 22;
    let size = u32_at(&said, end + 12).unwrap() + 1;
    said[end + 12..end + 16].copy_from_slice(&size.to_le_bytes());
    let mut z = Zip::open(Cursor::new(&said)).unwrap();
    let dir = z.directory().unwrap();
    let mut w = Writer::new(Cursor::new(Vec::new())).unwrap();
    w.copy(&mut z, &dir, 0, Some("ü.sh"), &mut |_| Ok(()))
        .unwrap();
    let how = How {
        attributes: Some(z.entries[0].attributes),
        ..How::default()
    };
    w.start("new.sh", how).unwrap();
    w.write_all(b"echo 2").unwrap();
    let made = w.finish().unwrap().into_inner();
    let mut z = Zip::open(Cursor::new(&made)).unwrap();
    for e in z.entries.iter() {
        assert_eq!(e.attributes.external >> 16, 0o100_755, "{}", e.name);
    }
    assert_eq!(z.entries[0].name, "ü.sh");
    let dir = z.dir;
    let rec = &made[dir.0 as usize..];
    let at = 46 + "ü.sh".len();
    assert_eq!(&rec[at..at + 2], "é".as_bytes());
    assert_eq!(z.read(0, 10).unwrap(), b"echo");
}

/// Pieces packed apart, each knowing only the end of the one before, are one file.
#[cfg(feature = "fast")]
#[test]
fn pieces_packed_apart_are_one_file() {
    let text: String = (0..60_000)
        .map(|i| format!("{} and {i}\n", i % 911))
        .collect();
    let text = text.as_bytes();
    let pieces: Vec<&[u8]> = text.chunks(100_000).collect();
    let mut w = Writer::new(Cursor::new(vec![])).unwrap();
    let how = How {
        deflate: true,
        ..How::default()
    };
    w.start("pieces.txt", how).unwrap();
    let mut packed = 0;
    for (i, piece) in pieces.iter().enumerate() {
        // As another thread would have it, with a packer of its own.
        let before = i.checked_sub(1).map_or(&[][..], |i| pieces[i]);
        let last = i + 1 == pieces.len();
        let piece = Packer::default().piece(piece, before, last).unwrap();
        packed += piece.packed.len();
        w.write_piece(&piece).unwrap();
    }
    assert!(io::Write::write(&mut w, b"more").is_err());
    let mut p = Packer::default();
    let whole = p.whole(text.to_vec(), true).unwrap();
    // Cutting it up costs little.
    assert!(packed < whole.packed.len() * 101 / 100);
    w.add_piece("whole.txt", how, whole).unwrap();
    // One that doesn't get smaller is stored, and so is an empty one.
    let tiny = p.whole(b"ab".to_vec(), true).unwrap();
    assert!(!tiny.deflated);
    w.add_piece("tiny.txt", how, tiny).unwrap();
    let empty = p.whole(vec![], true).unwrap();
    w.add_piece("empty.txt", how, empty).unwrap();
    w.start("none.txt", how).unwrap();
    w.write_piece(&p.piece(&[], &[], true).unwrap()).unwrap();
    // A piece packed otherwise than its file is refused.
    w.start("bad.txt", how).unwrap();
    assert!(w.write_piece(&Piece::stored(b"x".to_vec())).is_err());
    w.write_piece(&p.piece(b"x", &[], true).unwrap()).unwrap();
    let made = w.finish().unwrap().into_inner();
    let mut z = Zip::open(Cursor::new(made)).unwrap();
    let mut read = |n: &str| z.read_name(n, 1 << 24).unwrap().unwrap();
    assert!(read("pieces.txt") == text && read("whole.txt") == text);
    assert_eq!(read("tiny.txt"), b"ab");
    assert_eq!((read("empty.txt"), read("none.txt")), (vec![], vec![]));
    assert_eq!(read("bad.txt"), b"x");
}
