//! Changing ZIPs and merging into them, on scratch files.

use super::*;
use crate::device::DevError;
use crate::state::AppState;
use crate::undo::{self, Redo, Undo, Zipped};
use std::sync::atomic::AtomicBool;

fn run(st: &AppState, u: &Undo) -> Result<(String, Option<Redo>), String> {
    let went = undo::run(st, u);
    went.said.map(|said| (said, went.back))
}

fn redo(st: &AppState, r: &Redo) -> (Option<Undo>, Result<String, String>) {
    let went = undo::redo(st, r);
    (went.back, went.said)
}

struct Lab {
    tmp: tempfile::TempDir,
    dev: Device,
}

impl Lab {
    fn new() -> Lab {
        Lab {
            tmp: tempfile::tempdir().unwrap(),
            dev: Device::new(Box::new(crate::local::Local)),
        }
    }

    /// A ZIP of files with these contents; its path.
    fn zip(&self, name: &str, files: &[(&str, &str)]) -> String {
        let at = self.tmp.path().join(name);
        let files = files.iter().map(|(n, d)| (*n, d.as_bytes(), true));
        std::fs::write(&at, ferry_zip::write(files).unwrap()).unwrap();
        crate::platform::app_path(&at)
    }

    /// Every entry as "name=contents", in the ZIP's order.
    fn look(&self, zip: &str) -> Vec<String> {
        let mut z = ferry_zip::Zip::open(std::io::Cursor::new(self.dev.read(zip).unwrap().0));
        let z = z.as_mut().unwrap();
        (0..z.entries.len())
            .map(|i| {
                let name = z.entries[i].name.clone();
                let text = String::from_utf8(z.read(i, 1 << 20).unwrap()).unwrap();
                format!("{name}={text}")
            })
            .collect()
    }

    fn text(&self, path: &str) -> String {
        String::from_utf8(self.dev.read(path).unwrap().0).unwrap()
    }
}

fn go() -> AtomicBool {
    AtomicBool::new(false)
}

#[test]
fn files_in_a_zip_are_saved_in_their_place() {
    let lab = Lab::new();
    let zip = lab.zip(
        "a.zip",
        &[("a.txt", "one"), ("d/b.txt", "two"), ("c", "end")],
    );
    let (a, b) = (format!("{zip}!/a.txt"), format!("{zip}!/d/b.txt"));
    let (va, vb) = (
        lab.dev.version(&a).unwrap().unwrap(),
        lab.dev.version(&b).unwrap().unwrap(),
    );
    assert_eq!(lab.dev.read(&a).unwrap().1, va);
    // Two files open at once are saved in turn: one's save isn't a change of the other.
    let w = lab.dev.write(&a, b"ONE", Some(&va), false).unwrap();
    // As long as before, and in the same second: not the old one kept.
    assert_eq!(lab.text(&a), "ONE");
    assert_eq!(w.version, lab.dev.version(&a).unwrap().unwrap());
    let kept = w.backup.unwrap();
    assert!(kept.ends_with("a.txt"), "{kept}");
    assert_eq!(std::fs::read(kept).unwrap(), b"one");
    lab.dev.write(&b, b"TWO!", Some(&vb), false).unwrap();
    assert_eq!(lab.look(&zip), ["a.txt=ONE", "d/b.txt=TWO!", "c=end"]);

    // Changed since it was opened, there already, a folder, or in no folder: nothing's written.
    let was = lab.dev.read(&zip).unwrap().0;
    let conflict = |r: crate::device::Result<_>| matches!(r, Err(DevError::Conflict(_)));
    assert!(conflict(lab.dev.write(&a, b"x", Some(&va), false)));
    assert!(conflict(lab.dev.write(&a, b"x", None, true)));
    for bad in ["d", "no/x", "d/a\\b"] {
        let bad = format!("{zip}!/{bad}");
        assert!(lab.dev.write(&bad, b"x", None, false).is_err(), "{bad}");
    }
    assert_eq!(lab.dev.read(&zip).unwrap().0, was);

    lab.dev
        .write(&format!("{zip}!/d/new"), b"n", None, true)
        .unwrap();
    assert_eq!(lab.look(&zip)[3], "d/new=n");
}

#[test]
fn a_zip_in_a_zip_is_changed_too() {
    let lab = Lab::new();
    let inner = ferry_zip::write([("x.txt", &b"x"[..], true)]).unwrap();
    let at = lab.tmp.path().join("out.zip");
    let outer = ferry_zip::write([("in.zip", &inner[..], false), ("y", b"y", true)]);
    std::fs::write(&at, outer.unwrap()).unwrap();
    let zip = crate::platform::app_path(&at);
    let x = format!("{zip}!/in.zip!/x.txt");
    let v = lab.dev.version(&x).unwrap();
    lab.dev.write(&x, b"changed", v.as_deref(), false).unwrap();
    assert_eq!(lab.text(&x), "changed");
    assert_eq!(lab.text(&format!("{zip}!/y")), "y");
    lab.dev.mkdir(&format!("{zip}!/in.zip!/dir")).unwrap();
    assert_eq!(
        lab.look(&format!("{zip}!/in.zip")),
        ["x.txt=changed", "dir/="]
    );
}

#[test]
fn folders_and_names_in_a_zip() {
    let lab = Lab::new();
    let zip = lab.zip("a.zip", &[("d/a", "a"), ("d/s/b", "b"), ("dd", "other")]);
    let at = |p: &str| format!("{zip}!/{p}");
    assert_eq!(lab.dev.rename(&at("d"), "e").unwrap(), at("e"));
    assert_eq!(lab.look(&zip), ["e/a=a", "e/s/b=b", "dd=other"]);
    assert!(lab.dev.rename(&at("e"), "dd").is_err());
    assert!(lab.dev.rename(&at("e"), "x/y").is_err());
    lab.dev.mkdir(&at("new")).unwrap();
    assert!(lab.dev.mkdir(&at("new")).is_err());
    assert!(lab.dev.mkdir(&at("no/new")).is_err());
    lab.dev.rename(&at("new"), "newer").unwrap();
    assert_eq!(lab.look(&zip)[3], "newer/=");

    // As on a disk: a folder with something in it isn't removed, and one emptied stays.
    assert!(lab.dev.remove(&at("e")).is_err());
    let kept = lab.dev.remove(&at("e/s/b")).unwrap().unwrap();
    assert_eq!(std::fs::read(kept).unwrap(), b"b");
    assert_eq!(lab.look(&zip), ["e/a=a", "dd=other", "newer/=", "e/s/="]);
    assert_eq!(lab.dev.remove(&at("e/s")).unwrap(), None);
    assert_eq!(lab.look(&zip), ["e/a=a", "dd=other", "newer/="]);
}

#[test]
fn deleting_from_a_zip_is_undone_and_redone() {
    let lab = Lab::new();
    let st = crate::state::AppState::default();
    let zip = lab.zip("a.zip", &[("d/a", "a"), ("d/s/b", "b"), ("dd", "other")]);
    let at = |p: &str| format!("{zip}!/{p}");
    // Saved a moment ago: the backup is still of the ZIP as it is now, not as it was then.
    st.pc.write(&at("d/a"), b"A", None, false).unwrap();
    let was = lab.look(&zip);
    let gone = [at("d/s"), at("d/a")];
    let changed = remove_all(&st.pc, &gone, &go(), &|_| {}).unwrap();
    assert_eq!(changed.files, 2);
    let now = lab.look(&zip);
    assert_eq!(now, ["dd=other", "d/="]);
    let undo = Undo::Archive(Zipped {
        src: "pc".into(),
        folder: at("d"),
        changed,
    });
    assert!(undo.folders().contains(&("pc".into(), format!("{zip}!"))));
    let again = run(&st, &undo).unwrap().1.unwrap();
    assert_eq!(lab.look(&zip), was);
    let (undo, said) = redo(&st, &again);
    said.unwrap();
    assert_eq!(lab.look(&zip), now);
    let undo = undo.unwrap();
    run(&st, &undo).unwrap();
    assert_eq!(lab.look(&zip), was);
    // Changed since: left alone.
    assert!(run(&st, &undo).is_err());

    // Everything in it, and nothing when stopped.
    let all = [at("d"), at("dd")];
    let stop = AtomicBool::new(true);
    assert!(remove_all(&st.pc, &all, &stop, &|_| {}).is_err());
    assert_eq!(lab.look(&zip), was);
    remove_all(&st.pc, &all, &go(), &|_| {}).unwrap();
    assert!(lab.look(&zip).is_empty());
    assert!(lab.dev.listdir(&format!("{zip}!")).unwrap().is_empty());
}

#[test]
fn another_zip_is_merged_in_by_what_is_chosen() {
    let lab = Lab::new();
    let to = lab.zip(
        "to.zip",
        &[("a", "old"), ("d/same", "same"), ("f", "file"), ("g/x", "")],
    );
    let from = lab.zip(
        "from.zip",
        &[
            ("a", "new"),
            ("d/same", "same"),
            ("d/n", "n"),
            ("f/in", "in"),
            ("g", "g"),
            ("z/1", "1"),
        ],
    );
    let top = folder_of(&to);
    let mut p = picks(&lab.dev, &top, &lab.dev, &from).unwrap();
    let rows: Vec<_> = p
        .items
        .iter()
        .map(|i| (i.path.as_str(), i.depth, i.state, i.on))
        .collect();
    use State::*;
    assert_eq!(
        rows,
        [
            ("d", 0, New, false),
            ("d/n", 1, New, true),
            ("d/same", 1, Same, false),
            ("f", 0, Blocked, false),
            ("f/in", 1, Blocked, false),
            ("z", 0, New, true),
            ("z/1", 1, New, true),
            ("a", 0, Replaces, false),
            ("g", 0, Blocked, false),
        ]
    );
    assert!(p.partly(0) && !p.partly(5));
    assert_eq!(p.chosen(), (2, 2, 0));
    p.set(5, false);
    p.set(7, true);
    p.set(3, true);
    assert_eq!(p.chosen(), (2, 4, 1));
    let was = lab.look(&to);
    let done = merge(&lab.dev, &top, &lab.dev, &from, &p.paths(), &go(), &|_| {}).unwrap();
    assert_eq!(done.files, 2);
    let now = lab.look(&to);
    assert_eq!(now, ["d/same=same", "f=file", "g/x=", "a=new", "d/n=n"]);
    assert_ne!(now, was);

    // What can't go in is refused whoever asks, and so is itself.
    for bad in ["f/in", "g"] {
        let bad = [bad.to_string()];
        assert!(merge(&lab.dev, &top, &lab.dev, &from, &bad, &go(), &|_| {}).is_err());
    }
    assert!(picks(&lab.dev, &top, &lab.dev, &to).is_err());
    assert_eq!(lab.look(&to), now);

    // Into a folder of it.
    let z = ["z".to_string(), "z/1".to_string()];
    merge(
        &lab.dev,
        &format!("{to}!/d"),
        &lab.dev,
        &from,
        &z,
        &go(),
        &|_| {},
    )
    .unwrap();
    assert_eq!(lab.look(&to)[5..], ["d/z/1=1"]);
}

#[cfg(feature = "archive")]
#[test]
fn a_tar_is_merged_in_but_never_changed() {
    let lab = Lab::new();
    let to = lab.zip("to.zip", &[("a", "a")]);
    let path = lab.tmp.path().join("from.tar");
    let mut tar = tar::Builder::new(std::fs::File::create(&path).unwrap());
    let mut h = tar::Header::new_gnu();
    h.set_size(5);
    h.set_mode(0o644);
    tar.append_data(&mut h, "dir/hello", &b"hello"[..]).unwrap();
    tar.finish().unwrap();
    let from = crate::platform::app_path(&path);
    let p = picks(&lab.dev, &folder_of(&to), &lab.dev, &from).unwrap();
    merge(
        &lab.dev,
        &folder_of(&to),
        &lab.dev,
        &from,
        &p.paths(),
        &go(),
        &|_| {},
    )
    .unwrap();
    assert_eq!(lab.text(&format!("{to}!/dir/hello")), "hello");
    assert!(!can_change(&folder_of(&from)) && can_change(&folder_of(&to)));
    let e = lab.dev.mkdir(&format!("{from}!/x")).unwrap_err();
    assert_eq!(e.to_string(), READ_ONLY);
}

/// Made with ferry-zip's own test file of a locked ZIP.
#[test]
fn a_locked_file_is_not_saved_unlocked() {
    let lab = Lab::new();
    let at = Path::new(env!("CARGO_MANIFEST_DIR")).join("../ferry-zip/tests");
    let all = locked_zips(&at);
    assert!(all.len() > 1, "no locked ZIPs among ferry-zip's test files");
    for locked in all {
        not_saved_unlocked(&lab, &locked);
    }
}

fn not_saved_unlocked(lab: &Lab, locked: &Path) {
    let to = lab.tmp.path().join(locked.file_name().unwrap());
    std::fs::copy(locked, &to).unwrap();
    let zip = crate::platform::app_path(&to);
    let z = ferry_zip::Zip::open(std::fs::File::open(&to).unwrap()).unwrap();
    let name = z
        .entries
        .iter()
        .find(|e| e.encrypted())
        .unwrap()
        .name
        .clone();
    let was = std::fs::read(&to).unwrap();
    let e = lab.dev.write(&format!("{zip}!/{name}"), b"x", None, false);
    assert!(
        e.err()
            .unwrap()
            .to_string()
            .contains("locked with a password")
    );
    assert_eq!(std::fs::read(&to).unwrap(), was);
    // Deleting it needs no password.
    remove_all(&lab.dev, &[format!("{zip}!/{name}")], &go(), &|_| {}).unwrap();
    assert!(lab.dev.stat(&format!("{zip}!/{name}")).unwrap().is_none());
}

fn locked_zips(dir: &Path) -> Vec<std::path::PathBuf> {
    let (mut left, mut all) = (vec![dir.to_path_buf()], vec![]);
    while let Some(d) = left.pop() {
        for e in std::fs::read_dir(d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                left.push(p);
            } else if p.extension().is_some_and(|x| x == "zip")
                && let Ok(z) = ferry_zip::Zip::open(std::fs::File::open(&p).unwrap())
                && z.entries.iter().any(|e| e.encrypted())
            {
                all.push(p);
            }
        }
    }
    all.sort();
    all
}

impl Lab {
    /// A file outside any ZIP; its path.
    fn file(&self, name: &str, text: &str) -> String {
        let at = self.tmp.path().join(name);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(&at, text).unwrap();
        crate::platform::app_path(&at)
    }

    fn path(&self, name: &str) -> String {
        crate::platform::app_path(&self.tmp.path().join(name))
    }

    fn there(&self, path: &str) -> bool {
        self.dev.stat(path).unwrap().is_some()
    }

    fn send(
        &self,
        paths: &[&str],
        to: &str,
        moving: bool,
        replace: bool,
    ) -> std::result::Result<crate::transfer::TransferReport, String> {
        let paths: Vec<String> = paths.iter().map(|p| p.to_string()).collect();
        let opts = crate::transfer::Opts {
            moving,
            replace,
            ..Default::default()
        };
        crate::transfer::run_transfer(
            &self.dev,
            &self.dev,
            true,
            1,
            &paths,
            to,
            opts,
            &go(),
            |_| {},
        )
    }

    fn undo_of(&self, r: &crate::transfer::TransferReport, to: &str, n: usize) -> Undo {
        Undo::of_zips(r, "pc", "pc", to, n).unwrap()
    }
}

#[test]
fn loose_files_and_folders_go_into_a_zip() {
    let lab = Lab::new();
    let zip = lab.zip("a.zip", &[("a.txt", "one"), ("d/b.txt", "two")]);
    let was = lab.look(&zip);
    let new = lab.file("new.txt", "new");
    lab.file("f/x.txt", "x");
    lab.file("f/g/y.txt", "y");
    std::fs::create_dir(lab.tmp.path().join("f/bare")).unwrap();
    let to = format!("{zip}!/d");
    let r = lab
        .send(&[&new, &lab.path("f")], &to, false, false)
        .unwrap();
    assert!(r.skipped.is_empty(), "{:?}", r.skipped);
    assert_eq!((r.copied, r.zips.len(), r.gone.len()), (3, 1, 0));
    let now = lab.look(&zip);
    for has in ["a.txt=one", "d/b.txt=two", "d/new.txt=new", "d/f/bare/="] {
        assert!(now.iter().any(|n| n == has), "{has} {now:?}");
    }
    assert_eq!(lab.text(&format!("{to}/f/g/y.txt")), "y");
    assert!(lab.there(&new));

    let st = crate::state::AppState::default();
    let (_, again) = run(&st, &lab.undo_of(&r, &to, 2)).unwrap();
    assert_eq!(lab.look(&zip), was);
    let (back, said) = redo(&st, &again.unwrap());
    said.unwrap();
    assert_eq!(lab.look(&zip), now);
    assert!(back.is_some());
}

#[test]
fn names_taken_in_a_zip_are_skipped_or_replaced() {
    let lab = Lab::new();
    let zip = lab.zip("a.zip", &[("a.txt", "one"), ("d/b.txt", "two")]);
    let was = std::fs::read(lab.tmp.path().join("a.zip")).unwrap();
    let a = lab.file("s/a.txt", "ONE!");
    let d = lab.file("s/d", "a file");
    let top = format!("{zip}!");
    let r = lab.send(&[&a, &d], &top, true, false).unwrap();
    assert_eq!((r.copied, r.skipped.len(), r.zips.len()), (0, 2, 0));
    assert!(lab.there(&a) && lab.there(&d));
    // Nothing went in, so it wasn't written.
    assert_eq!(std::fs::read(lab.tmp.path().join("a.zip")).unwrap(), was);

    let r = lab.send(&[&a, &d], &top, true, true).unwrap();
    assert_eq!((r.copied, r.skipped.len()), (1, 1));
    assert!(!lab.there(&a) && lab.there(&d));
    assert_eq!(lab.look(&zip), ["d/b.txt=two", "a.txt=ONE!"]);

    assert!(lab.send(&[&zip], &top, false, false).is_err());
    assert!(lab.send(&[&d], &format!("{zip}!/no"), true, false).is_err());
    assert!(lab.there(&d));
}

#[test]
fn files_are_moved_into_and_out_of_a_zip_and_back() {
    let lab = Lab::new();
    let st = crate::state::AppState::default();
    let zip = lab.zip("a.zip", &[("a.txt", "one"), ("d/e/b.txt", "two")]);
    let was = lab.look(&zip);
    lab.file("f/x.txt", "x");
    let (f, top) = (lab.path("f"), format!("{zip}!"));
    let r = lab.send(&[&f], &top, true, false).unwrap();
    assert!(r.skipped.is_empty(), "{:?}", r.skipped);
    assert!(!lab.there(&f));
    assert_eq!(lab.text(&format!("{top}/f/x.txt")), "x");
    let (_, again) = run(&st, &lab.undo_of(&r, &top, 1)).unwrap();
    assert_eq!(lab.text(&format!("{f}/x.txt")), "x");
    assert_eq!(lab.look(&zip), was);
    let (back, said) = redo(&st, &again.unwrap());
    said.unwrap();
    assert!(!lab.there(&f) && lab.there(&format!("{top}/f/x.txt")));
    run(&st, &back.unwrap()).unwrap();
    assert!(lab.there(&f));
    assert_eq!(lab.look(&zip), was);

    // Out: its folder stays, with nothing in it.
    std::fs::create_dir(lab.tmp.path().join("out")).unwrap();
    let out = lab.path("out");
    let r = lab
        .send(&[&format!("{top}/d/e")], &out, true, false)
        .unwrap();
    assert!(r.skipped.is_empty(), "{:?}", r.skipped);
    assert_eq!(lab.text(&format!("{out}/e/b.txt")), "two");
    assert_eq!(lab.look(&zip), ["a.txt=one", "d/="]);
    let undo = lab.undo_of(&r, &out, 1);
    // Gone from where it went: nothing is taken back at all.
    std::fs::rename(
        lab.tmp.path().join("out/e"),
        lab.tmp.path().join("out/other"),
    )
    .unwrap();
    assert!(run(&st, &undo).is_err());
    assert_eq!(lab.look(&zip), ["a.txt=one", "d/="]);
    std::fs::rename(
        lab.tmp.path().join("out/other"),
        lab.tmp.path().join("out/e"),
    )
    .unwrap();
    run(&st, &undo).unwrap();
    assert_eq!(lab.look(&zip), was);
    assert!(!lab.there(&format!("{out}/e")));
}

#[test]
fn a_file_left_behind_stays_in_the_zip_it_was_moved_out_of() {
    let lab = Lab::new();
    let zip = lab.zip("a.zip", &[("d/a.txt", "one"), ("d/b.txt", "two")]);
    lab.file("out/d/a.txt", "other");
    let r = lab
        .send(&[&format!("{zip}!/d")], &lab.path("out"), true, false)
        .unwrap();
    assert_eq!(r.skipped.len(), 1, "{:?}", r.skipped);
    assert_eq!(lab.look(&zip), ["d/a.txt=one"]);
    assert_eq!(lab.text(&lab.path("out/d/a.txt")), "other");
    assert_eq!(lab.text(&lab.path("out/d/b.txt")), "two");
    // Some merged into a folder there before: not one undo.
    assert!(Undo::of_zips(&r, "pc", "pc", &lab.path("out"), 1).is_none());
}

#[test]
fn files_move_about_in_a_zip_and_between_two() {
    let lab = Lab::new();
    let a = lab.zip("a.zip", &[("x/a.txt", "one"), ("y/b.txt", "two")]);
    let b = lab.zip("b.zip", &[("c.txt", "three")]);
    let r = lab
        .send(&[&format!("{a}!/x")], &format!("{a}!/y"), true, false)
        .unwrap();
    assert!(r.skipped.is_empty(), "{:?}", r.skipped);
    let now = lab.look(&a);
    assert!(now.contains(&"y/x/a.txt=one".to_string()), "{now:?}");
    assert!(!lab.there(&format!("{a}!/x")));
    let inside = lab.send(&[&format!("{a}!/y")], &format!("{a}!/y/x"), true, false);
    assert!(inside.is_ok_and(|r| r.copied == 0 && r.skipped.len() == 1));

    let r = lab
        .send(&[&format!("{a}!/y/x/a.txt")], &format!("{b}!"), true, false)
        .unwrap();
    assert!(r.skipped.is_empty(), "{:?}", r.skipped);
    assert_eq!(lab.look(&b), ["c.txt=three", "a.txt=one"]);
    assert!(!lab.there(&format!("{a}!/y/x/a.txt")));
    assert!(lab.there(&format!("{a}!/y/x")));
    let st = crate::state::AppState::default();
    run(&st, &lab.undo_of(&r, &format!("{b}!"), 1)).unwrap();
    assert_eq!(lab.look(&b), ["c.txt=three"]);
    assert_eq!(lab.text(&format!("{a}!/y/x/a.txt")), "one");
}

#[test]
fn two_folders_in_a_zip_are_combined() {
    let lab = Lab::new();
    let zip = lab.zip(
        "a.zip",
        &[("x/a.txt", "one"), ("x/s/c.txt", "c"), ("y/b.txt", "two")],
    );
    let was = lab.look(&zip);
    let combine = |from: &str, into: &str| {
        crate::transfer::run_combine(
            &lab.dev,
            1,
            &format!("{zip}!/{from}"),
            &format!("{zip}!/{into}"),
            Default::default(),
            &Default::default(),
            &go(),
            |_| {},
        )
        .unwrap()
    };
    let r = combine("x", "y");
    assert!(r.skipped.is_empty(), "{:?}", r.skipped);
    assert!(!lab.there(&format!("{zip}!/x")));
    assert_eq!(lab.text(&format!("{zip}!/y/s/c.txt")), "c");
    assert_eq!(lab.text(&format!("{zip}!/y/b.txt")), "two");
    let undo = lab.undo_of(&r, &format!("{zip}!/y"), 2);
    run(&crate::state::AppState::default(), &undo).unwrap();
    assert_eq!(lab.look(&zip), was);

    // One with nothing in it only goes.
    lab.dev.mkdir(&format!("{zip}!/bare")).unwrap();
    combine("bare", "y");
    assert_eq!(lab.look(&zip), was);

    // On the disk as before.
    lab.file("p/1", "1");
    lab.file("q/2", "2");
    let (p, q) = (lab.path("p"), lab.path("q"));
    crate::transfer::run_combine(
        &lab.dev,
        1,
        &p,
        &q,
        Default::default(),
        &Default::default(),
        &go(),
        |_| {},
    )
    .unwrap();
    assert!(!lab.there(&p) && lab.there(&format!("{q}/1")));
}

#[test]
fn a_stopped_move_leaves_both_as_they_were() {
    let lab = Lab::new();
    let zip = lab.zip("a.zip", &[("a.txt", "one")]);
    let was = lab.look(&zip);
    let new = lab.file("new.txt", "new");
    let r = crate::transfer::run_transfer(
        &lab.dev,
        &lab.dev,
        true,
        1,
        std::slice::from_ref(&new),
        &format!("{zip}!"),
        crate::transfer::Opts {
            moving: true,
            ..Default::default()
        },
        &AtomicBool::new(true),
        |_| {},
    )
    .unwrap();
    assert!(r.cancelled);
    assert!(lab.there(&new));
    assert_eq!(lab.look(&zip), was);
}

#[test]
fn a_nested_zip_takes_files_but_not_a_move_from_the_one_its_in() {
    let lab = Lab::new();
    let inner = ferry_zip::write([("i.txt", &b"in"[..], true)]).unwrap();
    let at = lab.tmp.path().join("o.zip");
    let files = [("in.zip", &inner[..], true), ("o.txt", &b"out"[..], true)];
    std::fs::write(&at, ferry_zip::write(files).unwrap()).unwrap();
    let zip = crate::platform::app_path(&at);
    let to = format!("{zip}!/in.zip!");
    let o = format!("{zip}!/o.txt");
    assert!(lab.send(&[&o], &to, true, false).is_err());
    let r = lab.send(&[&o], &to, false, false).unwrap();
    assert!(r.skipped.is_empty(), "{:?}", r.skipped);
    assert_eq!(lab.text(&format!("{to}/o.txt")), "out");
    assert_eq!(lab.text(&o), "out");
}

#[test]
fn a_signed_archive_is_told_and_those_its_in() {
    let lab = Lab::new();
    let jar = ferry_zip::write([
        ("META-INF/A.SF", &b"s"[..], true),
        ("META-INF/A.RSA", &b"k"[..], true),
    ])
    .unwrap();
    std::fs::write(lab.tmp.path().join("a.jar"), &jar).unwrap();
    let path = lab.path("a.jar");
    assert_eq!(signed(&lab.dev, &format!("{path}!")).unwrap(), [path]);
    let plain = lab.zip("p.zip", &[("a", "a")]);
    assert!(signed(&lab.dev, &format!("{plain}!/a")).unwrap().is_empty());
    assert!(signed(&lab.dev, &plain).unwrap().is_empty());
}

/// The directory kept of a ZIP isn't used for another put in its place, and a ZIP in a ZIP and
/// a big file out of one are read whole, with no scratch copy made of them.
#[test]
fn a_zip_replaced_or_in_another_is_read_as_it_is_now() {
    let lab = Lab::new();
    let zip = lab.zip("a.zip", &[("a.txt", "one"), ("b.txt", "two")]);
    assert_eq!(lab.text(&format!("{zip}!/a.txt")), "one");
    std::thread::sleep(std::time::Duration::from_millis(1100));
    let zip = lab.zip("a.zip", &[("b.txt", "TWO"), ("a.txt", "ONE")]);
    assert_eq!(lab.text(&format!("{zip}!/a.txt")), "ONE");

    let big = "all work and no play ".repeat(200_000);
    let inner = ferry_zip::write([("big.txt", big.as_bytes(), true)]).unwrap();
    let outer = lab.tmp.path().join("outer.zip");
    let made = ferry_zip::write([("in.zip", &inner[..], true)]).unwrap();
    std::fs::write(&outer, made).unwrap();
    let path = format!("{}!/in.zip!/big.txt", crate::platform::app_path(&outer));
    assert_eq!(lab.text(&path), big);
    let to = lab.tmp.path().join("big.txt");
    let mut told = 0;
    lab.dev
        .read_to(&path, &to, &mut |n| told += n, &go())
        .unwrap();
    assert_eq!(told, big.len() as u64);
    assert_eq!(std::fs::read_to_string(&to).unwrap(), big);
    // Stopped: nothing is left.
    let stop = AtomicBool::new(true);
    assert!(lab.dev.read_to(&path, &to, &mut |_| {}, &stop).is_err());
    assert!(!to.exists());
}

/// Each thread unpacking a locked ZIP's files has its password.
#[test]
fn a_locked_zips_files_are_unpacked_side_by_side() {
    let lab = Lab::new();
    let made = Path::new(env!("CARGO_MANIFEST_DIR")).join("../ferry-zip/tests/data/aes256.zip");
    let at = lab.tmp.path().join("locked.zip");
    std::fs::copy(made, &at).unwrap();
    let zip = crate::platform::app_path(&at);
    let to = lab.tmp.path().join("out");
    std::fs::create_dir(&to).unwrap();
    let paths = lab.dev.listdir(&folder_of(&zip)).unwrap();
    let paths: Vec<String> = paths.into_iter().map(|e| e.path).collect();
    crate::preview::password::remember(&lab.dev, &zip, "sesame");
    let opts = crate::transfer::Opts {
        at_once: Some(4),
        ..Default::default()
    };
    let to = crate::platform::app_path(&to);
    let r = crate::transfer::run_transfer(
        &lab.dev,
        &lab.dev,
        true,
        1,
        &paths,
        &to,
        opts,
        &go(),
        |_| {},
    );
    crate::preview::password::forget(&lab.dev, &zip);
    let r = r.unwrap();
    assert!(r.skipped.is_empty(), "{:?}", r.skipped);
    let words = std::fs::read_to_string(lab.tmp.path().join("out/docs/words.txt")).unwrap();
    assert_eq!(words.lines().count(), 400);
}
