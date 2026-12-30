use crate::device::{Entry, Result, Transport};

/// The computer's files, as if on another device: kind "test", so copies from it go through
/// a temporary file, with the default `read_to` and `replace_from`.
struct Other;

impl Transport for Other {
    fn kind(&self) -> &'static str {
        "test"
    }
    fn label(&self) -> String {
        "test".into()
    }
    fn default_dir(&self) -> String {
        "/".into()
    }
    fn quick_dirs(&self) -> Vec<(String, String)> {
        vec![]
    }
    fn listdir(&self, path: &str) -> Result<Vec<Entry>> {
        crate::local::Local.listdir(path)
    }
    fn stat(&self, path: &str) -> Result<Option<Entry>> {
        crate::local::Local.stat(path)
    }
    fn read(&self, path: &str) -> Result<(Vec<u8>, String)> {
        crate::local::Local.read(path)
    }
    fn read_range(&self, path: &str, start: u64, len: u64) -> Result<Vec<u8>> {
        crate::local::Local.read_range(path, start, len)
    }
    fn version(&self, path: &str) -> Result<Option<String>> {
        crate::local::Local.version(path)
    }
    fn replace(&self, path: &str, data: &[u8], exists: bool) -> Result<String> {
        crate::local::Local.replace(path, data, exists)
    }
    fn delete(&self, path: &str, is_dir: bool) -> Result<()> {
        crate::local::Local.delete(path, is_dir)
    }
    fn make_dir(&self, path: &str) -> Result<()> {
        crate::local::Local.make_dir(path)
    }
    fn rename(&self, path: &str, new_name: &str) -> Result<()> {
        crate::local::Local.rename(path, new_name)
    }
}

#[test]
fn big_files_are_copied_through_a_file() {
    use std::fs;
    let root = std::env::temp_dir().join(format!("ferry-big-copy-test-{}", std::process::id()));
    let (src, dst) = (root.join("src"), root.join("dst"));
    fs::create_dir_all(&src).unwrap();
    fs::create_dir_all(&dst).unwrap();
    let big: Vec<u8> = (0..super::PIECE + 12345).map(|i| (i % 251) as u8).collect();
    fs::write(src.join("big.bin"), &big).unwrap();
    let s = |p: &std::path::Path| crate::platform::app_path(p);
    let stop = std::sync::atomic::AtomicBool::new(false);
    let mac = crate::Device::new(Box::new(crate::local::Local));
    let other = crate::Device::new(Box::new(Other));
    let opts = super::Opts {
        verify: true,
        ..Default::default()
    };
    // From the other device (through a temporary file) to this computer, and back as a move.
    let r = super::run_transfer(
        &other,
        &mac,
        false,
        1,
        &[s(&src.join("big.bin"))],
        &s(&dst),
        opts,
        &stop,
        |_| {},
    )
    .unwrap();
    assert_eq!((r.copied, r.skipped.len()), (1, 0), "{:?}", r.skipped);
    assert!(fs::read(dst.join("big.bin")).unwrap() == big);
    fs::create_dir(root.join("back")).unwrap();
    let r = super::run_transfer(
        &mac,
        &other,
        false,
        1,
        &[s(&dst.join("big.bin"))],
        &s(&root.join("back")),
        super::Opts {
            moving: true,
            ..opts
        },
        &stop,
        |_| {},
    )
    .unwrap();
    assert_eq!(
        (r.copied, r.skipped.len(), r.backups.len()),
        (1, 0, 1),
        "{:?}",
        r.skipped
    );
    assert!(fs::read(root.join("back/big.bin")).unwrap() == big);
    assert!(
        fs::read(&r.backups[0]).unwrap() == big,
        "the moved original was backed up whole"
    );
    assert!(!dst.join("big.bin").exists());
    // Replacing a big file backs the old one up through a file too.
    let r = super::run_transfer(
        &other,
        &mac,
        false,
        1,
        &[s(&src.join("big.bin"))],
        &s(&root.join("back")),
        super::Opts {
            replace: true,
            ..opts
        },
        &stop,
        |_| {},
    )
    .unwrap();
    assert_eq!((r.copied, r.backups.len()), (1, 1));
    assert!(fs::read(&r.backups[0]).unwrap() == big);
    for b in r.backups {
        fs::remove_file(b).unwrap();
    }
    let left: Vec<_> = fs::read_dir(std::env::temp_dir())
        .unwrap()
        .flatten()
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with(&format!("ferry-files-transfer-{}-", std::process::id()))
        })
        .collect();
    assert!(left.is_empty(), "temporary copies are deleted");
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn transfer_copies_and_moves_folders() {
    use std::fs;
    let root = std::env::temp_dir().join(format!("ferry-transfer-test-{}", std::process::id()));
    let (src, dst) = (root.join("src"), root.join("dst"));
    fs::create_dir_all(src.join("book/inner")).unwrap();
    fs::create_dir_all(dst.join("book")).unwrap();
    fs::write(src.join("book/a.txt"), b"a").unwrap();
    fs::write(src.join("book/inner/b.txt"), b"bb").unwrap();
    fs::write(dst.join("book/a.txt"), b"old").unwrap();
    let mac = crate::Device::new(Box::new(crate::local::Local));
    let s = |p: &std::path::Path| crate::platform::app_path(p);
    let stop = std::sync::atomic::AtomicBool::new(false);
    let paths = [s(&src.join("book"))];
    let r = super::run_transfer(
        &mac,
        &mac,
        true,
        1,
        &paths,
        &s(&dst),
        super::Opts {
            moving: false,
            resume: false,
            verify: true,
            replace: false,
            ..Default::default()
        },
        &stop,
        |_| {},
    )
    .unwrap();
    assert_eq!(r.copied, 1);
    assert_eq!(r.skipped.len(), 1, "the existing a.txt is skipped");
    assert_eq!(fs::read(dst.join("book/a.txt")).unwrap(), b"old");
    assert_eq!(fs::read(dst.join("book/inner/b.txt")).unwrap(), b"bb");
    assert!(
        r.made.is_empty(),
        "book was there before: merged into, not made"
    );
    // A copy into a fresh folder makes book there; undoing it removes all of it.
    fs::create_dir(root.join("copied")).unwrap();
    let r = super::run_transfer(
        &mac,
        &mac,
        true,
        1,
        &paths,
        &s(&root.join("copied")),
        super::Opts::default(),
        &stop,
        |_| {},
    )
    .unwrap();
    assert_eq!(r.made, vec![s(&root.join("copied/book"))]);
    assert_eq!(
        crate::files::remove_all(&mac, &r.made[0]).unwrap(),
        2,
        "a.txt and b.txt backed up"
    );
    assert!(!root.join("copied/book").exists());
    // Resuming: b.txt is there with the same size (done); a.txt differs (skipped, kept).
    let r = super::run_transfer(
        &mac,
        &mac,
        true,
        1,
        &paths,
        &s(&dst),
        super::Opts {
            moving: false,
            resume: true,
            verify: true,
            replace: false,
            ..Default::default()
        },
        &stop,
        |_| {},
    )
    .unwrap();
    assert_eq!((r.copied, r.already, r.skipped.len()), (0, 1, 1));
    assert!(r.skipped[0].1.contains("different"));
    assert_eq!(fs::read(dst.join("book/a.txt")).unwrap(), b"old");
    // Into itself is refused.
    let r = super::run_transfer(
        &mac,
        &mac,
        true,
        1,
        &paths,
        &s(&src.join("book/inner")),
        super::Opts {
            moving: false,
            resume: false,
            verify: true,
            replace: false,
            ..Default::default()
        },
        &stop,
        |_| {},
    )
    .unwrap();
    assert_eq!((r.copied, r.skipped.len()), (0, 1));
    // Move to a fresh folder on the same disk: moved whole, nothing copied or backed up.
    fs::create_dir(root.join("moved")).unwrap();
    let r = super::run_transfer(
        &mac,
        &mac,
        true,
        1,
        &paths,
        &s(&root.join("moved")),
        super::Opts {
            moving: true,
            resume: false,
            verify: true,
            replace: false,
            ..Default::default()
        },
        &stop,
        |_| {},
    )
    .unwrap();
    assert_eq!(
        (r.moved, r.copied, r.skipped.len(), r.backups.len()),
        (1, 0, 0, 0)
    );
    assert_eq!(r.made, vec![s(&root.join("moved/book"))]);
    assert!(!src.join("book").exists());
    assert_eq!(
        fs::read(root.join("moved/book/inner/b.txt")).unwrap(),
        b"bb"
    );
    // Into a folder that has one by that name: merged file by file (a.txt is there, skipped).
    fs::create_dir_all(root.join("merge/book")).unwrap();
    fs::write(root.join("merge/book/a.txt"), b"there").unwrap();
    let r = super::run_transfer(
        &mac,
        &mac,
        true,
        1,
        &[s(&root.join("moved/book"))],
        &s(&root.join("merge")),
        super::Opts {
            moving: true,
            ..Default::default()
        },
        &stop,
        |_| {},
    )
    .unwrap();
    assert_eq!((r.moved, r.copied, r.skipped.len()), (0, 1, 1));
    assert_eq!(fs::read(root.join("merge/book/a.txt")).unwrap(), b"there");
    assert_eq!(
        fs::read(root.join("moved/book/a.txt")).unwrap(),
        b"a",
        "the skipped original stays"
    );
    for b in r.backups {
        fs::remove_file(b).unwrap();
    }
    // Cancelled before starting: nothing happens.
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    let r = super::run_transfer(
        &mac,
        &mac,
        true,
        1,
        &[s(&dst.join("book"))],
        &s(&root.join("moved")),
        super::Opts {
            moving: true,
            ..Default::default()
        },
        &stop,
        |_| {},
    )
    .unwrap();
    assert!(r.cancelled && r.copied == 0 && dst.join("book/a.txt").exists());
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn sync_copies_only_what_is_missing() {
    use std::fs;
    let root = std::env::temp_dir().join(format!("ferry-sync-test-{}", std::process::id()));
    let (a, b) = (root.join("a"), root.join("b"));
    fs::create_dir_all(a.join("x/y")).unwrap();
    fs::create_dir_all(b.join("x")).unwrap();
    fs::write(a.join("same.txt"), b"1").unwrap();
    fs::write(b.join("same.txt"), b"2").unwrap();
    fs::write(a.join("big.txt"), b"long").unwrap();
    fs::write(b.join("big.txt"), b"s").unwrap();
    fs::write(a.join("x/new.txt"), b"n").unwrap();
    fs::write(a.join("x/y/deep.txt"), b"dd").unwrap();
    fs::write(a.join(".hid"), b"").unwrap();
    fs::write(b.join("x/only-b.txt"), b"").unwrap();
    let mac = crate::Device::new(Box::new(crate::local::Local));
    let s = |p: &std::path::Path| crate::platform::app_path(p);
    let mut c = super::Comparison::default();
    super::compare_dirs(&mac, &s(&a), &mac, &s(&b), "", false, &mut c).unwrap();
    let mut missing: Vec<_> = c
        .missing
        .iter()
        .map(|i| i.to.strip_prefix(&s(&b)).unwrap().to_string())
        .collect();
    missing.sort();
    assert_eq!(missing, ["/x/new.txt", "/x/y", "/x/y/deep.txt"]);
    assert_eq!(
        (c.differ, c.extra, c.same),
        (
            vec!["big.txt".to_string()],
            vec!["x/only-b.txt".to_string()],
            1
        )
    );
    let stop = std::sync::atomic::AtomicBool::new(false);
    let report = super::TransferReport::default();
    let r = super::run_items(
        &mac,
        &mac,
        1,
        &c.missing,
        super::Opts::default(),
        &stop,
        |_| {},
        report,
    )
    .unwrap();
    assert_eq!((r.copied, r.skipped.len()), (2, 0));
    assert_eq!(fs::read(b.join("x/y/deep.txt")).unwrap(), b"dd");
    assert_eq!(
        fs::read(b.join("big.txt")).unwrap(),
        b"s",
        "different files are left alone"
    );
    assert!(!b.join(".hid").exists(), "hidden files only when asked");
    assert!(super::refuse_nested(true, &s(&a), &s(&a.join("x"))).is_err());

    // Update replaces the file that differs; Mirror also removes what was listed.
    fs::write(b.join("x/also-b.txt"), b"").unwrap();
    let r = super::run_sync(
        &mac,
        &mac,
        &s(&a),
        &s(&b),
        false,
        super::SyncMode::Update,
        &[],
        1,
        super::Opts::default(),
        &stop,
        |_| {},
    )
    .unwrap();
    assert_eq!((r.copied, r.backups.len(), r.removed), (1, 1, 0));
    assert_eq!(fs::read(b.join("big.txt")).unwrap(), b"long");
    assert!(b.join("x/only-b.txt").exists());
    let listed = ["x/only-b.txt".to_string()];
    let r = super::run_sync(
        &mac,
        &mac,
        &s(&a),
        &s(&b),
        false,
        super::SyncMode::Mirror,
        &listed,
        1,
        super::Opts::default(),
        &stop,
        |_| {},
    )
    .unwrap();
    assert_eq!((r.copied, r.removed), (0, 1));
    assert!(!b.join("x/only-b.txt").exists());
    assert!(b.join("x/also-b.txt").exists(), "only what was listed goes");
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn marks_and_replace() {
    let root = std::env::temp_dir().join(format!("ff-marks-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (a, b) = (root.join("a"), root.join("b"));
    for d in [&a, &b] {
        std::fs::create_dir_all(d.join("dir")).unwrap();
        std::fs::write(d.join("dir/x.txt"), "x").unwrap();
        std::fs::write(d.join("same.txt"), "same").unwrap();
        std::fs::write(d.join("tie.txt"), if d == &a { "aaaa" } else { "bbbb" }).unwrap();
    }
    std::fs::write(a.join("only.txt"), "only").unwrap();
    std::fs::write(b.join("theirs.txt"), "t").unwrap();
    std::fs::write(b.join("grew.txt"), "old").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1100));
    std::fs::write(a.join("grew.txt"), "newer").unwrap();
    let s = |p: &std::path::Path| crate::platform::app_path(p);
    let mac = crate::Device::new(Box::new(crate::local::Local));
    let m = super::mark_dirs(&mac, &s(&a), &mac, &s(&b), false, false).unwrap();
    assert_eq!(m.a["only.txt"], "only");
    assert_eq!(m.b["theirs.txt"], "only");
    assert_eq!(
        (m.a["same.txt"], m.a["dir"], m.a["tie.txt"]),
        ("same", "same", "same"),
        "by size"
    );
    assert_eq!((m.a["grew.txt"], m.b["grew.txt"]), ("newer", "older"));
    let m = super::mark_dirs(&mac, &s(&a), &mac, &s(&b), false, true).unwrap();
    assert_ne!(m.a["tie.txt"], "same", "by content");
    assert_eq!(m.a["same.txt"], "same");

    let stop = std::sync::atomic::AtomicBool::new(false);
    let paths = [s(&a.join("grew.txt"))];
    let opts = super::Opts {
        replace: true,
        verify: true,
        ..Default::default()
    };
    let r = super::run_transfer(&mac, &mac, true, 1, &paths, &s(&b), opts, &stop, |_| {}).unwrap();
    assert_eq!((r.copied, r.backups.len(), r.made.len()), (1, 1, 0));
    assert_eq!(
        std::fs::read_to_string(b.join("grew.txt")).unwrap(),
        "newer"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_default_read_to_copies_in_parts_with_progress_and_cancel() {
    use std::sync::atomic::AtomicBool;
    let root = std::env::temp_dir().join(format!("ferry-read-to-test-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    // Bigger than one part (4 MB) and not a multiple of it.
    let data: Vec<u8> = (0..(9 << 20) + 321).map(|i| (i % 253) as u8).collect();
    let src = root.join("src.bin");
    std::fs::write(&src, &data).unwrap();
    let path = crate::platform::app_path(&src);
    let to = root.join("copy.bin");
    let stop = AtomicBool::new(false);
    let mut seen = vec![];
    let version = Other
        .read_to(&path, &to, &mut |n| seen.push(n), &stop)
        .unwrap();
    assert_eq!(std::fs::read(&to).unwrap(), data);
    assert_eq!(seen.iter().sum::<u64>(), data.len() as u64);
    assert!(seen.len() >= 3);
    assert_eq!(version, Other.version(&path).unwrap().unwrap());
    // Cancelled before the first part.
    let stopped = AtomicBool::new(true);
    let e = Other
        .read_to(&path, &to, &mut |_| {}, &stopped)
        .unwrap_err();
    assert_eq!(e.to_string(), "Cancelled.");
    // A missing file.
    assert!(
        Other
            .read_to(&path.replace("src.bin", "nope"), &to, &mut |_| {}, &stop)
            .is_err()
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// A move on one device that can't move in one step (another disk) checks each copy and
/// deletes the original without a backup; a move to another device backs the original up.
#[test]
fn only_a_move_between_devices_backs_up_the_original() {
    let root = std::env::temp_dir().join(format!("ferry-move-backup-test-{}", std::process::id()));
    let (a, b, c) = (root.join("a"), root.join("b"), root.join("c"));
    for d in [&a, &b, &c] {
        std::fs::create_dir_all(d.join("sub")).unwrap();
    }
    std::fs::write(a.join("sub/one.txt"), "one").unwrap();
    std::fs::write(b.join("two.txt"), "two").unwrap();
    let s = |p: &std::path::Path| crate::platform::app_path(p);
    let stop = std::sync::atomic::AtomicBool::new(false);
    let other = crate::Device::new(Box::new(Other));
    let mac = crate::Device::new(Box::new(crate::local::Local));
    let moving = super::Opts {
        moving: true,
        ..Default::default()
    };

    let within = [s(&a.join("sub"))];
    let r = super::run_transfer(
        &other,
        &other,
        true,
        1,
        &within,
        &s(&c),
        moving,
        &stop,
        |_| {},
    )
    .unwrap();
    assert_eq!((r.copied, r.backups.len()), (1, 0), "{:?}", r.skipped);
    assert!(!a.join("sub").exists(), "the emptied folder goes too");
    assert_eq!(
        std::fs::read_to_string(c.join("sub/one.txt")).unwrap(),
        "one"
    );

    let between = [s(&b.join("two.txt"))];
    let r = super::run_transfer(
        &other,
        &mac,
        false,
        2,
        &between,
        &s(&c),
        moving,
        &stop,
        |_| {},
    )
    .unwrap();
    assert_eq!((r.copied, r.backups.len()), (1, 1));
    assert!(!b.join("two.txt").exists());
    for bk in &r.backups {
        let _ = std::fs::remove_file(bk);
    }

    // The original stays when the copy isn't there whole.
    std::fs::write(a.join("three.txt"), "three").unwrap();
    std::fs::write(c.join("three.txt"), "thr").unwrap();
    assert!(
        other
            .remove_moved(&s(&a.join("three.txt")), &s(&c.join("three.txt")))
            .is_err()
    );
    assert!(a.join("three.txt").exists());
    let _ = std::fs::remove_dir_all(&root);
}

/// The computer's files as a server that streams: `replace_reader` writes what comes as it comes,
/// `replace_from` refuses (so a copy through a file on this computer fails), and reading fails
/// from byte `fail_at` on.
struct Streamer {
    fail_at: u64,
}

impl Transport for Streamer {
    fn kind(&self) -> &'static str {
        "test"
    }
    fn label(&self) -> String {
        "streamer".into()
    }
    fn default_dir(&self) -> String {
        "/".into()
    }
    fn quick_dirs(&self) -> Vec<(String, String)> {
        vec![]
    }
    fn listdir(&self, path: &str) -> Result<Vec<Entry>> {
        crate::local::Local.listdir(path)
    }
    fn stat(&self, path: &str) -> Result<Option<Entry>> {
        crate::local::Local.stat(path)
    }
    fn read(&self, path: &str) -> Result<(Vec<u8>, String)> {
        crate::local::Local.read(path)
    }
    fn read_range(&self, path: &str, start: u64, len: u64) -> Result<Vec<u8>> {
        if start >= self.fail_at {
            return crate::device::err("The connection dropped.");
        }
        crate::local::Local.read_range(path, start, len)
    }
    fn version(&self, path: &str) -> Result<Option<String>> {
        crate::local::Local.version(path)
    }
    fn replace(&self, path: &str, data: &[u8], exists: bool) -> Result<String> {
        crate::local::Local.replace(path, data, exists)
    }
    fn replace_reader(
        &self,
        path: &str,
        from: &mut dyn std::io::Read,
        _size: u64,
        _exists: bool,
    ) -> Result<String> {
        let native = crate::platform::native(path);
        let tmp = native.with_extension("part");
        let mut f = std::fs::File::create(&tmp).unwrap();
        if let Err(e) = std::io::copy(from, &mut f) {
            let _ = std::fs::remove_file(&tmp);
            return crate::device::err(e.to_string());
        }
        std::fs::rename(&tmp, &native).unwrap();
        Ok(crate::local::Local.version(path)?.unwrap_or_default())
    }
    fn replace_from(&self, _: &str, _: &std::path::Path, _: bool) -> Result<String> {
        crate::device::err("Went through a file on this computer.")
    }
    fn streams(&self) -> bool {
        true
    }
    fn delete(&self, path: &str, is_dir: bool) -> Result<()> {
        crate::local::Local.delete(path, is_dir)
    }
    fn make_dir(&self, path: &str) -> Result<()> {
        crate::local::Local.make_dir(path)
    }
    fn rename(&self, path: &str, new_name: &str) -> Result<()> {
        crate::local::Local.rename(path, new_name)
    }
}

#[test]
fn a_copy_between_servers_that_stream_passes_no_file_through_this_computer() {
    use std::fs;
    let root =
        std::env::temp_dir().join(format!("ferry-transfer-stream-test-{}", std::process::id()));
    let (src, dst) = (root.join("src"), root.join("dst"));
    fs::create_dir_all(&src).unwrap();
    fs::create_dir_all(&dst).unwrap();
    let big: Vec<u8> = (0..3 * super::PIECE + 777)
        .map(|i| (i % 253) as u8)
        .collect();
    fs::write(src.join("big.bin"), &big).unwrap();
    let s = |p: &std::path::Path| crate::platform::app_path(p);
    let stop = std::sync::atomic::AtomicBool::new(false);
    let a = crate::Device::new(Box::new(Streamer { fail_at: u64::MAX }));
    let b = crate::Device::new(Box::new(Streamer { fail_at: u64::MAX }));
    let opts = super::Opts {
        verify: true,
        stream: true,
        ..Default::default()
    };
    let seen = std::cell::Cell::new(0u64);
    let r = super::run_transfer(
        &a,
        &b,
        false,
        1,
        &[s(&src.join("big.bin"))],
        &s(&dst),
        opts,
        &stop,
        |p| seen.set(seen.get().max(p.bytes_done)),
    )
    .unwrap();
    assert_eq!((r.copied, r.skipped.len()), (1, 0), "{:?}", r.skipped);
    assert!(fs::read(dst.join("big.bin")).unwrap() == big);
    assert_eq!(
        seen.get(),
        big.len() as u64,
        "progress counts each byte once"
    );

    // An original that can't be read whole leaves no copy behind, and says why.
    let broken = crate::Device::new(Box::new(Streamer {
        fail_at: super::PIECE,
    }));
    fs::write(src.join("other.bin"), &big).unwrap();
    let r = super::run_transfer(
        &broken,
        &b,
        false,
        1,
        &[s(&src.join("other.bin"))],
        &s(&dst),
        opts,
        &stop,
        |_| {},
    )
    .unwrap();
    assert_eq!(r.copied, 0);
    assert!(
        r.skipped[0].1.contains("The connection dropped."),
        "{:?}",
        r.skipped
    );
    assert!(!dst.join("other.bin").exists());
    assert!(!dst.join("other.part").exists());
    fs::remove_dir_all(&root).unwrap();
}

/// A server that fetches from another of its kind itself (`direct`), or declines to as an older
/// one would; every other way to copy through this computer is refused.
struct Fetcher {
    name: &'static str,
    declines: bool,
    inner: Streamer,
}

impl Transport for Fetcher {
    fn kind(&self) -> &'static str {
        "test"
    }
    fn label(&self) -> String {
        self.name.into()
    }
    fn default_dir(&self) -> String {
        "/".into()
    }
    fn quick_dirs(&self) -> Vec<(String, String)> {
        vec![]
    }
    fn listdir(&self, path: &str) -> Result<Vec<Entry>> {
        self.inner.listdir(path)
    }
    fn stat(&self, path: &str) -> Result<Option<Entry>> {
        self.inner.stat(path)
    }
    fn read(&self, path: &str) -> Result<(Vec<u8>, String)> {
        self.inner.read(path)
    }
    fn read_range(&self, path: &str, start: u64, len: u64) -> Result<Vec<u8>> {
        self.inner.read_range(path, start, len)
    }
    fn version(&self, path: &str) -> Result<Option<String>> {
        self.inner.version(path)
    }
    fn replace(&self, _: &str, _: &[u8], _: bool) -> Result<String> {
        crate::device::err("Went through this computer.")
    }
    fn replace_reader(
        &self,
        path: &str,
        from: &mut dyn std::io::Read,
        size: u64,
        exists: bool,
    ) -> Result<String> {
        self.inner.replace_reader(path, from, size, exists)
    }
    fn replace_from(&self, _: &str, _: &std::path::Path, _: bool) -> Result<String> {
        crate::device::err("Went through a file on this computer.")
    }
    fn streams(&self) -> bool {
        true
    }
    fn reach(&self) -> Option<crate::device::Reach> {
        Some(crate::device::Reach::Fsd {
            server: self.name.into(),
            authorization: None,
            certificate: None,
        })
    }
    fn fetches(&self, from: &crate::device::Reach) -> bool {
        matches!(from, crate::device::Reach::Fsd { server, .. } if server != self.name)
    }
    fn fetch(
        &self,
        path: &str,
        _from: &crate::device::Reach,
        from_path: &str,
        _size: u64,
        _exists: bool,
    ) -> Result<Option<String>> {
        if self.declines {
            return Ok(None);
        }
        std::fs::copy(
            crate::platform::native(from_path),
            crate::platform::native(path),
        )
        .unwrap();
        crate::local::Local.version(path)
    }
    fn delete(&self, path: &str, is_dir: bool) -> Result<()> {
        self.inner.delete(path, is_dir)
    }
    fn make_dir(&self, path: &str) -> Result<()> {
        self.inner.make_dir(path)
    }
    fn rename(&self, path: &str, new_name: &str) -> Result<()> {
        self.inner.rename(path, new_name)
    }
}

#[test]
fn a_server_fetches_a_file_from_another_itself_and_backs_up_what_it_replaces() {
    use std::fs;
    let root = std::env::temp_dir().join(format!("ferry-direct-test-{}", std::process::id()));
    let (src, dst) = (root.join("src"), root.join("dst"));
    fs::create_dir_all(&src).unwrap();
    fs::create_dir_all(&dst).unwrap();
    // Small enough to be copied in memory otherwise, which `Fetcher` would refuse.
    fs::write(src.join("a.txt"), b"fetched").unwrap();
    fs::write(dst.join("a.txt"), b"old").unwrap();
    let s = |p: &std::path::Path| crate::platform::app_path(p);
    let stop = std::sync::atomic::AtomicBool::new(false);
    let fetcher = |name, declines| Fetcher {
        name,
        declines,
        inner: Streamer { fail_at: u64::MAX },
    };
    let a = crate::Device::new(Box::new(fetcher("a", false)));
    let b = crate::Device::new(Box::new(fetcher("b", false)));
    let opts = super::Opts {
        verify: true,
        replace: true,
        direct: true,
        ..Default::default()
    };
    let copy = |a: &crate::Device, b: &crate::Device, opts| {
        super::run_transfer(
            a,
            b,
            false,
            1,
            &[s(&src.join("a.txt"))],
            &s(&dst),
            opts,
            &stop,
            |_| {},
        )
        .unwrap()
    };
    let r = copy(&a, &b, opts);
    assert_eq!((r.copied, r.skipped.len()), (1, 0), "{:?}", r.skipped);
    assert_eq!(fs::read(dst.join("a.txt")).unwrap(), b"fetched");
    assert_eq!(r.backups.len(), 1, "the file it replaced is kept");
    let kept = crate::platform::native(&r.backups[0]);
    assert_eq!(fs::read(&kept).unwrap(), b"old");
    let _ = fs::remove_file(kept);

    // Without the option, the small file would go through memory: refused here.
    let r = copy(
        &a,
        &b,
        super::Opts {
            direct: false,
            ..opts
        },
    );
    assert_eq!(r.copied, 0);
    assert!(r.skipped[0].1.contains("Went through this computer."));

    // One that can't after all (an older server) gets the file the usual way: here, as it's
    // big, streamed.
    let big: Vec<u8> = (0..super::PIECE + 9).map(|i| (i % 251) as u8).collect();
    fs::write(src.join("a.txt"), &big).unwrap();
    let older = crate::Device::new(Box::new(fetcher("old", true)));
    let r = copy(
        &a,
        &older,
        super::Opts {
            stream: true,
            ..opts
        },
    );
    assert_eq!((r.copied, r.skipped.len()), (1, 0), "{:?}", r.skipped);
    assert!(fs::read(dst.join("a.txt")).unwrap() == big);
    for b in &r.backups {
        let _ = fs::remove_file(crate::platform::native(b));
    }
    fs::remove_dir_all(&root).unwrap();
}

/// Files whose names are taken where they go are listed, in folders merged too, and each is
/// replaced, kept beside the other under a free name, or left where it was, as chosen.
#[test]
fn taken_names_are_listed_and_done_as_chosen() {
    use super::{Choice, Choices};
    use std::fs;
    let root = std::env::temp_dir().join(format!("ferry-clash-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let (src, dst) = (root.join("src"), root.join("dst"));
    fs::create_dir_all(src.join("book")).unwrap();
    fs::create_dir_all(dst.join("book")).unwrap();
    fs::write(src.join("a.txt"), b"new a").unwrap();
    fs::write(src.join("b.txt"), b"new b").unwrap();
    fs::write(src.join("c.txt"), b"new c").unwrap();
    fs::write(src.join("fresh.txt"), b"fresh").unwrap();
    fs::write(src.join("book/d.txt"), b"new d").unwrap();
    for (n, t) in [("a.txt", "old a"), ("b.txt", "old b"), ("c.txt", "old c")] {
        fs::write(dst.join(n), t).unwrap();
    }
    fs::write(dst.join("book/d.txt"), b"old d").unwrap();
    let mac = crate::Device::new(Box::new(crate::local::Local));
    let s = |p: &std::path::Path| crate::platform::app_path(p);
    let stop = std::sync::atomic::AtomicBool::new(false);
    let paths: Vec<String> = ["a.txt", "b.txt", "c.txt", "fresh.txt", "book"]
        .iter()
        .map(|n| s(&src.join(n)))
        .collect();
    let found = super::clashes(&mac, &mac, true, &paths, &s(&dst), &stop).unwrap();
    let names: Vec<&str> = found.iter().map(|c| c.from.name.as_str()).collect();
    assert_eq!(names, ["a.txt", "b.txt", "c.txt", "d.txt"]);
    assert_eq!(found[0].there.size, 5);
    let mut choices = Choices::new();
    choices.insert(s(&src.join("a.txt")), Choice::Replace);
    choices.insert(s(&src.join("b.txt")), Choice::KeepBoth);
    choices.insert(s(&src.join("c.txt")), Choice::Skip);
    choices.insert(
        s(&src.join("book/d.txt")),
        Choice::Named("d copy.txt".into()),
    );
    let r = super::run_transfer_choosing(
        &mac,
        &mac,
        true,
        1,
        &paths,
        &s(&dst),
        super::Opts {
            moving: true,
            ..Default::default()
        },
        &choices,
        &stop,
        |_| {},
    )
    .unwrap();
    assert!(r.skipped.is_empty(), "{:?}", r.skipped);
    assert_eq!(r.left, 1);
    assert_eq!(fs::read(dst.join("a.txt")).unwrap(), b"new a");
    assert_eq!(r.backups.len(), 1, "the a.txt replaced is backed up");
    assert_eq!(fs::read(dst.join("b.txt")).unwrap(), b"old b");
    assert_eq!(fs::read(dst.join("b (2).txt")).unwrap(), b"new b");
    assert_eq!(fs::read(dst.join("c.txt")).unwrap(), b"old c");
    assert_eq!(
        fs::read(src.join("c.txt")).unwrap(),
        b"new c",
        "left where it was"
    );
    assert_eq!(fs::read(dst.join("book/d copy.txt")).unwrap(), b"new d");
    assert_eq!(fs::read(dst.join("fresh.txt")).unwrap(), b"fresh");
    assert!(!src.join("a.txt").exists() && !src.join("book").exists());
    assert!(r.made.contains(&s(&dst.join("b (2).txt"))));
    let _ = fs::remove_dir_all(&root);
}

/// A copy run again goes as was chosen the first time: what was done isn't done twice, and what
/// wasn't is, though the file there is as long as the one coming.
#[test]
fn a_copy_run_again_goes_as_was_chosen() {
    use super::{Choice, Choices};
    use std::fs;
    for zip in [false, true] {
        let root =
            std::env::temp_dir().join(format!("ferry-choose-again-{}-{zip}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (src, dst) = (root.join("src"), root.join("dst"));
        fs::create_dir_all(&src).unwrap();
        fs::create_dir_all(dst.join("src")).unwrap();
        let names = [
            "both1", "both2", "both3", "over1", "over2", "skip", "named", "new",
        ];
        for n in names {
            fs::write(src.join(n), format!("new {n}")).unwrap();
            if n != "new" {
                fs::write(dst.join("src").join(n), format!("old {n}")).unwrap();
            }
        }
        let s = |p: &std::path::Path| crate::platform::app_path(p);
        let from = if zip {
            fs::write(root.join("x.zip"), zipped(&src)).unwrap();
            format!("{}!/src", s(&root.join("x.zip")))
        } else {
            s(&src)
        };
        // Done before it stopped: one kept beside, one replaced and the one given a name. The
        // name the second would take is another file's.
        let there = dst.join("src");
        fs::write(there.join("both1 (2)"), "new both1").unwrap();
        fs::write(there.join("over1"), "new over1").unwrap();
        fs::write(there.join("copy"), "new named").unwrap();
        fs::write(there.join("both2 (2)"), "old_both2").unwrap();
        let mut choices = Choices::new();
        for (n, c) in [
            ("both1", Choice::KeepBoth),
            ("both2", Choice::KeepBoth),
            ("both3", Choice::KeepBoth),
            ("over1", Choice::Replace),
            ("over2", Choice::Replace),
            ("skip", Choice::Skip),
            ("named", Choice::Named("copy".into())),
        ] {
            choices.insert(format!("{from}/{n}"), c);
        }
        let dev = crate::Device::new(Box::new(crate::local::Local));
        let again = |stopped: bool| {
            let opts = super::Opts {
                resume: true,
                ..Default::default()
            };
            let stop = std::sync::atomic::AtomicBool::new(stopped);
            let (paths, to) = ([from.clone()], s(&dst));
            super::run_transfer_choosing(
                &dev,
                &dev,
                true,
                1,
                &paths,
                &to,
                opts,
                &choices,
                &stop,
                |_| {},
            )
            .unwrap()
        };
        let before = contents(&there);
        assert!(again(true).cancelled);
        assert_eq!(contents(&there), before);
        let mut want = before;
        for (n, d) in [
            ("both2 (3)", "new both2"),
            ("both3 (2)", "new both3"),
            ("over2", "new over2"),
            ("new", "new new"),
        ] {
            want.insert(n.into(), d.into());
        }
        let r = again(false);
        assert!(r.skipped.is_empty(), "{:?}", r.skipped);
        assert_eq!((r.copied, r.already, r.left), (4, 3, 1), "in a ZIP: {zip}");
        assert_eq!(r.backups.len(), 1);
        assert_eq!(contents(&there), want);
        // Once more: nothing is left to do.
        let r = again(false);
        assert_eq!((r.copied, r.already, r.left), (0, 7, 1), "in a ZIP: {zip}");
        assert_eq!(contents(&there), want);
        fs::remove_dir_all(&root).unwrap();
    }
}

/// A big file to replace, as long as the one there, is told from it by its last bytes.
#[test]
fn a_big_file_run_again_replaces_what_was_chosen() {
    use super::{Choice, Choices};
    use std::fs;
    for zip in [false, true] {
        let root =
            std::env::temp_dir().join(format!("ferry-big-again-{}-{zip}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (src, dst) = (root.join("src"), root.join("dst"));
        fs::create_dir_all(&src).unwrap();
        fs::create_dir_all(dst.join("src")).unwrap();
        let new: Vec<u8> = (0..9u32 << 20).map(|i| (i % 251) as u8).collect();
        let mut old = new.clone();
        *old.last_mut().unwrap() ^= 1;
        for (n, there) in [("done", &new), ("not", &old)] {
            fs::write(src.join(n), &new).unwrap();
            fs::write(dst.join("src").join(n), there).unwrap();
        }
        let s = |p: &std::path::Path| crate::platform::app_path(p);
        let from = if zip {
            fs::write(root.join("x.zip"), zipped(&src)).unwrap();
            format!("{}!/src", s(&root.join("x.zip")))
        } else {
            s(&src)
        };
        let choices: Choices = ["done", "not"]
            .map(|n| (format!("{from}/{n}"), Choice::Replace))
            .into();
        let dev = crate::Device::new(Box::new(crate::local::Local));
        let opts = super::Opts {
            resume: true,
            ..Default::default()
        };
        let stop = std::sync::atomic::AtomicBool::new(false);
        let r = super::run_transfer_choosing(
            &dev,
            &dev,
            true,
            1,
            &[from],
            &s(&dst),
            opts,
            &choices,
            &stop,
            |_| {},
        )
        .unwrap();
        assert_eq!(
            (r.copied, r.already),
            (1, 1),
            "in a ZIP: {zip}, {:?}",
            r.skipped
        );
        assert_eq!(r.backups.len(), 1);
        assert!(fs::read(dst.join("src/not")).unwrap() == new);
        fs::remove_dir_all(&root).unwrap();
    }
}

/// Into a ZIP, which is written once at the end, a file to replace is replaced when it's run
/// again, though the one there is as long.
#[test]
fn a_copy_into_a_zip_run_again_replaces_what_was_chosen() {
    use super::{Choice, Choices};
    let root = std::env::temp_dir().join(format!("ferry-choose-zip-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("a.txt"), "new a").unwrap();
    let old = ferry_zip::write([("a.txt", &b"old a"[..], true)]).unwrap();
    std::fs::write(root.join("x.zip"), old).unwrap();
    let from = crate::platform::app_path(&root.join("a.txt"));
    let to = format!("{}!/", crate::platform::app_path(&root.join("x.zip")));
    let choices = Choices::from([(from.clone(), Choice::Replace)]);
    let dev = crate::Device::new(Box::new(crate::local::Local));
    let opts = super::Opts {
        resume: true,
        ..Default::default()
    };
    let stop = std::sync::atomic::AtomicBool::new(false);
    let r = super::run_transfer_choosing(
        &dev,
        &dev,
        true,
        1,
        &[from],
        &to,
        opts,
        &choices,
        &stop,
        |_| {},
    )
    .unwrap();
    assert_eq!((r.copied, r.already), (1, 0), "{:?}", r.skipped);
    let at = to.replace("!/", "!/a.txt");
    assert_eq!(dev.read(&at).unwrap().0, b"new a");
    std::fs::remove_dir_all(&root).unwrap();
}

/// The computer's files, on a disk that goes wrong: writes named in `refuses` fail, and a file
/// written to a path holding `garbles` reads back changed.
#[derive(Default)]
struct Faulty {
    refuses: &'static str,
    garbles: &'static str,
}

impl Transport for Faulty {
    fn kind(&self) -> &'static str {
        "test"
    }
    fn label(&self) -> String {
        "test".into()
    }
    fn default_dir(&self) -> String {
        "/".into()
    }
    fn quick_dirs(&self) -> Vec<(String, String)> {
        vec![]
    }
    fn reads_alone(&self) -> bool {
        true
    }
    fn writes_together(&self) -> bool {
        true
    }
    fn listdir(&self, path: &str) -> Result<Vec<Entry>> {
        crate::local::Local.listdir(path)
    }
    fn stat(&self, path: &str) -> Result<Option<Entry>> {
        crate::local::Local.stat(path)
    }
    fn read(&self, path: &str) -> Result<(Vec<u8>, String)> {
        let (mut data, v) = crate::local::Local.read(path)?;
        if !self.garbles.is_empty() && path.contains(self.garbles) {
            data.push(b'?');
        }
        Ok((data, v))
    }
    fn read_range(&self, path: &str, start: u64, len: u64) -> Result<Vec<u8>> {
        crate::local::Local.read_range(path, start, len)
    }
    fn version(&self, path: &str) -> Result<Option<String>> {
        crate::local::Local.version(path)
    }
    fn replace(&self, path: &str, data: &[u8], exists: bool) -> Result<String> {
        if !self.refuses.is_empty() && path.contains(self.refuses) {
            return Err(crate::device::DevError::Msg("The disk is full.".into()));
        }
        crate::local::Local.replace(path, data, exists)
    }
    fn delete(&self, path: &str, is_dir: bool) -> Result<()> {
        crate::local::Local.delete(path, is_dir)
    }
    fn make_dir(&self, path: &str) -> Result<()> {
        crate::local::Local.make_dir(path)
    }
    fn rename(&self, path: &str, new_name: &str) -> Result<()> {
        crate::local::Local.rename(path, new_name)
    }
}

/// A folder of 6 folders of 20 small files (`src/d0/f00.txt`), and one bigger than `PIECE`.
fn many(name: &str) -> (std::path::PathBuf, String, String) {
    use std::fs;
    let root = std::env::temp_dir().join(format!("ferry-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("dst")).unwrap();
    for d in 0..6 {
        let dir = root.join(format!("src/d{d}"));
        fs::create_dir_all(&dir).unwrap();
        for f in 0..20 {
            fs::write(dir.join(format!("f{f:02}.txt")), format!("{d}-{f}")).unwrap();
        }
    }
    fs::write(root.join("src/big.bin"), vec![7; super::PIECE as usize + 5]).unwrap();
    let s = |p: std::path::PathBuf| crate::platform::app_path(&p);
    let (src, dst) = (s(root.join("src")), s(root.join("dst")));
    (root, src, dst)
}

/// Every file under `dir`, by relative path ("d2/f07.txt"), with its contents.
fn contents(dir: &std::path::Path) -> std::collections::BTreeMap<String, Vec<u8>> {
    let mut out = std::collections::BTreeMap::new();
    let mut dirs = vec![dir.to_path_buf()];
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                dirs.push(p);
            } else {
                let rel = p.strip_prefix(dir).unwrap().to_string_lossy();
                let rel = rel.replace(std::path::MAIN_SEPARATOR, "/");
                out.insert(rel, std::fs::read(&p).unwrap());
            }
        }
    }
    out
}

/// Copies `src` into `dst` on `dev`, which is told of each `Progress` with `stop`.
fn go(
    dev: &crate::Device,
    src: &str,
    dst: &str,
    opts: super::Opts,
    emit: impl Fn(super::Progress, &std::sync::atomic::AtomicBool),
) -> super::TransferReport {
    let stop = std::sync::atomic::AtomicBool::new(false);
    let paths = [src.to_string()];
    let emit = |p| emit(p, &stop);
    super::run_transfer(dev, dev, true, 1, &paths, dst, opts, &stop, emit).unwrap()
}

fn at_once(n: usize) -> super::Opts {
    super::Opts {
        at_once: Some(n),
        ..Default::default()
    }
}

#[test]
fn several_at_once_do_as_one_at_a_time_does() {
    use std::fs;
    for n in [1, 4] {
        let (root, src, dst) = many(&format!("at-once-{n}"));
        let dev = crate::Device::new(Box::new(crate::local::Local));
        let want = contents(&root.join("src"));
        let made = root.join("dst/src");

        // Some are there already, and a file is where a folder should go.
        fs::create_dir_all(made.join("d1")).unwrap();
        fs::write(made.join("d1/f03.txt"), "another").unwrap();
        fs::write(made.join("d1/f11.txt"), "another").unwrap();
        fs::write(made.join("d4"), "a file").unwrap();
        let last = std::cell::RefCell::new(None);
        let r = go(&dev, &src, &dst, at_once(n), |p, _| {
            *last.borrow_mut() = Some(p)
        });
        let names: Vec<_> = r.skipped.iter().map(|(n, _)| n.as_str()).collect();
        let mut sorted = names.clone();
        sorted.sort();
        assert_eq!(sorted, ["d4", "f03.txt", "f11.txt"], "{n}");
        let place = |x| names.iter().position(|n| *n == x).unwrap();
        assert!(place("f03.txt") < place("f11.txt"), "in the items' order");
        assert_eq!(r.copied, 6 * 20 + 1 - 20 - 2);
        assert_eq!(fs::read(made.join("d1/f03.txt")).unwrap(), b"another");
        let p = last.into_inner().unwrap();
        assert_eq!(p.files_done, 101, "all but what's in d4");
        fs::remove_file(made.join("d4")).unwrap();

        // Resuming copies what's missing, and leaves the different ones.
        let resume = super::Opts {
            resume: true,
            ..at_once(n)
        };
        let r = go(&dev, &src, &dst, resume, |_, _| {});
        assert_eq!((r.copied, r.already, r.skipped.len()), (20, 99, 2), "{n}");

        // Replacing backs up each one, and everything is then as in the original.
        let replace = super::Opts {
            replace: true,
            verify: true,
            ..at_once(n)
        };
        let r = go(&dev, &src, &dst, replace, |_, _| {});
        assert_eq!((r.copied, r.skipped.len()), (121, 0), "{n}");
        assert_eq!(r.backups.len(), 121);
        for b in &r.backups {
            let b = std::path::Path::new(b);
            assert!(b.is_file(), "{}", b.display());
            let _ = fs::remove_file(b);
        }
        assert_eq!(contents(&made), want, "{n}: and nothing left over");
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn stop_ends_several_at_once() {
    let (root, src, dst) = many("at-once-stop");
    let dev = crate::Device::new(Box::new(crate::local::Local));
    let opts = super::Opts {
        moving: true,
        ..at_once(4)
    };
    // `Faulty` can't move in one step, so each file is copied and its original removed.
    let faulty = crate::Device::new(Box::new(Faulty::default()));
    let r = go(&faulty, &src, &dst, opts, |p, stop| {
        if p.files_done >= 10 {
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    });
    assert!(r.cancelled);
    let (left, there) = (contents(&root.join("src")), contents(&root.join("dst/src")));
    assert_eq!(r.copied as usize, there.len(), "none half done");
    assert!(there.len() >= 10 && there.len() < 121, "{}", there.len());
    assert_eq!(left.len() + there.len(), 121, "each in one place");
    assert!(left.keys().all(|k| !there.contains_key(k)));
    // Copying again finishes it.
    let resume = super::Opts {
        resume: true,
        ..at_once(4)
    };
    go(&dev, &src, &dst, resume, |_, _| {});
    assert_eq!(contents(&root.join("dst/src")).len(), 121);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn what_fails_among_several_keeps_its_original() {
    for (faulty, why) in [
        (
            Faulty {
                refuses: "/dst/src/d2/f1",
                ..Default::default()
            },
            "The disk is full.",
        ),
        (
            Faulty {
                garbles: "/dst/src/d2/f1",
                ..Default::default()
            },
            "The copy didn't match the original",
        ),
    ] {
        let (root, src, dst) = many("at-once-fails");
        let want = contents(&root.join("src"));
        let dev = crate::Device::new(Box::new(faulty));
        let opts = super::Opts {
            moving: true,
            ..at_once(4)
        };
        let r = go(&dev, &src, &dst, opts, |_, _| {});
        assert_eq!((r.copied, r.skipped.len()), (111, 10), "{why}");
        assert!(r.skipped.iter().all(|(_, w)| w.starts_with(why)));
        let left = contents(&root.join("src"));
        assert_eq!(left.len(), 10);
        assert!(left.iter().all(|(k, v)| want[k] == *v), "{why}");
        // Nothing that failed looks like a finished copy, and only its folder stays.
        let there = contents(&root.join("dst/src"));
        assert!(there.keys().all(|k| !left.contains_key(k)));
        assert_eq!(there.len(), 111);
        assert!(!root.join("src/d3").exists() && root.join("src/d2").exists());
        for b in r.backups {
            let _ = std::fs::remove_file(b);
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}

/// `FERRY_TEST_SMALL_DISK`: a folder on a scratch disk of a few MB, which this fills up.
#[test]
#[ignore]
fn a_disk_that_fills_up_leaves_no_half_files() {
    use std::fs;
    let disk = std::path::PathBuf::from(std::env::var("FERRY_TEST_SMALL_DISK").unwrap());
    let (root, src, _) = many("at-once-full");
    let want = contents(&root.join("src"));
    let dst = disk.join("dst");
    fs::create_dir_all(&dst).unwrap();
    // Folders and a few dozen files still fit.
    let fill = disk.join("fill");
    let mut size = 64 << 20;
    let mut n = 0;
    let _ = fs::create_dir(&fill);
    while size >= 4096 {
        if fs::write(fill.join(n.to_string()), vec![1u8; size]).is_err() {
            let _ = fs::remove_file(fill.join(n.to_string()));
            size /= 2;
        }
        n += 1;
    }
    let mut left: Vec<_> = fs::read_dir(&fill)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    left.sort_by_key(|p| fs::metadata(p).unwrap().len());
    let mut freed = 0;
    for p in left {
        if freed >= 200 << 10 {
            break;
        }
        freed += fs::metadata(&p).unwrap().len();
        fs::remove_file(p).unwrap();
    }
    let dev = crate::Device::new(Box::new(crate::local::Local));
    let to = crate::platform::app_path(&dst);
    let r = go(&dev, &src, &to, at_once(4), |_, _| {});
    let mut there = contents(&dst.join("src"));
    there.retain(|k, _| !k.contains("._"));
    println!("freed {freed}, copied {}, {:?}", r.copied, r.skipped.last());
    assert!(!r.skipped.is_empty(), "it filled up");
    assert_eq!(there.len(), r.copied as usize);
    assert!(there.iter().all(|(k, v)| want[k] == *v), "each is whole");
    assert_eq!(contents(&root.join("src")), want);
    fs::remove_dir_all(root).unwrap();
}

/// Unpacks `x.zip!/src` made of `files` with several at once, and gives what came of it.
fn unzip_many(
    name: &str,
    zip: impl FnOnce(&std::path::Path) -> Vec<u8>,
    emit: impl Fn(super::Progress, &std::sync::atomic::AtomicBool),
) -> (std::path::PathBuf, super::TransferReport) {
    let (root, _, dst) = many(name);
    let at = root.join("x.zip");
    std::fs::write(&at, zip(&root.join("src"))).unwrap();
    let from = format!("{}!/src", crate::platform::app_path(&at));
    let dev = crate::Device::new(Box::new(crate::local::Local));
    let r = go(&dev, &from, &dst, at_once(4), emit);
    (root, r)
}

/// `dir`'s files zipped under `src/`, deflated.
fn zipped(dir: &std::path::Path) -> Vec<u8> {
    let files = contents(dir);
    let files = files
        .iter()
        .map(|(n, d)| (format!("src/{n}"), &d[..], true))
        .collect::<Vec<_>>();
    ferry_zip::write(files.iter().map(|(n, d, z)| (n.as_str(), *d, *z))).unwrap()
}

#[test]
fn a_zips_files_are_unpacked_side_by_side() {
    let (root, r) = unzip_many("unzip-many", zipped, |_, _| {});
    assert_eq!((r.copied, r.skipped.len()), (121, 0));
    assert_eq!(contents(&root.join("dst/src")), contents(&root.join("src")));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_damaged_file_among_a_zips_is_the_only_one_left_out() {
    let damage = |dir: &std::path::Path| {
        let mut zip = zipped(dir);
        // The checksum in the directory of `d2/f07.txt`: 30 bytes before its name there.
        let name = b"src/d2/f07.txt";
        let at = zip.windows(name.len()).rposition(|w| w == name).unwrap();
        zip[at - 30] ^= 1;
        zip
    };
    let (root, r) = unzip_many("unzip-damaged", damage, |_, _| {});
    assert_eq!(r.copied, 120);
    assert_eq!(r.skipped.len(), 1);
    assert_eq!(r.skipped[0].0, "f07.txt");
    assert!(r.skipped[0].1.contains("checksum"), "{}", r.skipped[0].1);
    assert!(!root.join("dst/src/d2/f07.txt").exists());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn stop_ends_unpacking_a_zip_with_no_half_files() {
    let stop_soon = |p: super::Progress, stop: &std::sync::atomic::AtomicBool| {
        if p.files_done >= 10 {
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    };
    let (root, r) = unzip_many("unzip-stop", zipped, stop_soon);
    assert!(r.cancelled);
    let (all, there) = (contents(&root.join("src")), contents(&root.join("dst/src")));
    assert_eq!(r.copied as usize, there.len());
    assert!(there.len() < 121);
    assert!(there.iter().all(|(n, d)| all[n] == *d), "each whole");
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn resuming_mends_what_a_crash_cut_short_and_no_other_file() {
    let (root, r) = unzip_many("unzip-crash", zipped, |_, _| {});
    assert_eq!(r.copied, 121);
    let (src, dst) = (root.join("src"), root.join("dst/src"));
    let want = contents(&src);
    let whole = |n: &str| want[n].clone();
    let cut = whole("d2/f07.txt");
    std::fs::write(dst.join("d2/f07.txt"), &cut[..cut.len() / 2]).unwrap();
    std::fs::write(dst.join("d2/f08.txt"), vec![0; whole("d2/f08.txt").len()]).unwrap();
    std::fs::write(dst.join("d2/f09.txt"), "").unwrap();
    // Not the copy's: one as long, one shorter and one longer.
    let mine = [
        ("d3/f07.txt", vec![b'#'; whole("d3/f07.txt").len()]),
        ("d3/f08.txt", b"#".to_vec()),
        ("d3/f09.txt", [whole("d3/f09.txt"), b"#".to_vec()].concat()),
    ];
    for (n, d) in &mine {
        std::fs::write(dst.join(n), d).unwrap();
    }
    let from = format!("{}!/src", crate::platform::app_path(&root.join("x.zip")));
    let to = crate::platform::app_path(&root.join("dst"));
    let dev = crate::Device::new(Box::new(crate::local::Local));
    let opts = super::Opts {
        resume: true,
        ..at_once(4)
    };
    let r = go(&dev, &from, &to, opts, |_, _| {});
    assert_eq!((r.copied, r.already), (3, 115), "{:?}", r.skipped);
    assert_eq!(r.backups.len(), 3);
    let left: Vec<_> = r.skipped.iter().map(|s| s.0.as_str()).collect();
    assert_eq!(left, ["f07.txt", "f08.txt", "f09.txt"]);
    assert!(r.skipped.iter().all(|s| s.1.contains("already there")));
    let mut want = want;
    want.extend(mine.map(|(n, d)| (n.to_string(), d)));
    assert_eq!(contents(&dst), want);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_copy_cut_short_is_told_from_another_file() {
    use super::There;
    let whole: Vec<u8> = (0..20_000u32).map(|i| (i % 251) as u8 + 1).collect();
    let mut hole = whole.clone();
    hole[4096..8192].fill(0);
    let mut changed = whole.clone();
    changed[5000] = 0;
    assert_eq!(There::of(&whole, &whole), There::Whole);
    assert_eq!(There::of(&whole[..9000], &whole), There::Cut);
    assert_eq!(There::of(&hole, &whole), There::Cut);
    assert_eq!(There::of(&changed, &whole), There::Other);
    assert_eq!(
        There::of(&[&whole[..], &[0]].concat(), &whole),
        There::Other
    );
}

/// `x.zip` with three files of 9 to 11 MB and a small one under `src/`, unpacked as the app does
/// it: how many at once is left to it. `spoil` changes the ZIP first.
fn unzip_big(
    name: &str,
    opts: super::Opts,
    spoil: impl FnOnce(&mut Vec<u8>),
    emit: impl Fn(super::Progress, &std::sync::atomic::AtomicBool),
) -> (std::path::PathBuf, super::TransferReport) {
    let root = std::env::temp_dir().join(format!("ferry-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("dst")).unwrap();
    let files: Vec<(String, Vec<u8>)> = big_files();
    let mut zip = ferry_zip::write(files.iter().map(|(n, d)| (n.as_str(), &d[..], true))).unwrap();
    spoil(&mut zip);
    std::fs::write(root.join("x.zip"), zip).unwrap();
    let from = format!("{}!/src", crate::platform::app_path(&root.join("x.zip")));
    let dst = crate::platform::app_path(&root.join("dst"));
    let dev = crate::Device::new(Box::new(crate::local::Local));
    let r = go(&dev, &from, &dst, opts, emit);
    (root, r)
}

fn big_files() -> Vec<(String, Vec<u8>)> {
    let data = |seed: u32, size: usize| -> Vec<u8> {
        let words = (0..size as u32 / 4).map(|i| i.wrapping_mul(seed) >> 9);
        words.flat_map(u32::to_le_bytes).collect()
    };
    let sizes = [("a", 9 << 20), ("b", 10 << 20), ("c", 11 << 20), ("d", 100)];
    let named = |(n, size): (&str, usize)| (format!("src/{n}.bin"), data(size as u32 | 1, size));
    sizes.map(named).into()
}

#[test]
fn a_zips_big_files_are_unpacked_straight_to_their_place() {
    let want: std::collections::BTreeMap<_, _> = big_files()
        .into_iter()
        .map(|(n, d)| (n.trim_start_matches("src/").to_string(), d))
        .collect();
    let all: u64 = want.values().map(|d| d.len() as u64).sum();
    for verify in [false, true] {
        let opts = super::Opts {
            verify,
            ..Default::default()
        };
        let far = std::cell::Cell::new(0);
        let tell = |p: super::Progress, _: &_| far.set(p.bytes_done);
        let (root, r) = unzip_big("unzip-big", opts, |_| {}, tell);
        assert_eq!((r.copied, &r.skipped[..]), (4, &[][..]));
        assert_eq!(far.get(), all, "each byte is counted once");
        assert!(contents(&root.join("dst/src")) == want);
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn a_damaged_big_file_in_a_zip_leaves_nothing_behind() {
    let spoil = |zip: &mut Vec<u8>| {
        let name = b"src/b.bin";
        let at = zip.windows(name.len()).rposition(|w| w == name).unwrap();
        zip[at - 30] ^= 1;
    };
    let (root, r) = unzip_big("unzip-big-damaged", Default::default(), spoil, |_, _| {});
    assert_eq!(r.copied, 3);
    assert_eq!(r.skipped.len(), 1);
    assert_eq!(r.skipped[0].0, "b.bin");
    assert!(r.skipped[0].1.contains("checksum"), "{}", r.skipped[0].1);
    let there: Vec<String> = contents(&root.join("dst/src")).into_keys().collect();
    assert_eq!(there, ["a.bin", "c.bin", "d.bin"]);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn stop_ends_unpacking_a_zips_big_files_part_way() {
    let stop_soon = |p: super::Progress, stop: &std::sync::atomic::AtomicBool| {
        if p.bytes_done > 3 << 20 {
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    };
    let (root, r) = unzip_big("unzip-big-stop", Default::default(), |_| {}, stop_soon);
    assert!(r.cancelled);
    let want = big_files();
    let there = contents(&root.join("dst/src"));
    assert_eq!(there.len(), r.copied as usize);
    let whole = |(n, d): (&String, &Vec<u8>)| want.iter().any(|(w, e)| w[4..] == **n && e == d);
    assert!(there.iter().all(whole), "nothing half made is left");
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn files_out_of_a_zip_never_go_over_one_there() {
    use crate::device::DevError;
    let (root, _, dst) = many("unzip-there");
    let dev = crate::Device::new(Box::new(crate::local::Local));
    let (at, to) = (root.join("dst/x"), format!("{dst}/x"));
    std::fs::write(&at, b"mine").unwrap();
    let is_there = |e| matches!(e, DevError::Conflict(_));
    assert!(is_there(dev.write_copy(&to, b"new").err().unwrap()));
    assert_eq!(std::fs::read(&at).unwrap(), b"mine");
    let made = root.join("made");
    std::fs::write(&made, b"new").unwrap();
    assert!(is_there(dev.write_made(&to, &made).err().unwrap()));
    assert_eq!(std::fs::read(&at).unwrap(), b"mine");
    std::fs::remove_file(&at).unwrap();
    dev.write_made(&to, &made).unwrap();
    assert_eq!(std::fs::read(&at).unwrap(), b"new");
    let w = dev.write_copy(&format!("{dst}/y"), b"new").unwrap();
    assert_eq!(dev.version(&format!("{dst}/y")).unwrap(), Some(w.version));
    // A folder that isn't there is told as any write tells it.
    let e = dev
        .write_copy(&format!("{dst}/no/y"), b"new")
        .err()
        .unwrap();
    assert!(e.to_string().starts_with("Folder doesn't exist"), "{e}");
    std::fs::remove_dir_all(root).unwrap();
}

/// A folder with `a.tar.gz` in it of these files, and one to copy to.
#[cfg(feature = "archive")]
fn gzipped(name: &str, files: &[(&str, &[u8])]) -> (std::path::PathBuf, String, String) {
    use std::io::Write;
    let root = std::env::temp_dir().join(format!("ferry-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("dst")).unwrap();
    let f = std::fs::File::create(root.join("a.tar.gz")).unwrap();
    let mut gz = flate2::write::GzEncoder::new(f, flate2::Compression::fast());
    let tar = crate::preview::archive::packed::tests::tar_of(files);
    gz.write_all(&tar).unwrap();
    gz.finish().unwrap();
    let s = |p: std::path::PathBuf| crate::platform::app_path(&p);
    let (archive, dst) = (s(root.join("a.tar.gz")), s(root.join("dst")));
    (root, archive, dst)
}

/// 60 small files and one bigger than is kept in memory.
#[cfg(feature = "archive")]
fn sixty() -> Vec<(String, Vec<u8>)> {
    let mut files: Vec<(String, Vec<u8>)> = (0..60)
        .map(|n| (format!("t/d{}/f{n:02}.txt", n % 4), vec![n as u8; n * 100]))
        .collect();
    let big = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
    files.insert(30, ("t/big.bin".into(), big));
    files
}

#[cfg(feature = "archive")]
fn by_ref(files: &[(String, Vec<u8>)]) -> Vec<(&str, &[u8])> {
    files
        .iter()
        .map(|(n, d)| (n.as_str(), d.as_slice()))
        .collect()
}

#[cfg(feature = "archive")]
#[test]
fn a_compressed_archives_files_come_out_in_one_go() {
    let files = sixty();
    for n in [1, 4] {
        let (root, archive, dst) = gzipped(&format!("one-go-{n}"), &by_ref(&files));
        let dev = crate::Device::new(Box::new(crate::local::Local));
        // One is there already, and is kept.
        std::fs::create_dir_all(root.join("dst/t/d1")).unwrap();
        std::fs::write(root.join("dst/t/d1/f01.txt"), "mine").unwrap();
        let last = std::cell::RefCell::new(None);
        let from = format!("{archive}!/t");
        let r = go(&dev, &from, &dst, at_once(n), |p, _| {
            *last.borrow_mut() = Some(p)
        });
        assert_eq!(r.skipped.len(), 1, "{:?}", r.skipped);
        assert!(!r.cancelled);
        let mut want: std::collections::BTreeMap<String, Vec<u8>> = files
            .iter()
            .map(|(n, d)| (std::path::PathBuf::from(n), d.clone()))
            .map(|(n, d)| (n.to_string_lossy().into_owned(), d))
            .collect();
        let kept = std::path::Path::new("t").join("d1").join("f01.txt");
        want.insert(kept.to_string_lossy().into_owned(), b"mine".to_vec());
        let got = contents(&root.join("dst"));
        let got: std::collections::BTreeMap<_, _> = got
            .into_iter()
            .map(|(n, d)| (n.replace('\\', "/"), d))
            .collect();
        assert!(got == want, "at once: {n}");
        let last = last.into_inner().unwrap();
        assert_eq!(last.bytes_done, last.bytes_total);

        // Again, resuming: all are there but the one that differs.
        let r = go(
            &dev,
            &from,
            &dst,
            super::Opts {
                resume: true,
                ..at_once(n)
            },
            |_, _| {},
        );
        assert_eq!(r.skipped.len(), 1, "{:?}", r.skipped);
        std::fs::remove_dir_all(&root).unwrap();
    }
}

#[cfg(feature = "archive")]
#[test]
fn copying_out_in_one_go_stops_when_asked() {
    use std::sync::atomic::Ordering;
    let files = sixty();
    let (root, archive, dst) = gzipped("one-go-stop", &by_ref(&files));
    let dev = crate::Device::new(Box::new(crate::local::Local));
    let r = go(
        &dev,
        &format!("{archive}!/t"),
        &dst,
        at_once(4),
        |p, stop| {
            if p.bytes_done > 0 {
                stop.store(true, Ordering::Relaxed);
            }
        },
    );
    assert!(r.cancelled);
    // What's there is whole.
    for (name, data) in contents(&root.join("dst")) {
        let name = name.replace('\\', "/");
        let want = &files.iter().find(|f| f.0 == name).unwrap().1;
        assert!(data == *want, "{name}");
    }
    std::fs::remove_dir_all(&root).unwrap();
}

#[cfg(feature = "archive")]
#[test]
fn a_damaged_archive_gives_what_came_before_the_damage() {
    // Bytes that don't compress, so that cutting the archive cuts among them.
    let mut x = 1u32;
    let mut noise = |n: usize| -> Vec<u8> {
        let mut next = || {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (x >> 24) as u8
        };
        (0..n).map(|_| next()).collect()
    };
    let files: Vec<(String, Vec<u8>)> = (0..10)
        .map(|n| (format!("t/f{n}.bin"), noise(100_000)))
        .collect();
    let (root, archive, dst) = gzipped("one-go-cut", &by_ref(&files));
    let dev = crate::Device::new(Box::new(crate::local::Local));
    // Its folder as it was listed whole, and then the archive cut in its middle.
    let mut items = vec![];
    super::walk(&dev, &format!("{archive}!/t"), &dst, &mut items).unwrap();
    let p = root.join("a.tar.gz");
    let whole = std::fs::read(&p).unwrap();
    std::fs::write(&p, &whole[..whole.len() / 2]).unwrap();
    let stop = std::sync::atomic::AtomicBool::new(false);
    let report = super::TransferReport::default();
    let r = super::run_items(&dev, &dev, 1, &items, at_once(4), &stop, |_| {}, report);
    if let Ok(r) = r {
        assert!(!r.skipped.is_empty());
        assert!(r.skipped.len() < 10, "{:?}", r.skipped);
    }
    for (name, data) in contents(&root.join("dst")) {
        let name = name.replace('\\', "/");
        let want = &files.iter().find(|f| f.0 == name).unwrap().1;
        assert!(data == *want, "{name}");
    }
    std::fs::remove_dir_all(&root).unwrap();
}

#[cfg(feature = "archive")]
#[test]
fn a_name_twice_in_an_archive_comes_out_as_its_folder_shows_it() {
    let files: [(&str, &[u8]); 3] = [
        ("t/a.txt", b"first"),
        ("t/b.txt", b"b"),
        ("t/a.txt", b"2nd"),
    ];
    let (root, archive, dst) = gzipped("one-go-twice", &files);
    let dev = crate::Device::new(Box::new(crate::local::Local));
    let from = format!("{archive}!/t");
    let shown = dev.read(&format!("{from}/a.txt"));
    go(&dev, &from, &dst, at_once(4), |_, _| {});
    let got = std::fs::read(root.join("dst/t/a.txt")).unwrap();
    assert_eq!(got, shown.unwrap().0);
    std::fs::remove_dir_all(&root).unwrap();
}

/// Folders listed ahead give the same list, in the same order, as one at a time, and a link to a
/// folder above doesn't lead round.
#[cfg(unix)]
#[test]
fn folders_listed_ahead_are_as_listed_one_at_a_time() {
    fn plainly(dev: &crate::Device, dir: &str, out: &mut Vec<String>) {
        let mut kids = dev.listdir(dir).unwrap();
        kids.sort_by(|a, b| a.name.cmp(&b.name));
        for k in kids {
            out.push(k.path.clone());
            if k.dir {
                plainly(dev, &k.path, out);
            }
        }
    }
    let (root, src, dst) = many("ahead");
    std::fs::create_dir_all(root.join("src/d2/x/y/z")).unwrap();
    std::fs::write(root.join("src/d2/x/y/z/deep.txt"), "deep").unwrap();
    std::fs::create_dir_all(root.join("other/in")).unwrap();
    std::os::unix::fs::symlink(root.join("other"), root.join("src/d3/link")).unwrap();
    let dev = crate::Device::new(Box::new(crate::local::Local));
    let mut want = vec![src.clone()];
    plainly(&dev, &src, &mut want);
    let mut got = vec![];
    super::walk(&dev, &src, &dst, &mut got).unwrap();
    let got: Vec<String> = got.into_iter().map(|i| i.from).collect();
    assert_eq!(got, want);
    // Nothing listed ahead goes through a link.
    std::os::unix::fs::symlink(root.join("src"), root.join("src/d3/round")).unwrap();
    super::ahead::Ahead::under(&dev, &src);
    std::fs::remove_dir_all(&root).unwrap();
}
