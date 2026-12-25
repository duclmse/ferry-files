//! What a save, a copy and a move keep of a file besides its contents.
#![cfg(unix)]

use super::Local;
use crate::device::Device;
use crate::platform::app_path;
use crate::transfer::{Opts, TransferReport, run_transfer};
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, SystemTime};

const TAG: &str = if cfg!(target_os = "macos") {
    "com.apple.metadata:_kMDItemUserTags"
} else {
    "user.ferry.test"
};

fn dev() -> Device {
    Device::new(Box::new(Local))
}

fn mode(p: &Path) -> u32 {
    fs::metadata(p).unwrap().mode() & 0o7777
}

fn chmod(p: &Path, mode: u32) {
    fs::set_permissions(p, fs::Permissions::from_mode(mode)).unwrap();
}

/// Tagged, if this disk takes tags (a Linux temp folder may not).
fn tag(p: &Path) -> bool {
    xattr::set(p, TAG, b"red").is_ok()
}

fn tagged(p: &Path) -> bool {
    xattr::get(p, TAG).ok().flatten().as_deref() == Some(b"red")
}

fn file(p: &Path, data: &[u8], m: u32) -> bool {
    fs::write(p, data).unwrap();
    let tags = tag(p);
    chmod(p, m);
    tags
}

fn date(p: &Path) -> SystemTime {
    fs::metadata(p).unwrap().modified().unwrap()
}

fn go(from: &Path, to: &Path, opts: Opts) -> TransferReport {
    let d = dev();
    let stop = AtomicBool::new(false);
    let (from, to) = (app_path(from), app_path(to));
    run_transfer(&d, &d, true, 1, &[from], &to, opts, &stop, |_| {}).unwrap()
}

fn replacing() -> Opts {
    Opts {
        replace: true,
        ..Opts::default()
    }
}

#[test]
fn a_save_keeps_permissions_and_tags() {
    let d = tempfile::tempdir().unwrap();
    let new = d.path().join("new");
    file(&new, b"from a file", 0o644);
    for m in [0o600, 0o755, 0o444, 0o640] {
        let f = d.path().join(format!("{m:o}"));
        let tags = file(&f, b"old", m);
        let p = app_path(&f);
        dev().write(&p, b"new", None, false).unwrap();
        assert_eq!(fs::read(&f).unwrap(), b"new");
        assert_eq!((mode(&f), tagged(&f)), (m, tags), "write {m:o}");
        dev().write_from(&p, &new, None, false).unwrap();
        assert_eq!(fs::read(&f).unwrap(), b"from a file");
        assert_eq!((mode(&f), tagged(&f)), (m, tags), "write_from {m:o}");
    }
    // Nothing left beside them.
    assert_eq!(fs::read_dir(d.path()).unwrap().count(), 5);
}

/// The temporary file is never more open than the old one, whatever the new contents came in.
#[test]
fn a_private_file_stays_private_while_it_is_saved() {
    struct Looks<'a>(&'a Path, u32);
    impl std::io::Read for Looks<'_> {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            for e in fs::read_dir(self.0)? {
                self.1 |= e?.metadata()?.mode() & 0o077;
            }
            Ok(0)
        }
    }
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join("key");
    file(&f, b"old", 0o600);
    let open = std::cell::Cell::new(0);
    super::swap_in(&app_path(&f), 3, true, super::Kept::There, true, |tmp| {
        let mut out = crate::platform::create_private(tmp)?;
        std::io::Write::write_all(&mut out, b"new")?;
        let mut l = Looks(d.path(), 0);
        std::io::Read::read(&mut l, &mut [])?;
        open.set(l.1);
        Ok(())
    })
    .unwrap();
    assert_eq!(open.get(), 0);
    assert_eq!((mode(&f), fs::read(&f).unwrap()), (0o600, b"new".to_vec()));
}

#[test]
fn a_save_through_a_link_changes_what_it_leads_to() {
    let d = tempfile::tempdir().unwrap();
    let there = d.path().join("there");
    fs::create_dir(&there).unwrap();
    let (target, link) = (there.join("target.txt"), d.path().join("link.txt"));
    file(&target, b"old", 0o600);
    symlink("there/target.txt", &link).unwrap();
    let p = app_path(&link);
    let w = dev().write(&p, b"new", None, false).unwrap();
    assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
    assert_eq!(fs::read(&target).unwrap(), b"new");
    assert_eq!(mode(&target), 0o600);
    assert_eq!(dev().version(&p).unwrap().as_deref(), Some(&*w.version));
    // Its backup put back goes the same way.
    let dbs = crate::db::Sessions::default();
    let backup = app_path(Path::new(&w.backup.unwrap()));
    crate::safety::restore(&dev(), true, &backup, &p, &dbs).unwrap();
    assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
    assert_eq!(fs::read(&target).unwrap(), b"old");
}

#[test]
fn a_copy_takes_everything_along() {
    let d = tempfile::tempdir().unwrap();
    let (src, dst) = (d.path().join("src"), d.path().join("dst"));
    fs::create_dir_all(src.join("in")).unwrap();
    fs::create_dir(&dst).unwrap();
    let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_500_000_000);
    let big = vec![7u8; 9 << 20];
    let mut tags = true;
    for (name, data, m) in [
        ("key", &b"secret"[..], 0o600),
        ("run.sh", b"#!/bin/sh", 0o755),
        ("read only", b"x", 0o444),
        ("big", &big, 0o600),
    ] {
        let f = src.join("in").join(name);
        fs::write(&f, data).unwrap();
        fs::File::options()
            .write(true)
            .open(&f)
            .unwrap()
            .set_modified(old)
            .unwrap();
        tags &= tag(&f);
        chmod(&f, m);
    }
    tag(&src.join("in"));
    chmod(&src.join("in"), 0o500);
    fs::File::open(src.join("in"))
        .unwrap()
        .set_modified(old)
        .unwrap();
    // One after the other, and several at once.
    for (n, at_once) in [None, Some(3)].into_iter().enumerate() {
        let to = dst.join(n.to_string());
        fs::create_dir(&to).unwrap();
        let r = go(
            &src.join("in"),
            &to,
            Opts {
                at_once,
                verify: true,
                ..Opts::default()
            },
        );
        assert_eq!((r.copied, r.skipped), (4, vec![]));
        let to = to.join("in");
        assert_eq!((mode(&to), date(&to), tagged(&to)), (0o500, old, tags));
        for (name, m) in [
            ("key", 0o600),
            ("run.sh", 0o755),
            ("read only", 0o444),
            ("big", 0o600),
        ] {
            let f = to.join(name);
            assert_eq!((mode(&f), tagged(&f), date(&f)), (m, tags, old), "{name}");
        }
        chmod(&to, 0o700);
    }
    chmod(&src.join("in"), 0o700);
}

/// Another file in its place comes with its own permissions; a link there is replaced, so a
/// move onto a link to the original leaves the file.
#[test]
fn a_replaced_file_gets_the_new_ones() {
    let d = tempfile::tempdir().unwrap();
    let (src, dst) = (d.path().join("src"), d.path().join("dst"));
    fs::create_dir(&src).unwrap();
    fs::create_dir(&dst).unwrap();
    file(&src.join("a"), b"new", 0o600);
    file(&dst.join("a"), b"old", 0o755);
    let r = go(&src.join("a"), &dst, replacing());
    assert_eq!(r.copied, 1, "{:?}", r.skipped);
    assert_eq!(mode(&dst.join("a")), 0o600);
    assert_eq!(fs::read(dst.join("a")).unwrap(), b"new");

    fs::remove_file(dst.join("a")).unwrap();
    symlink(src.join("a"), dst.join("a")).unwrap();
    let r = go(
        &src.join("a"),
        &dst,
        Opts {
            moving: true,
            ..replacing()
        },
    );
    assert!(r.skipped.is_empty(), "{:?}", r.skipped);
    assert_eq!(fs::read(dst.join("a")).unwrap(), b"new");
}

/// A folder reached by a link is the same folder: moving a file "there" must not delete it.
#[test]
fn a_file_is_not_the_copy_of_itself() {
    let d = tempfile::tempdir().unwrap();
    let real = d.path().join("real");
    fs::create_dir(&real).unwrap();
    symlink(&real, d.path().join("link")).unwrap();
    file(&real.join("a"), b"one", 0o644);
    let (a, b) = (
        app_path(&real.join("a")),
        app_path(&d.path().join("link/a")),
    );
    assert!(dev().remove_moved(&a, &b).is_err());
    assert!(real.join("a").exists());
}

#[cfg(target_os = "macos")]
#[test]
fn a_locked_file_is_copied() {
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join("a");
    fs::write(&f, "x").unwrap();
    let run = |a: &str| {
        let ok = std::process::Command::new("chflags")
            .arg(a)
            .arg(&f)
            .status();
        assert!(ok.unwrap().success());
    };
    run("uchg");
    let to = d.path().join("to");
    fs::create_dir(&to).unwrap();
    let r = go(&f, &to, Opts::default());
    run("nouchg");
    assert_eq!(r.copied, 1, "{:?}", r.skipped);
}

/// To another disk and back: `FERRY_TEST_DISKS=/Volumes/A:/Volumes/B` (scratch ones; what's
/// made there is deleted). A disk that can't hold permissions or tags isn't an error.
#[test]
#[ignore]
fn moves_to_other_disks() {
    for disk in std::env::var("FERRY_TEST_DISKS").unwrap().split(':') {
        let here = tempfile::tempdir().unwrap();
        let there = tempfile::tempdir_in(disk).unwrap();
        for m in [0o600, 0o755, 0o444] {
            let f = here.path().join(format!("{m:o}"));
            file(&f, b"x", m);
            let r = go(
                &f,
                there.path(),
                Opts {
                    moving: true,
                    ..Opts::default()
                },
            );
            assert!(r.skipped.is_empty(), "{disk}: {:?}", r.skipped);
            assert!(!f.exists());
            let to = there.path().join(f.file_name().unwrap());
            println!("{disk} {m:o}: {:o}, tagged {}", mode(&to), tagged(&to));
            dev()
                .write(&app_path(&to), b"saved", None, false)
                .unwrap_or_else(|e| panic!("{disk}: {e}"));
            println!("  saved: {:o}, tagged {}", mode(&to), tagged(&to));
        }
    }
}
