use super::*;
use crate::encoding::Encoding;
use crate::find::FindOpts;
use crate::find_in::{Done, Unsaved, in_folder};
use crate::local::Local;
use crate::state::AppState;
use crate::{undo, walk};
use std::path::PathBuf;
use std::sync::Mutex;

/// A scratch folder, removed when dropped with the backups made of its files.
struct Lab {
    dir: PathBuf,
    state: AppState,
    backups: Vec<String>,
}

impl Lab {
    fn new(name: &str) -> Lab {
        let dir = std::env::temp_dir().join(format!("ferry-replace-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Lab {
            dir,
            state: AppState::default(),
            backups: vec![],
        }
    }

    fn write(&self, file: &str, data: impl AsRef<[u8]>) {
        let p = self.dir.join(file);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, data).unwrap();
    }

    fn read(&self, file: &str) -> Vec<u8> {
        std::fs::read(self.dir.join(file)).unwrap()
    }

    fn root(&self) -> String {
        platform::app_path(&self.dir)
    }

    fn dev(&self) -> Device {
        Device::new(Box::new(Local))
    }

    fn search(&self, ask: &Ask) -> Vec<Found> {
        let out = Mutex::new(vec![]);
        let options = walk::Options {
            hidden: false,
            ignore_rules: true,
            skip: walk::SKIPPED,
            max_files: walk::MOST_FILES,
            follow_links: false,
        };
        let _: Done = in_folder(
            &self.root(),
            options,
            &HashMap::new(),
            &Query::new(ask).unwrap(),
            &AtomicBool::new(false),
            &|f| out.lock().unwrap().push(f),
        )
        .unwrap();
        let mut out = out.into_inner().unwrap();
        out.sort_by(|a, b| a.path.cmp(&b.path));
        out
    }

    fn apply(&mut self, ask: &Ask, with: &str, found: &[Found]) -> Report {
        let report = Replace::new(ask, with).unwrap().on_disk(
            &self.dev(),
            &self.root(),
            found,
            1,
            &AtomicBool::new(false),
            |_| {},
        );
        self.keep(report.undo.as_ref());
        report
    }

    /// Searches and replaces all that's found.
    fn replace(&mut self, ask: &Ask, with: &str) -> Report {
        let found = self.search(ask);
        self.apply(ask, with, &found)
    }

    fn keep(&mut self, u: Option<&Undo>) {
        if let Some(Undo::Replaced { items }) = u {
            self.backups.extend(items.iter().map(|i| i.backup.clone()));
        }
    }

    /// Takes `u` back.
    fn run(&mut self, u: &Undo) -> undo::Went<undo::Redo, Undo> {
        let went = undo::run(&self.state, u);
        self.backups
            .extend(went.back.iter().flat_map(undo::Redo::backups));
        went
    }

    /// Takes `report`'s writes back, all of them.
    fn undo(&mut self, report: &Report) -> Result<(String, Option<undo::Redo>), String> {
        let went = self.run(report.undo.as_ref().unwrap());
        assert_eq!(went.left, None);
        went.said.map(|said| (said, went.back))
    }
}

impl Drop for Lab {
    fn drop(&mut self) {
        for b in &self.backups {
            let _ = std::fs::remove_file(b);
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn ask(text: &str) -> Ask {
    Ask {
        text: text.into(),
        ..Ask::default()
    }
}

fn regex(text: &str) -> Ask {
    Ask {
        opts: FindOpts {
            regex: true,
            ..FindOpts::default()
        },
        ..ask(text)
    }
}

fn names(list: &[(String, String)]) -> Vec<&str> {
    list.iter().map(|(n, _)| n.as_str()).collect()
}

fn utf16(text: &str, big: bool) -> Vec<u8> {
    text.encode_utf16()
        .flat_map(|u| {
            if big {
                u.to_be_bytes()
            } else {
                u.to_le_bytes()
            }
        })
        .collect()
}

#[test]
fn only_the_matches_bytes_change_in_every_encoding_and_undo_puts_the_old_bytes_back() {
    let mut lab = Lab::new("encodings");
    // Endings mixed, none at the end.
    let old = "old café\r\nkeep\nold old\rlast old";
    let new = "newer café\r\nkeep\nnewer newer\rlast newer";
    let marked = |t: &str| format!("\u{feff}{t}");
    let latin = |t: &str| t.chars().map(|c| c as u8).collect::<Vec<u8>>();
    let files: Vec<(&str, Vec<u8>, Vec<u8>, Encoding)> = vec![
        ("plain", old.into(), new.into(), Encoding::Utf8),
        (
            "marked",
            marked(old).into(),
            marked(new).into(),
            Encoding::Utf8,
        ),
        (
            "le",
            utf16(&marked(old), false),
            utf16(&marked(new), false),
            Encoding::Utf16Le,
        ),
        (
            "be",
            utf16(&marked(old), true),
            utf16(&marked(new), true),
            Encoding::Utf16Be,
        ),
        ("latin", latin(old), latin(new), Encoding::Latin1),
    ];
    for (name, before, _, _) in &files {
        lab.write(name, before);
    }
    let found = lab.search(&ask("old"));
    for (name, _, _, encoding) in &files {
        let f = found.iter().find(|f| f.path == *name).unwrap();
        assert_eq!(f.encoding, *encoding, "{name}");
    }
    let report = lab.apply(&ask("old"), "newer", &found);
    assert_eq!(report.left, vec![]);
    assert_eq!(report.changed.len(), 5);
    assert!(report.changed.iter().all(|c| c.1 == 4));
    for (name, _, after, _) in &files {
        assert_eq!(&lab.read(name), after, "{name}");
    }
    let (said, redo) = lab.undo(&report).unwrap();
    assert_eq!(said, "Put the text back in 5 files.");
    for (name, before, _, _) in &files {
        assert_eq!(&lab.read(name), before, "{name}");
    }
    // And again, then back.
    let again = undo::redo(&lab.state, &redo.unwrap());
    lab.keep(again.back.as_ref());
    assert_eq!(again.left, None);
    assert_eq!(again.said.unwrap(), "Replaced the text again in 5 files.");
    for (name, _, after, _) in &files {
        assert_eq!(&lab.read(name), after, "{name}");
    }
}

#[test]
fn groups_case_and_whole_words_are_the_editors_and_the_preview_is_what_is_written() {
    let mut lab = Lab::new("groups");
    lab.write("a.txt", "fn one(x)\n    fn two(yy)\nFN three(z) fnord\n");
    let ask = Ask {
        opts: FindOpts {
            regex: true,
            word: false,
            case: true,
        },
        ..ask(r"fn (?<name>\w+)\((\w+)\)")
    };
    let with = "$<name>($2: $1) $$ $& $9";
    let found = lab.search(&ask);
    let replace = Replace::new(&ask, with).unwrap();
    let shown: Vec<String> = found[0]
        .lines
        .iter()
        .map(|l| replace.preview(l).0)
        .collect();
    let whole = std::fs::read_to_string(lab.dir.join("a.txt")).unwrap();
    let editors = crate::find::replace_all(&whole, &ask.text, ask.opts, with, false).unwrap();
    lab.apply(&ask, with, &found);
    let after = String::from_utf8(lab.read("a.txt")).unwrap();
    assert_eq!(after, editors.0);
    // Indents aren't shown.
    let lines: Vec<&str> = after.lines().take(2).map(str::trim_start).collect();
    assert_eq!(shown, lines);
    assert!(after.ends_with("FN three(z) fnord\n"));
    // The preview marks what's new.
    let (after, marks) = replace.preview(&found[0].lines[0]);
    assert_eq!(marks, vec![0..after.len()]);
}

#[test]
fn matches_are_taken_one_after_another_and_empty_ones_are_left() {
    let mut lab = Lab::new("empty");
    lab.write("a", "aaaaa\nxbx\n");
    lab.replace(&ask("aa"), "b");
    assert_eq!(lab.read("a"), b"bba\nxbx\n");
    lab.replace(&regex("x*"), "-");
    assert_eq!(lab.read("a"), b"bba\n-b-\n");
    assert!(lab.search(&regex("^")).is_empty());
    // ^ and $ are each line's own, with CR and LF apart from it.
    lab.write("b", "one\r\ntwo one\r\none");
    lab.replace(&regex("one$"), "1");
    assert_eq!(lab.read("b"), b"1\r\ntwo 1\r\n1");
}

#[test]
fn lines_and_files_left_out_stay_as_they_were() {
    let mut lab = Lab::new("ticked");
    lab.write("a", "x 1\nx 2\nx 3\n");
    lab.write("b", "x\n");
    let mut found = lab.search(&ask("x"));
    found.truncate(1);
    found[0].lines.remove(1);
    let report = lab.apply(&ask("x"), "y", &found);
    assert_eq!(report.changed, vec![("a".to_string(), 2)]);
    assert_eq!(lab.read("a"), b"y 1\nx 2\ny 3\n");
    assert_eq!(lab.read("b"), b"x\n");
}

#[test]
fn only_the_matches_listed_are_replaced() {
    let mut lab = Lab::new("listed");
    lab.write("a", "x x x\n");
    let mut found = lab.search(&ask("x"));
    // As a search that stopped at its limit of matches leaves a line.
    found[0].lines[0].matches.truncate(2);
    lab.apply(&ask("x"), "y", &found);
    assert_eq!(lab.read("a"), b"y y x\n");
}

/// Writes `data` over `file` and gives it the time it had.
fn sneak(lab: &Lab, file: &str, data: impl AsRef<[u8]>) {
    let p = lab.dir.join(file);
    let time = std::fs::metadata(&p).unwrap().modified().unwrap();
    lab.write(file, data);
    let f = std::fs::File::options().write(true).open(p).unwrap();
    f.set_modified(time).unwrap();
}

#[test]
fn a_file_changed_since_the_search_is_left_and_named() {
    let mut lab = Lab::new("changed");
    for name in ["longer", "same", "moved", "beside", "gone", "fine"] {
        lab.write(name, "old\nrest\n");
    }
    let found = lab.search(&ask("old"));
    // A line with no match edited: only the file's size and time say so.
    lab.write("longer", "old\nrest, edited\n");
    // The same size and time, but the match gone.
    sneak(&lab, "same", "new\nrest\n");
    // The same size and time, the match a line down.
    sneak(&lab, "moved", "res\nold\nt\n");
    // The match where it was, the rest of its line not.
    sneak(&lab, "beside", "old.\nrest");
    std::fs::remove_file(lab.dir.join("gone")).unwrap();
    let report = lab.apply(&ask("old"), "NEW", &found);
    assert_eq!(report.changed, vec![("fine".to_string(), 1)]);
    assert_eq!(
        names(&report.left),
        ["beside", "gone", "longer", "moved", "same"]
    );
    assert_eq!(report.left[0].1, CHANGED);
    assert_eq!(lab.read("longer"), b"old\nrest, edited\n");
    assert_eq!(lab.read("same"), b"new\nrest\n");
    assert_eq!(lab.read("moved"), b"res\nold\nt\n");
    assert_eq!(lab.read("beside"), b"old.\nrest");
    assert_eq!(lab.read("fine"), b"NEW\nrest\n");
}

#[test]
fn a_file_that_cant_be_written_back_with_the_same_bytes_is_left() {
    let mut lab = Lab::new("lossy");
    lab.write("a", "old\nab\n");
    let found = lab.search(&ask("old"));
    // No longer UTF-8, on a line that isn't looked at: read loosely it would pass every check,
    // and be written with U+FFFD in its place.
    sneak(&lab, "a", b"old\na\xff\n");
    let report = lab.apply(&ask("old"), "new", &found);
    assert_eq!(report.changed, vec![]);
    assert!(report.left[0].1.contains("same bytes"), "{:?}", report.left);
    assert_eq!(lab.read("a"), b"old\na\xff\n");
}

#[test]
fn text_the_encoding_cant_hold_leaves_the_file() {
    let mut lab = Lab::new("unheld");
    lab.write("latin", b"old caf\xe9\n");
    lab.write("utf8", "old café\n");
    let report = lab.replace(&ask("old"), "漢");
    assert_eq!(report.changed, vec![("utf8".to_string(), 1)]);
    assert_eq!(names(&report.left), ["latin"]);
    assert!(report.left[0].1.contains('漢'), "{:?}", report.left);
    assert_eq!(lab.read("latin"), b"old caf\xe9\n");
}

#[test]
fn a_read_only_file_among_them_is_left_and_the_rest_go_on() {
    let mut lab = Lab::new("readonly");
    for name in ["a", "b", "c"] {
        lab.write(name, "old\n");
    }
    let b = lab.dir.join("b");
    let mut how = std::fs::metadata(&b).unwrap().permissions();
    how.set_readonly(true);
    std::fs::set_permissions(&b, how).unwrap();
    let report = lab.replace(&ask("old"), "new");
    assert_eq!(
        report.changed,
        vec![("a".to_string(), 1), ("c".to_string(), 1)]
    );
    assert_eq!(report.left, vec![("b".into(), "is read-only".into())]);
    assert_eq!(lab.read("b"), b"old\n");
    let (said, _) = lab.undo(&report).unwrap();
    assert_eq!(said, "Put the text back in 2 files.");
    assert_eq!(lab.read("a"), b"old\n");
    assert_eq!(lab.read("c"), b"old\n");
}

#[test]
fn stop_is_heeded_between_files_and_what_was_done_can_be_undone() {
    let mut lab = Lab::new("stop");
    for name in ["a", "b", "c"] {
        lab.write(name, "old\n");
    }
    let found = lab.search(&ask("old"));
    let stop = AtomicBool::new(false);
    let mut seen = vec![];
    let report = Replace::new(&ask("old"), "new").unwrap().on_disk(
        &lab.dev(),
        &lab.root(),
        &found,
        1,
        &stop,
        |p| {
            seen.push((p.files_done, p.files_total, p.current));
            // Pressed while the first file is being written.
            stop.store(true, Ordering::Relaxed);
        },
    );
    lab.keep(report.undo.as_ref());
    assert_eq!(seen, [(0, 3, "a".to_string())]);
    assert_eq!(report.changed.len(), 1);
    assert_eq!(report.not_reached, 2);
    assert_eq!(lab.read("b"), b"old\n");
    lab.undo(&report).unwrap();
    assert_eq!(lab.read("a"), b"old\n");
}

#[test]
fn undo_leaves_a_file_edited_since_which_can_be_tried_again() {
    let mut lab = Lab::new("edited");
    for name in ["a", "b", "c"] {
        lab.write(name, "old\n");
    }
    let report = lab.replace(&ask("old"), "new");
    lab.write("b", "new, and more\n");
    let went = lab.run(report.undo.as_ref().unwrap());
    assert_eq!(
        went.said.unwrap_err(),
        "put the text back in 2 files. Left as it is: b was edited since."
    );
    assert_eq!(lab.read("a"), b"old\n");
    assert_eq!(lab.read("b"), b"new, and more\n");
    assert_eq!(lab.read("c"), b"old\n");

    // Tried again while it's still so: nothing is done, and it's still kept.
    let left = went.left.unwrap();
    let went_again = lab.run(&left);
    assert_eq!(
        went_again.said.unwrap_err(),
        "Left as it is: b was edited since."
    );
    assert_eq!(went_again.back, None);
    assert_eq!(went_again.left.as_ref(), Some(&left));
    // And once the edit is gone.
    lab.write("b", "new\n");
    let rest = lab.run(&left);
    assert_eq!(rest.said.unwrap(), "Put the text back in 1 file.");
    assert_eq!(rest.left, None);
    assert_eq!(lab.read("b"), b"old\n");

    // Doing it again is the same: one edited meanwhile stays, and can be tried later.
    lab.write("a", "mine\n");
    let again = undo::redo(&lab.state, &went.back.unwrap());
    lab.keep(again.back.as_ref());
    assert_eq!(
        again.said.unwrap_err(),
        "replaced the text again in 1 file. Left as it is: a was edited since."
    );
    assert_eq!(lab.read("a"), b"mine\n");
    assert_eq!(lab.read("c"), b"new\n");
    lab.write("a", "old\n");
    let last = undo::redo(&lab.state, &again.left.unwrap());
    lab.keep(last.back.as_ref());
    assert_eq!(last.said.unwrap(), "Replaced the text again in 1 file.");
    assert_eq!(lab.read("a"), b"new\n");
}

#[test]
fn a_file_whose_backup_is_gone_isnt_offered_again() {
    let mut lab = Lab::new("gone");
    lab.write("a", "old\n");
    let report = lab.replace(&ask("old"), "new");
    std::fs::remove_file(&lab.backups[0]).unwrap();
    let went = lab.run(report.undo.as_ref().unwrap());
    assert!(went.said.unwrap_err().contains("no backup"));
    assert_eq!((went.back, went.left), (None, None));
    assert_eq!(lab.read("a"), b"new\n");
}

#[test]
fn undo_has_the_bytes_from_just_before_even_after_a_recent_save() {
    let mut lab = Lab::new("recent");
    lab.write("a", "first\n");
    let dev = lab.dev();
    let path = join(&lab.root(), "a");
    // A save a moment ago, whose backup later saves would share.
    let saved = dev.write(&path, b"old\n", None, false).unwrap();
    lab.backups.extend(saved.backup);
    let report = lab.replace(&ask("old"), "new");
    lab.undo(&report).unwrap();
    assert_eq!(lab.read("a"), b"old\n");
}

#[test]
fn each_name_of_a_file_is_written_and_once() {
    let mut lab = Lab::new("links");
    lab.write("a", "x\n");
    std::fs::hard_link(lab.dir.join("a"), lab.dir.join("b")).unwrap();
    // Replaced twice, the x would be xxxx.
    let report = lab.replace(&ask("x"), "xx");
    assert_eq!(report.left, vec![]);
    assert_eq!(
        report.changed,
        vec![("a".to_string(), 1), ("b".to_string(), 1)]
    );
    assert_eq!(lab.read("a"), b"xx\n");
    assert_eq!(lab.read("b"), b"xx\n");
    let (said, _) = lab.undo(&report).unwrap();
    assert_eq!(said, "Put the text back in 2 files.");
    assert_eq!(lab.read("a"), b"x\n");
    assert_eq!(lab.read("b"), b"x\n");
    // The same file listed twice.
    let mut found = lab.search(&ask("x"));
    found.push(found[0].clone());
    let report = lab.apply(&ask("x"), "xx", &found);
    assert_eq!(report.changed.len(), 2);
    assert_eq!(names(&report.left), ["a"]);
    assert_eq!(lab.read("a"), b"xx\n");
}

#[cfg(unix)]
#[test]
fn a_link_put_where_a_file_was_is_not_written_through() {
    let mut lab = Lab::new("symlink");
    lab.write("a", "old\n");
    lab.write("elsewhere/b", "old\n");
    let mut found = lab.search(&ask("old"));
    found.retain(|f| f.path == "a");
    std::fs::remove_file(lab.dir.join("a")).unwrap();
    std::os::unix::fs::symlink("elsewhere/b", lab.dir.join("a")).unwrap();
    let report = lab.apply(&ask("old"), "new", &found);
    assert_eq!(names(&report.left), ["a"]);
    assert_eq!(lab.read("elsewhere/b"), b"old\n");
}

#[cfg(unix)]
#[test]
fn a_files_permissions_stay() {
    use std::os::unix::fs::PermissionsExt;
    let mut lab = Lab::new("mode");
    lab.write("run.sh", "old\n");
    let p = lab.dir.join("run.sh");
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o750)).unwrap();
    lab.replace(&ask("old"), "new");
    let mode = std::fs::metadata(&p).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o750);
}

#[test]
fn a_tabs_text_is_replaced_where_its_lines_still_read_the_same() {
    let lab = Lab::new("tab");
    lab.write("a", "on disk\n");
    let ask = ask("old");
    let text = "\u{feff}old\r\nmore old\r\n";
    let unsaved = HashMap::from([(
        "a".to_string(),
        Unsaved {
            text: text.into(),
            encoding: Encoding::Utf8,
        },
    )]);
    let out = Mutex::new(vec![]);
    crate::find_in::search(
        &lab.root(),
        ["a".to_string()].into_iter(),
        &unsaved,
        &Query::new(&ask).unwrap(),
        &AtomicBool::new(false),
        &|f| out.lock().unwrap().push(f),
    );
    let found = out.into_inner().unwrap();
    let replace = Replace::new(&ask, "new").unwrap();
    let (new, n) = replace.text(text, &found[0].lines).unwrap();
    assert_eq!((new.as_str(), n), ("\u{feff}new\r\nmore new\r\n", 2));
    // Typed in since, on a line with no match: the rest still go in.
    let typed = "\u{feff}old\r\nmore old\r\ntyped";
    assert!(replace.text(typed, &found[0].lines).is_ok());
    assert!(replace.text("old\n", &found[0].lines).is_err());
    assert!(replace.text("\nold\nmore old\n", &found[0].lines).is_err());
    // And it's never written to the disk.
    let report = replace.on_disk(
        &lab.dev(),
        &lab.root(),
        &found,
        1,
        &AtomicBool::new(false),
        |_| {},
    );
    assert_eq!(names(&report.left), ["a"]);
    assert_eq!(lab.read("a"), b"on disk\n");
}

#[test]
fn a_replacement_has_no_line_break() {
    assert!(Replace::new(&ask("a"), "b\nc").is_err());
}

#[test]
fn the_case_of_each_match_can_be_kept() {
    let mut lab = Lab::new("keep");
    let ask = ask("foo");
    lab.write("a.txt", "Foo foo FOO\nnothing\nfoobar Foo\n");
    let found = lab.search(&ask);
    let replace = Replace::new(&ask, "bar").unwrap().keeping_case(true);
    let (shown, marks) = replace.preview(&found[0].lines[0]);
    assert_eq!(shown, "Bar bar BAR");
    assert_eq!(marks, [0..3, 4..7, 8..11]);
    let report = replace.on_disk(
        &lab.dev(),
        &lab.root(),
        &found,
        1,
        &AtomicBool::new(false),
        |_| {},
    );
    lab.keep(report.undo.as_ref());
    assert_eq!(report.changed, [("a.txt".to_string(), 5)]);
    assert_eq!(lab.read("a.txt"), b"Bar bar BAR\nnothing\nbarbar Bar\n");
}

#[test]
fn a_document_searched_is_never_changed() {
    let mut lab = Lab::new("document");
    let book = crate::preview::peek::tests::book_with("<html><body><p>one</p></body></html>");
    lab.write("b.epub", &book);
    lab.write("a.txt", "one");
    let ask = Ask {
        documents: true,
        ..ask("one")
    };
    let found = lab.search(&ask);
    assert_eq!(found.len(), 2);
    let report = lab.apply(&ask, "two", &found);
    assert_eq!(lab.read("a.txt"), b"two");
    assert!(lab.read("b.epub") == book);
    assert_eq!(report.left.len(), 1);
    assert!(
        report.left[0].1.contains("only searched"),
        "{:?}",
        report.left
    );
}
