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
                .starts_with(&format!("ferry-files-copy-{}-", std::process::id()))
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
