//! The rule these hold the index to: a file that a plain search of the folder would find is in
//! the answer, whether as one that matches or as one to be read.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use fs_protocol::code::{CodeState, Encoding, SKIPPED, pieces};
use tokio::sync::RwLock;

use super::*;

const SETTLE: Duration = Duration::from_millis(60);

fn quick() -> Timing {
    Timing {
        settle: SETTLE,
        commit_after: Duration::from_millis(20),
        rescan_every: Duration::from_secs(3600),
    }
}

struct Set {
    _dir: tempfile::TempDir,
    /// The code folder.
    root: PathBuf,
    data: PathBuf,
    cfg: Arc<RwLock<Config>>,
    index: Arc<CodeIndex>,
}

fn config(data: &Path, folders: &[&Path]) -> Config {
    let list = |all: &[&Path]| {
        all.iter()
            .map(|p| format!("'{}'", p.display()))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let text = format!(
        "watch_paths = [{}]\ndata_dir = '{}'\nlog_dir = '{}'\n[code]\nfolders = [{}]\n",
        list(folders),
        data.display(),
        data.join("logs").display(),
        list(folders)
    );
    crate::config::from_text(&text, &data.join("config.toml")).unwrap()
}

impl Set {
    /// A code folder filled by `fill`, not yet read.
    fn new(timing: Timing, fill: impl FnOnce(&Path)) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let base = resolve(dir.path()).unwrap();
        let (root, data) = (base.join("code"), base.join("data"));
        fs::create_dir(&root).unwrap();
        fs::create_dir(&data).unwrap();
        fill(&root);
        let cfg = Arc::new(RwLock::new(config(&data, &[&root])));
        let index = CodeIndex::start(Arc::clone(&cfg), timing);
        Self {
            _dir: dir,
            root,
            data,
            cfg,
            index,
        }
    }

    fn ready(fill: impl FnOnce(&Path)) -> Self {
        let set = Self::new(quick(), fill);
        set.settle("needle");
        set
    }

    fn restart(&mut self) {
        self.index.stop();
        self.index = CodeIndex::start(Arc::clone(&self.cfg), quick());
    }

    fn write(&self, path: &str, text: &str) {
        write(&self.root, path, text.as_bytes());
    }

    fn event(&self, event: IndexEvent) {
        self.index.events(&[event]);
    }

    fn ask_in(&self, folder: &Path, needle: &str, hidden: bool) -> Answer {
        let question = Question {
            folder: folder.to_path_buf(),
            all_of: pieces(needle).into_iter().collect(),
            any_of: Vec::new(),
            hidden,
        };
        self.index.ask(&question, &AtomicBool::new(false)).unwrap()
    }

    fn ask(&self, needle: &str) -> Answer {
        self.ask_in(&self.root, needle, true)
    }

    /// Nothing a plain search finds is missing from the answer, now.
    fn loses_nothing(&self, needle: &str) -> Answer {
        let found = plain(&self.root, needle);
        let answer = self.ask(needle);
        if answer.state == CodeState::Ready {
            for file in &found {
                assert!(
                    answer.files.contains(file)
                        || answer.unread.contains(file)
                        || answer
                            .unread_folders
                            .iter()
                            .any(|d| file.starts_with(&format!("{d}/"))),
                    "{file} is lost: {answer:?}"
                );
            }
        }
        answer
    }

    /// Waits until every file is looked up and the answer is what a plain search finds.
    fn settle(&self, needle: &str) -> Answer {
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            let answer = self.loses_nothing(needle);
            let found: Vec<String> = plain(&self.root, needle).into_iter().collect();
            if answer.state == CodeState::Ready && answer.unread.is_empty() && answer.files == found
            {
                return answer;
            }
            assert!(
                Instant::now() < until,
                "didn't settle: {answer:?}\nplain: {found:?}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn held(&self) -> usize {
        self.index.inner.read_published().held.len()
    }
}

impl Drop for Set {
    fn drop(&mut self) {
        self.index.stop();
    }
}

fn write(root: &Path, path: &str, data: &[u8]) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, data).unwrap();
}

/// What Find in folder finds by reading: its walk, its decoding, its size limit.
fn plain(root: &Path, needle: &str) -> BTreeSet<String> {
    let wanted = regex::RegexBuilder::new(&regex::escape(needle))
        .case_insensitive(true)
        .build()
        .unwrap();
    ignore::WalkBuilder::new(root)
        .add_custom_ignore_filename(fs_protocol::code::RGIGNORE)
        .hidden(false)
        .filter_entry(|e| {
            !e.file_type().is_some_and(|t| t.is_dir())
                || !SKIPPED.iter().any(|s| e.file_name() == *s)
        })
        .build()
        .flatten()
        .filter(|e| e.file_type().is_some_and(|t| t.is_file()))
        .filter(|e| {
            fs::read(e.path())
                .ok()
                .filter(|d| d.len() as u64 <= fs_protocol::code::TOO_BIG)
                .and_then(Encoding::read)
                .is_some_and(|(text, _)| wanted.is_match(&text))
        })
        .map(|e| relative(root, e.path()))
        .collect()
}

#[test]
fn what_the_index_names_is_what_reading_finds() {
    let set = Set::new(quick(), |root| {
        write(root, "a.rs", b"fn openFile() { NEEDLE }");
        write(root, "deep/er/b.txt", "une Étude, needle".as_bytes());
        write(root, "other.txt", b"nothing here");
        write(root, "short.txt", b"ne");
        write(root, ".hidden/c", b"a needle");
        write(root, "node_modules/d.js", b"needle");
        write(root, "target/e", b"needle");
        write(root, "latin1.txt", b"caf\xe9 au lait, needle");
        let utf16: Vec<u8> = "\u{feff}wide needle"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        write(root, "wide.txt", &utf16);
        write(root, "picture.bin", b"needle\0\0\x01needle");
        write(root, "big.txt", &b"needle\n".repeat(400_000));
    });
    set.settle_with_unread(&["big.txt"]);
    let answer = set.ask("needle");
    assert_eq!(
        answer.files,
        [
            ".hidden/c",
            "a.rs",
            "deep/er/b.txt",
            "latin1.txt",
            "wide.txt"
        ]
    );
    // Too big to search, so it isn't indexed either: named for Ferry to report.
    assert_eq!(set.ask("zzz").unread, ["big.txt"]);
    assert_eq!(set.ask("zzz").binary, 1);
    for needle in ["openfile", "étude", "café", "OPEN", "ile() {"] {
        assert_eq!(set.ask(needle).files.len(), 1, "{needle}");
    }
    // Without hidden files, as Ferry's walk is without them.
    let shown = set.ask_in(&set.root, "needle", false);
    assert!(!shown.files.contains(&".hidden/c".to_owned()), "{shown:?}");
    // A folder inside the code folder, by its own paths.
    assert_eq!(
        set.ask_in(&set.root.join("deep"), "needle", true).files,
        ["er/b.txt"]
    );
    // And what's skipped, read when asked about itself.
    let skipped = set.ask_in(&set.root.join("target"), "needle", true);
    assert_eq!(skipped.unread, ["e"], "{skipped:?}");
}

#[test]
fn alternatives_each_need_all_their_pieces() {
    let set = Set::ready(|root| {
        write(root, "1", b"foobaz");
        write(root, "2", b"barbaz");
        write(root, "3", b"foo only");
        write(root, "4", b"baz only");
        write(root, "5", b"longer foo but no, and baz");
    });
    set.settle("foo");
    let ask = |all: &[&str], any: &[&[&str]]| {
        let owned = |l: &[&str]| l.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let question = Question {
            folder: set.root.clone(),
            all_of: owned(all),
            any_of: any.iter().map(|a| owned(a)).collect(),
            hidden: true,
        };
        set.index.ask(&question, &AtomicBool::new(false))
    };
    // (foo|bar)baz
    let both = ask(&["BAZ"], &[&["foo"], &["bar"]]).unwrap();
    assert_eq!(both.files, ["1", "2", "5"]);
    let either = ask(&[], &[&["onl", "foo"], &["bar", "baz"]]).unwrap();
    assert_eq!(either.files, ["2", "3"]);
    // Nothing to look for, or a piece no file could have, would leave every file out.
    for (all, any) in [
        (&[] as &[&str], &[] as &[&[&str]]),
        (&["ab"], &[]),
        (&["abcd"], &[]),
        (&["abc"], &[&[]]),
    ] {
        assert!(ask(all, any).is_err(), "{all:?} {any:?}");
    }
    assert!(ask(&vec!["abc"; MOST_ALL_OF + 1], &[]).is_err());
}

#[test]
fn changes_nobody_told_of_are_named_and_then_read() {
    let set = Set::ready(|root| {
        write(root, "same-size", b"haystack");
        write(root, "gone", b"needle");
        write(root, "a/b/c", b"needle");
    });
    // As long as it was.
    set.write("same-size", "a needle");
    let answer = set.loses_nothing("needle");
    assert!(answer.files.contains(&"same-size".to_owned()) || answer.unread.len() == 1);
    set.settle("needle");
    fs::remove_file(set.root.join("gone")).unwrap();
    fs::rename(set.root.join("a"), set.root.join("z")).unwrap();
    let answer = set.loses_nothing("needle");
    assert!(!answer.files.contains(&"a/b/c".to_owned()), "{answer:?}");
    set.settle("needle");
}

#[test]
fn a_file_written_again_and_again_is_never_lost() {
    let set = Set::new(
        Timing {
            settle: Duration::from_millis(5),
            commit_after: Duration::ZERO,
            rescan_every: Duration::from_millis(30),
        },
        |root| write(root, "busy", b"haystack"),
    );
    set.settle("needle");
    for i in 0..300 {
        let text = if i % 2 == 0 { "a needle" } else { "haystack" };
        set.write("busy", text);
        if i % 3 != 0 {
            set.event(IndexEvent::Modified(set.root.join("busy")));
        }
        std::thread::sleep(Duration::from_millis(i % 13));
        set.loses_nothing("needle");
        set.loses_nothing("haystack");
    }
    set.settle("needle");
    set.settle("haystack");
}

#[test]
fn what_is_ignored_follows_its_files_at_any_depth() {
    let set = Set::ready(|root| {
        fs::create_dir_all(root.join(".git/info")).unwrap();
        write(root, "a/b/kept.txt", b"needle");
        write(root, "a/b/made.log", b"needle");
        write(root, "a/other.log", b"needle");
    });
    let all = ["a/b/kept.txt", "a/b/made.log", "a/other.log"];
    assert_eq!(set.settle("needle").files, all);
    let change = |path: &str, text: Option<&str>| {
        match text {
            Some(text) => set.write(path, text),
            None => fs::remove_file(set.root.join(path)).unwrap(),
        }
        // Right after, told or not.
        set.loses_nothing("needle");
        set.event(IndexEvent::Modified(set.root.join(path)));
        set.settle("needle").files
    };
    for file in [
        ".gitignore",
        "a/.gitignore",
        "a/b/.gitignore",
        ".ignore",
        "a/b/.ignore",
        ".rgignore",
        "a/.rgignore",
    ] {
        assert!(
            !change(file, Some("*.log\n")).contains(&all[1].to_owned()),
            "{file}"
        );
        assert!(
            change(file, Some("*.tmp\n")).contains(&all[1].to_owned()),
            "{file}"
        );
        change(file, Some("made.log\n"));
        assert!(change(file, None).contains(&all[1].to_owned()), "{file}");
    }
    assert!(!change(".git/info/exclude", Some("made.log\n")).contains(&all[1].to_owned()));
    // What's ignored is out of the index too, once its folder is listed again.
    let until = Instant::now() + Duration::from_secs(10);
    while set
        .index
        .inner
        .read_published()
        .held
        .contains_key(&set.root.join(all[1]))
    {
        assert!(Instant::now() < until, "still held");
        std::thread::sleep(Duration::from_millis(20));
    }
    // Let back in by a file that comes before git's.
    assert!(change(".ignore", Some("!made.log\n")).contains(&all[1].to_owned()));
    assert!(!change(".rgignore", Some("made.log\n")).contains(&all[1].to_owned()));
    assert!(change(".rgignore", None).contains(&all[1].to_owned()));
    assert!(!change(".ignore", None).contains(&all[1].to_owned()));
    assert!(change(".git/info/exclude", Some("")).contains(&all[1].to_owned()));
}

#[test]
fn size_and_kind_changing_keep_a_file_in_the_answer() {
    let set = Set::new(quick(), |root| {
        write(root, "grows", b"needle");
        write(root, "binary", b"needle\0\0\0");
    });
    set.cfg.blocking_write().code.max_file_bytes = 100;
    set.settle_with_unread(&[]);
    assert!(set.ask("needle").files == ["grows"]);
    // Over the limit: not looked up, so named.
    set.write("grows", &"needle ".repeat(40));
    set.event(IndexEvent::Modified(set.root.join("grows")));
    set.settle_with_unread(&["grows"]);
    set.write("grows", "needle again");
    set.settle("needle");
    set.write("binary", "now text with a needle");
    set.loses_nothing("needle");
    assert_eq!(set.settle("needle").files, ["binary", "grows"]);
}

impl Set {
    fn settle_with_unread(&self, unread: &[&str]) {
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            let answer = self.loses_nothing("needle");
            if answer.state == CodeState::Ready && answer.unread == unread {
                return;
            }
            assert!(Instant::now() < until, "{answer:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

#[test]
fn a_restart_reads_what_changed_while_it_was_off() {
    let mut set = Set::ready(|root| {
        write(root, "stays", b"needle");
        write(root, "changes", b"haystack");
        write(root, "goes", b"needle");
    });
    set.index.stop();
    set.write("changes", "a needle");
    set.write("comes", "needle");
    fs::remove_file(set.root.join("goes")).unwrap();
    set.index = CodeIndex::start(Arc::clone(&set.cfg), quick());
    let until = Instant::now() + Duration::from_secs(10);
    while set.loses_nothing("needle").state != CodeState::Ready {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(5));
    }
    set.settle("needle");
    assert_eq!(set.held(), 3);
    set.restart();
    set.settle("needle");
}

#[test]
fn a_crash_before_a_commit_loses_nothing() {
    let timing = Timing {
        commit_after: Duration::from_secs(3600),
        ..quick()
    };
    let set = Set::new(timing, |root| write(root, "a", b"haystack"));
    let ready = |index: &Set| {
        let until = Instant::now() + Duration::from_secs(20);
        while index.ask("needle").state != CodeState::Ready {
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    ready(&set);
    set.write("a", "a needle");
    set.write("b", "needle");
    set.event(IndexEvent::Modified(set.root.join("a")));
    set.event(IndexEvent::Created(set.root.join("b")));
    // Read and written, not committed.
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(set.loses_nothing("needle").unread, ["a", "b"]);
    // What's on the disk now is what a crash would leave.
    let left = set.data.with_file_name("left");
    fs::create_dir_all(left.join(DIR)).unwrap();
    for entry in fs::read_dir(set.data.join(DIR)).unwrap().flatten() {
        if !entry.file_name().to_string_lossy().ends_with(".lock") {
            // One the index's own clean-up takes away meanwhile isn't left either.
            match fs::copy(entry.path(), left.join(DIR).join(entry.file_name())) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                copied => drop(copied.unwrap()),
            }
        }
    }
    let cfg = Arc::new(RwLock::new(config(&left, &[&set.root])));
    let after = CodeIndex::start(Arc::clone(&cfg), quick());
    let question = Question {
        folder: set.root.clone(),
        all_of: vec!["nee".into()],
        any_of: Vec::new(),
        hidden: true,
    };
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        let answer = after.ask(&question, &AtomicBool::new(false)).unwrap();
        if answer.state == CodeState::Ready {
            let mut named = [answer.files.clone(), answer.unread.clone()].concat();
            named.sort();
            assert_eq!(named, ["a", "b"], "{answer:?}");
            if answer.unread.is_empty() {
                break;
            }
        }
        assert!(Instant::now() < until, "{answer:?}");
        std::thread::sleep(Duration::from_millis(10));
    }
    after.stop();
}

#[test]
fn a_damaged_or_deleted_index_is_made_again() {
    let mut set = Set::ready(|root| write(root, "a", b"needle"));
    let dir = set.data.join(DIR);
    for damage in ["meta.json", "format"] {
        set.index.stop();
        fs::write(dir.join(damage), "nonsense").unwrap();
        set.restart();
        set.settle("needle");
    }
    set.index.stop();
    for entry in fs::read_dir(&dir).unwrap().flatten() {
        if entry.path().extension().is_some_and(|e| e == "store") {
            fs::write(entry.path(), "nonsense").unwrap();
        }
    }
    set.restart();
    set.settle("needle");
    // Deleted while it runs.
    super::store::Store::delete(&dir).unwrap();
    let until = Instant::now() + Duration::from_secs(10);
    while !dir.join("meta.json").exists() {
        assert!(Instant::now() < until);
        set.loses_nothing("needle");
        std::thread::sleep(Duration::from_millis(20));
    }
    set.settle("needle");
    // And with a change to write before that's noticed.
    for n in 0..5 {
        let name = format!("b{n}");
        set.write(&name, "needle");
        set.event(IndexEvent::Created(set.root.join(&name)));
        fs::remove_dir_all(&dir).unwrap_or_default();
        set.settle("needle");
    }
}

#[test]
fn an_index_still_being_written_is_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let index = dir.path().join(DIR);
    fs::create_dir(&index).unwrap();
    let to = index.clone();
    let writer = std::thread::spawn(move || {
        let until = Instant::now() + Duration::from_millis(300);
        let mut n = 0;
        while Instant::now() < until {
            n += 1;
            // Put back as long as it's there, as a merge that ends late does.
            let _ = fs::write(to.join(n.to_string()), "x");
        }
    });
    super::store::Store::delete(&index).unwrap();
    writer.join().unwrap();
    assert!(!index.exists());
}

#[test]
fn removing_a_folder_removes_its_entries_but_those_of_another() {
    let set = Set::ready(|root| {
        write(root, "outer", b"needle");
        write(root, "in/inner", b"needle");
    });
    let inner = set.root.join("in");
    set.cfg.blocking_write().code.folders.push(inner.clone());
    set.settle("needle");
    assert_eq!(set.held(), 2);
    let listed = set.index.folders();
    assert_eq!(listed.len(), 2);
    assert_eq!((listed[0].files, listed[1].files), (2, 1));
    assert_eq!(listed[0].state, CodeState::Ready);
    assert!(listed[0].disk_bytes > 0 && listed[0].bytes == 12);

    set.cfg.blocking_write().code.folders.remove(0);
    let until = Instant::now() + Duration::from_secs(10);
    while set.held() != 1 {
        assert!(Instant::now() < until, "{}", set.held());
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(set.ask("needle").state, CodeState::NotIndexed);
    assert_eq!(set.ask_in(&inner, "needle", true).files, ["inner"]);

    set.cfg.blocking_write().code.folders.clear();
    while set.data.join(DIR).exists() {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(set.held(), 0);
    assert_eq!(
        set.ask_in(&inner, "needle", true).state,
        CodeState::NotIndexed
    );
}

#[test]
fn nothing_is_made_on_the_disk_without_a_code_folder() {
    let dir = tempfile::tempdir().unwrap();
    let data = resolve(dir.path()).unwrap();
    let cfg = Arc::new(RwLock::new(config(&data, &[])));
    let index = CodeIndex::start(cfg, quick());
    index.events(&[IndexEvent::Created(data.join("x"))]);
    std::thread::sleep(Duration::from_millis(100));
    index.stop();
    assert!(!data.join(DIR).exists());
}

#[test]
fn a_folder_that_is_gone_is_offline_and_keeps_its_entries() {
    let set = Set::ready(|root| write(root, "a", b"needle"));
    let away = set.root.with_file_name("away");
    fs::rename(&set.root, &away).unwrap();
    assert_eq!(set.ask("needle").state, CodeState::Offline);
    set.event(IndexEvent::Deleted(set.root.clone()));
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(set.index.folders()[0].state, CodeState::Offline);
    fs::rename(&away, &set.root).unwrap();
    set.settle("needle");
}

#[test]
fn excluded_folders_are_named_and_not_opened() {
    let set = Set::new(quick(), |root| {
        write(root, "a", b"needle");
        write(root, "private/secret", b"needle");
        write(root, "also.key", b"needle");
    });
    set.settle("needle");
    assert_eq!(set.held(), 3);
    set.cfg.blocking_write().exclusions.path_patterns =
        vec!["**/private".into(), "**/*.key".into()];
    let until = Instant::now() + Duration::from_secs(10);
    while set.held() != 1 {
        assert!(Instant::now() < until, "{}", set.held());
        std::thread::sleep(Duration::from_millis(20));
    }
    let answer = set.loses_nothing("needle");
    assert_eq!(answer.files, ["a"]);
    assert_eq!(answer.unread, ["also.key"]);
    assert_eq!(answer.unread_folders, ["private"]);
    assert_eq!(
        set.ask_in(&set.root.join("private"), "needle", true).state,
        CodeState::NotIndexed
    );
}

#[cfg(unix)]
#[test]
fn what_cant_be_read_is_named_and_links_are_not_followed() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let set = Set::new(quick(), |root| {
        write(root, "locked", b"needle");
        write(root, "shut/in", b"needle");
        write(root, "open", b"needle");
        symlink(root.join("open"), root.join("link")).unwrap();
        fs::set_permissions(root.join("locked"), fs::Permissions::from_mode(0o0)).unwrap();
        fs::set_permissions(root.join("shut"), fs::Permissions::from_mode(0o0)).unwrap();
    });
    // The administrator reads them all the same.
    let root_user = fs::read(set.root.join("locked")).is_ok();
    let until = Instant::now() + Duration::from_secs(20);
    if !root_user {
        loop {
            let answer = set.ask("needle");
            if answer.state == CodeState::Ready && answer.files == ["open"] {
                assert_eq!(answer.unread, ["locked"]);
                assert_eq!(answer.unread_folders, ["shut"]);
                break;
            }
            assert!(Instant::now() < until, "{answer:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    fs::set_permissions(set.root.join("shut"), fs::Permissions::from_mode(0o755)).unwrap();
}
