//! Each format listed, read, extracted and made a ZIP, from archives made here in a scratch
//! folder; RAR from two small archives of the `unrar` crate's tests (`tests/data`), as nothing
//! may make one.

use ferry_ext_archive::{Format, Item, extract, list, read, read_part, to_zip};
use ferry_ext_archive::{extract_in, list_in, read_in, read_part_in, to_zip_in};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

const HELLO: &[u8] = b"hello from inside the archive";

fn big() -> Vec<u8> {
    (0..300_000u32).map(|i| (i * 31 % 253) as u8).collect()
}

fn tar_bytes() -> Vec<u8> {
    let mut b = tar::Builder::new(Vec::new());
    let mut dir = tar::Header::new_gnu();
    dir.set_entry_type(tar::EntryType::Directory);
    dir.set_size(0);
    dir.set_mode(0o755);
    dir.set_cksum();
    b.append_data(&mut dir, "docs/", std::io::empty()).unwrap();
    for (name, data) in [("docs/hello.txt", HELLO.to_vec()), ("big.bin", big())] {
        let mut h = tar::Header::new_gnu();
        h.set_size(data.len() as u64);
        h.set_mode(0o644);
        h.set_cksum();
        b.append_data(&mut h, name, data.as_slice()).unwrap();
    }
    b.into_inner().unwrap()
}

/// The archive of `format` holding docs/hello.txt and big.bin, made in `dir`.
fn make(dir: &Path, format: Format) -> PathBuf {
    match format {
        Format::Tar => {
            let p = dir.join("a.tar");
            std::fs::write(&p, tar_bytes()).unwrap();
            p
        }
        Format::TarGz => {
            let p = dir.join("a.tar.gz");
            let mut e = flate2::write::GzEncoder::new(
                std::fs::File::create(&p).unwrap(),
                flate2::Compression::default(),
            );
            e.write_all(&tar_bytes()).unwrap();
            e.finish().unwrap();
            p
        }
        Format::Iso => unreachable!("nothing here makes one: see `disc`"),
        Format::TarBz2 => {
            let p = dir.join("a.tbz2");
            let mut e = bzip2::write::BzEncoder::new(
                std::fs::File::create(&p).unwrap(),
                bzip2::Compression::default(),
            );
            e.write_all(&tar_bytes()).unwrap();
            e.finish().unwrap();
            p
        }
        Format::TarZst => {
            let p = dir.join("a.tar.zst");
            // Two frames, one after the other, as zstd's own tools may write them.
            let tar = tar_bytes();
            let (a, b) = tar.split_at(tar.len() / 2);
            let mut out = zstd::encode_all(a, 0).unwrap();
            out.extend(zstd::encode_all(b, 0).unwrap());
            std::fs::write(&p, out).unwrap();
            p
        }
        Format::SevenZ => {
            let src = dir.join("src");
            std::fs::create_dir_all(src.join("docs")).unwrap();
            std::fs::write(src.join("docs/hello.txt"), HELLO).unwrap();
            std::fs::write(src.join("big.bin"), big()).unwrap();
            let p = dir.join("a.7z");
            sevenz_rust2::compress_to_path(&src, &p).unwrap();
            p
        }
        Format::Rar | Format::Gz => unreachable!(),
    }
}

fn names(items: &[Item]) -> Vec<String> {
    let mut n: Vec<String> = items.iter().map(|i| i.name.clone()).collect();
    n.sort();
    n
}

#[test]
fn tar_7z_are_listed_read_and_made_zips() {
    for format in [
        Format::Tar,
        Format::TarGz,
        Format::TarBz2,
        Format::TarZst,
        Format::SevenZ,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let a = make(dir.path(), format);
        assert_eq!(Format::of(&a.to_string_lossy()), Some(format));

        let l = list(&a, format, 100).unwrap();
        assert_eq!(
            names(&l.items),
            ["big.bin", "docs/", "docs/hello.txt"],
            "{format:?}"
        );
        assert_eq!(l.total, 3);
        let hello = l.items.iter().find(|i| i.name == "docs/hello.txt").unwrap();
        assert_eq!((hello.size, hello.dir), (HELLO.len() as u64, false));
        assert_eq!(list(&a, format, 1).unwrap().items.len(), 1);
        assert_eq!(list(&a, format, 1).unwrap().total, 3);

        assert_eq!(read(&a, format, "docs/hello.txt", 1000).unwrap(), HELLO);
        assert_eq!(read(&a, format, "/docs/hello.txt", 1000).unwrap(), HELLO);
        assert!(read(&a, format, "big.bin", 1000).is_err(), "over the cap");
        assert_eq!(read(&a, format, "big.bin", 1 << 20).unwrap(), big());
        assert!(
            read(&a, format, "nope", 1000)
                .unwrap_err()
                .contains("isn't in")
        );
        assert!(read(&a, format, "docs", 1000).is_err(), "a folder");

        let (part, size) = read_part(&a, format, "big.bin", 1000, 10, 100).unwrap();
        assert_eq!((part.as_slice(), size), (&big()[1000..1010], 300_000));
        assert!(read_part(&a, format, "big.bin", 0, u64::MAX, 100).is_err());

        let out = dir.path().join("out.bin");
        assert_eq!(extract(&a, format, "big.bin", &out).unwrap(), 300_000);
        assert_eq!(std::fs::read(&out).unwrap(), big());
        let missing = dir.path().join("missing.bin");
        assert!(extract(&a, format, "nope", &missing).is_err());
        assert!(!missing.exists());

        let z = dir.path().join("a.zip");
        assert_eq!(to_zip(&a, format, &z, &AtomicBool::new(false)).unwrap(), 2);
        let mut zip = ferry_zip::Zip::open(std::fs::File::open(&z).unwrap()).unwrap();
        let got = zip.read_name("big.bin", 1 << 30).unwrap().unwrap();
        assert_eq!(got, big());
        assert!(zip.find("docs/hello.txt").is_some());

        let stopped = dir.path().join("stopped.zip");
        assert!(to_zip(&a, format, &stopped, &AtomicBool::new(true)).is_err());
        assert!(!stopped.exists());
    }
}

fn data(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data")
        .join(name)
}

#[test]
fn rar_is_listed_read_and_made_a_zip() {
    let a = data("version.rar");
    let l = list(&a, Format::Rar, 100).unwrap();
    assert_eq!(names(&l.items), ["VERSION"]);
    let size = l.items[0].size;
    let got = read(&a, Format::Rar, "VERSION", 1000).unwrap();
    assert_eq!(got.len() as u64, size);
    let (part, all) = read_part(&a, Format::Rar, "VERSION", 1, 2, 100).unwrap();
    assert_eq!((part.as_slice(), all), (&got[1..3], size));
    assert!(read(&a, Format::Rar, "nope", 1000).is_err());

    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("VERSION");
    assert_eq!(extract(&a, Format::Rar, "VERSION", &out).unwrap(), size);
    assert_eq!(std::fs::read(&out).unwrap(), got);

    let z = dir.path().join("version.zip");
    assert_eq!(
        to_zip(&a, Format::Rar, &z, &AtomicBool::new(false)).unwrap(),
        1
    );
    let mut zip = ferry_zip::Zip::open(std::fs::File::open(&z).unwrap()).unwrap();
    let back = zip.read_name("VERSION", 1 << 30).unwrap().unwrap();
    assert_eq!(back, got);
}

#[test]
fn locked_and_broken_archives_say_so() {
    let locked = data("crypted.rar");
    // The names are there to list; the files can't be read.
    assert!(!list(&locked, Format::Rar, 10).unwrap().items.is_empty());
    let e = read(&locked, Format::Rar, ".gitignore", 1000).unwrap_err();
    assert!(e.contains("password"), "{e}");

    let dir = tempfile::tempdir().unwrap();
    for (name, format) in [
        ("x.rar", Format::Rar),
        ("x.7z", Format::SevenZ),
        ("x.tgz", Format::TarGz),
        ("x.tzst", Format::TarZst),
    ] {
        let p = dir.path().join(name);
        std::fs::write(&p, b"not an archive at all, just some words").unwrap();
        assert!(list(&p, format, 10).is_err(), "{name}");
        let z = dir.path().join("x.zip");
        assert!(
            to_zip(&p, format, &z, &AtomicBool::new(false)).is_err(),
            "{name}"
        );
        assert!(!z.exists(), "{name}");
    }
}

/// Every RAR fixture's names, as UnRAR lists them.
fn unrar_listing(a: &Path) -> Option<Vec<(String, u64, bool)>> {
    let mut out = Vec::new();
    for h in unrar::Archive::new(a).open_for_listing().ok()? {
        let h = h.ok()?;
        let dir = h.is_directory();
        let mut n = h.filename.to_string_lossy().replace('\\', "/");
        if dir {
            n.push('/');
        }
        out.push((n, h.unpacked_size, dir));
    }
    Some(out)
}

#[test]
fn a_rars_headers_list_what_unrar_lists() {
    let mut compared = 0;
    for f in std::fs::read_dir(data("")).unwrap() {
        let a = f.unwrap().path();
        let name = a.file_name().unwrap().to_string_lossy().into_owned();
        let mut file = std::fs::File::open(&a).unwrap();
        let got = list_in(&mut file, &name, Format::Rar, 1000);
        let Some(want) = unrar_listing(&a) else {
            // UnRAR won't list a part without the others beside it, or names locked with a
            // password; the headers give a part's own files, and say when they're locked.
            if let Err(e) = got {
                assert!(e.contains("password"), "{name}: {e}");
            }
            continue;
        };
        let got = got.unwrap_or_else(|e| panic!("{name}: {e}"));
        let got: Vec<_> = got
            .items
            .iter()
            .map(|i| (i.name.clone(), i.size, i.dir))
            .collect();
        // UnRAR also lists a file carried on from an earlier part; the headers give it in the
        // part it starts in.
        let want: Vec<_> = want.into_iter().filter(|w| got.contains(w)).collect();
        assert_eq!(got, want, "{name}");
        compared += 1;

        // A file held as it is reads the same in place as UnRAR unpacks it.
        let l = list(&a, Format::Rar, 1000).unwrap();
        for i in l.items.iter().filter(|i| i.at.is_some()) {
            let mut file = std::fs::File::open(&a).unwrap();
            let here = read_in(&mut file, &name, Format::Rar, &i.name, 1 << 30).unwrap();
            assert_eq!(
                here,
                read(&a, Format::Rar, &i.name, 1 << 30).unwrap(),
                "{name}"
            );
        }
    }
    assert!(compared >= 8, "{compared}");
}

#[test]
fn a_compressed_rar_file_needs_the_archive_on_the_computer() {
    let a = data("version.rar");
    let mut file = std::fs::File::open(&a).unwrap();
    let l = list_in(&mut file, "version.rar", Format::Rar, 10).unwrap();
    let item = &l.items[0];
    if item.needs_file(Format::Rar) {
        let e = read_in(&mut file, "version.rar", Format::Rar, "VERSION", 1000).unwrap_err();
        assert!(e.contains("compressed"), "{e}");
    }
}

#[test]
fn tar_and_7z_are_read_through_a_reader() {
    for format in [
        Format::Tar,
        Format::TarGz,
        Format::TarBz2,
        Format::TarZst,
        Format::SevenZ,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let a = make(dir.path(), format);
        let bytes = std::fs::read(&a).unwrap();
        let mut r = std::io::Cursor::new(bytes.clone());
        let l = list_in(&mut r, "a", format, 100).unwrap();
        assert_eq!(names(&l.items), ["big.bin", "docs/", "docs/hello.txt"]);
        let big_item = l.items.iter().find(|i| i.name == "big.bin").unwrap();
        if format == Format::Tar {
            // A plain tar's file lies as it is.
            let at = big_item.at.unwrap() as usize;
            assert_eq!(&bytes[at..at + 300_000], big().as_slice());
        } else {
            assert_eq!(big_item.at, None, "{format:?}");
        }
        assert_eq!(
            read_in(&mut r, "a", format, "docs/hello.txt", 1000).unwrap(),
            HELLO
        );
        let (part, size) = read_part_in(&mut r, "a", format, "big.bin", 1000, 10, 100).unwrap();
        assert_eq!((part.as_slice(), size), (&big()[1000..1010], 300_000));
        let out = dir.path().join("out.bin");
        assert_eq!(
            extract_in(&mut r, "a", format, "big.bin", &out).unwrap(),
            300_000
        );
        assert_eq!(std::fs::read(&out).unwrap(), big());
        let z = dir.path().join("a.zip");
        assert_eq!(
            to_zip_in(&mut r, "a", format, &z, &AtomicBool::new(false)).unwrap(),
            2
        );
    }
}

/// A reader that counts the bytes read through it.
struct Counted<R> {
    r: R,
    read: u64,
}

impl<R: std::io::Read> std::io::Read for Counted<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.r.read(buf)?;
        self.read += n as u64;
        Ok(n)
    }
}

impl<R: std::io::Seek> std::io::Seek for Counted<R> {
    fn seek(&mut self, to: std::io::SeekFrom) -> std::io::Result<u64> {
        self.r.seek(to)
    }
}

#[test]
fn a_plain_tar_is_listed_from_its_headers_alone() {
    let dir = tempfile::tempdir().unwrap();
    let a = make(dir.path(), Format::Tar);
    let mut r = Counted {
        r: std::io::Cursor::new(std::fs::read(&a).unwrap()),
        read: 0,
    };
    let l = list_in(&mut r, "a.tar", Format::Tar, 100).unwrap();
    assert_eq!(l.total, 3);
    assert!(r.read < 10_000, "read {} bytes", r.read);
    r.read = 0;
    assert_eq!(
        read_in(&mut r, "a.tar", Format::Tar, "docs/hello.txt", 1000).unwrap(),
        HELLO
    );
    assert!(r.read < 10_000, "read {} bytes", r.read);
}

/// A file's size in the archive is given where it has one of its own.
#[test]
fn sizes_in_the_archive_are_given_when_known() {
    let dir = tempfile::tempdir().unwrap();
    let packed = |a: &Path, format, name: &str| {
        let l = list(a, format, 100).unwrap();
        l.items.iter().find(|i| i.name == name).unwrap().packed
    };
    let tar = make(dir.path(), Format::Tar);
    assert_eq!(packed(&tar, Format::Tar, "big.bin"), Some(300_000));
    let gz = make(dir.path(), Format::TarGz);
    assert_eq!(packed(&gz, Format::TarGz, "big.bin"), None);

    // A block for each file, then one for them all.
    let seven = make(dir.path(), Format::SevenZ);
    let whole = std::fs::metadata(&seven).unwrap().len();
    let big = packed(&seven, Format::SevenZ, "big.bin").unwrap();
    let hello = packed(&seven, Format::SevenZ, "docs/hello.txt").unwrap();
    assert!(hello > 0 && big > hello && big + hello < whole);
    let solid = dir.path().join("solid.7z");
    let mut w = sevenz_rust2::ArchiveWriter::create(&solid).unwrap();
    w.push_source_path(dir.path().join("src"), |_| true)
        .unwrap();
    w.finish().unwrap();
    assert_eq!(packed(&solid, Format::SevenZ, "big.bin"), None);

    assert_eq!(
        packed(&data("version.rar"), Format::Rar, "VERSION"),
        Some(21)
    );
    // The last file of a part goes on in the next one.
    let part = data("archive.part1.rar");
    assert_eq!(packed(&part, Format::Rar, "build.rs"), Some(546));
    assert_eq!(packed(&part, Format::Rar, "vendor/unrar/archive.cpp"), None);
}

/// The disc image `name` of tests/discs, unpacked into `dir`. Each holds docs/hello.txt,
/// big.bin, a file with a long name and an empty one. macOS's hdiutil made udf.iso, whose big.bin
/// is in its UDF folders and not its ISO 9660 ones, and joliet.iso; bsdtar made rockridge.iso.
/// Those two have a link.
fn disc(dir: &Path, name: &str) -> PathBuf {
    let p = dir.join(name);
    let gz = format!("{name}.gz");
    let gz = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/discs")
        .join(gz);
    extract(&gz, Format::Gz, name, &p).unwrap();
    p
}

#[test]
fn discs_are_listed_read_and_made_zips() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["udf.iso", "joliet.iso", "rockridge.iso"] {
        let a = disc(dir.path(), name);
        let l = list(&a, Format::Iso, 100).unwrap();
        let mut want = vec![
            "A long name, with ảnh.txt",
            "big.bin",
            "docs/",
            "docs/hello.txt",
            "empty.txt",
        ];
        if name == "joliet.iso" {
            // Joliet has no links: hdiutil keeps one as a file of where it leads, as macOS shows it.
            want.push("link");
        }
        assert_eq!(names(&l.items), want, "{name}");
        let hello = l.items.iter().find(|i| i.name == "docs/hello.txt").unwrap();
        // 2026-01-02 03:04:05 at UTC+7.
        assert_eq!(hello.changed, ferry_ext_archive::When::Utc(1_767_297_845));
        // Its bytes lie as they are.
        let at = hello.at.unwrap() as usize;
        assert_eq!(&std::fs::read(&a).unwrap()[at..at + HELLO.len()], HELLO);
        let get = |n: &str| read(&a, Format::Iso, n, 1 << 20);
        assert_eq!(get("docs/hello.txt").unwrap(), HELLO);
        assert_eq!(get("big.bin").unwrap(), big());
        assert_eq!(get("empty.txt").unwrap(), b"");
        assert!(get("docs").unwrap_err().contains("is a folder"));
        assert!(get("nope").unwrap_err().contains("isn't in the ISO"));
        let (part, size) = read_part(&a, Format::Iso, "big.bin", 2000, 5000, 1 << 20).unwrap();
        assert_eq!((part.as_slice(), size), (&big()[2000..7000], 300_000));
        let zip = dir.path().join("out.zip");
        let n = to_zip(&a, Format::Iso, &zip, &AtomicBool::new(false)).unwrap();
        assert_eq!(n as usize, want.len() - 1);
    }
}

#[test]
fn a_disc_cut_short_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let a = disc(dir.path(), "rockridge.iso");
    let whole = std::fs::read(&a).unwrap();
    std::fs::write(&a, &whole[..200_000]).unwrap();
    let l = list(&a, Format::Iso, 100).unwrap();
    let big = l.items.iter().find(|i| i.name == "big.bin").unwrap();
    assert_eq!(big.at, None);
    let e = read(&a, Format::Iso, "big.bin", 1 << 20).unwrap_err();
    assert!(e.contains("ends before"), "{e}");
}

/// Found by fuzzing an earlier 7z reader: unpacking a.7z panicked, and listing many.7z, 75 bytes
/// that say they hold more files than there's memory for, took over 30 s.
#[test]
fn a_damaged_7z_says_so() {
    let damaged = |name: &str| data("").join("../damaged").join(name);
    let p = damaged("a.7z");
    let l = list(&p, Format::SevenZ, 10).unwrap();
    let name = &l.items.iter().find(|i| !i.dir).unwrap().name;
    let e = read(&p, Format::SevenZ, name, 1 << 20).unwrap_err();
    assert!(e.starts_with("Couldn't unpack big.bin"), "{e}");
    let e = list(&damaged("many.7z"), Format::SevenZ, 10).unwrap_err();
    assert!(e.starts_with("Couldn't read many.7z"), "{e}");
}
