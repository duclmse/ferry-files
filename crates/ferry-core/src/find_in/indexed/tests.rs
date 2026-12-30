use super::*;
use crate::find::FindOpts;
use std::path::Path;
use std::sync::Mutex;

type Places = Vec<(String, bool, Vec<(usize, String)>)>;

fn search(
    indexed: bool,
    root: &str,
    ask: &Ask,
    hidden: bool,
    unsaved: &HashMap<String, Unsaved>,
) -> (Places, Done) {
    let options = walk::Options {
        hidden,
        ignore_rules: true,
        skip: walk::SKIPPED,
        max_files: walk::MOST_FILES,
        follow_links: false,
    };
    let run = if indexed {
        in_folder_indexed
    } else {
        in_folder
    };
    let found = Mutex::new(Places::new());
    let done = run(
        root,
        options,
        unsaved,
        &Query::new(ask).unwrap(),
        &AtomicBool::new(false),
        &|f| {
            let lines = f.lines.iter().map(|l| (l.number, l.text.to_string()));
            found
                .lock()
                .unwrap()
                .push((f.path, f.unsaved, lines.collect()));
        },
    )
    .unwrap();
    let mut found = found.into_inner().unwrap();
    found.sort();
    (found, done)
}

fn asks() -> Vec<Ask> {
    let plain = |text: &str| Ask {
        text: text.into(),
        ..Ask::default()
    };
    let with = |text: &str, case, word, regex| Ask {
        opts: FindOpts { case, word, regex },
        ..plain(text)
    };
    vec![
        plain("needle"),
        plain("NeedLe"),
        with("Needle", true, false, false),
        with("needle", false, true, false),
        plain("a.b(c"),
        plain("two words"),
        plain("kiss"),
        plain("\u{212a}i\u{17f}s"),
        plain("ΟΔΟΣ"),
        plain("istanbul"),
        plain("İstanbul"),
        plain("café"),
        plain("日本語テキスト"),
        with("^needle", false, false, true),
        with(r"needle$", false, false, true),
        with(r"\bneedle\b", false, false, true),
        with("(haystack|needle) in", false, false, true),
        with(r"need(le)+ \d{2,}", false, false, true),
        with("ne{2}dle", false, false, true),
        with("colou?r", false, false, true),
        with("(?i)NEEDLE", true, false, true),
        with("(?x) nee dle # x", false, false, true),
        with("n[ae]edle", false, false, true),
        with("need.*thread", false, false, true),
        with("xyz*needle|thread", false, false, true),
        with("(needle)?thread", false, false, true),
        plain("nowhere at all"),
        Ask {
            include: "*.rs, sub".into(),
            ..plain("needle")
        },
        Ask {
            exclude: "*.txt".into(),
            ..plain("needle")
        },
        // Documents are read whether the index has the words or not.
        Ask {
            documents: true,
            ..plain("needle")
        },
        // Nothing to look up: read.
        plain("ne"),
        with(r"\w+le", false, false, true),
    ]
}

/// The indexed search finds what reading does, and counts what isn't searched the same.
fn agree(root: &str, unsaved: &HashMap<String, Unsaved>, when: &str) -> usize {
    let mut indexed = 0;
    for hidden in [false, true] {
        for ask in asks() {
            let (plain, p) = search(false, root, &ask, hidden, unsaved);
            let (fast, f) = search(true, root, &ask, hidden, unsaved);
            let what = format!("{when}, hidden {hidden}: {:?}", ask);
            assert_eq!(fast, plain, "{what}");
            assert!(f.files <= p.files, "{what}: {f:?} {p:?}");
            assert_eq!(
                (f.big, f.unreadable, f.cloud, f.unread_folders, f.full),
                (p.big, p.unreadable, p.cloud, p.unread_folders, p.full),
                "{what}"
            );
            if f.how == How::Indexed {
                indexed += 1;
                // With names picked, the index can't say which binary files were among them.
                if ask.include.is_empty() && ask.exclude.is_empty() && !ask.documents {
                    assert_eq!(f.binary, p.binary, "{what}");
                }
            } else {
                assert_eq!(f.how, How::Unasked, "{what}");
            }
        }
    }
    indexed
}

fn write(root: &Path, file: &str, data: impl AsRef<[u8]>) {
    let p = root.join(file);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, data).unwrap();
}

/// cargo test -p ferry-core --features fsd find_in::indexed -- --ignored --nocapture
#[test]
#[ignore = "builds and runs fsd"]
fn an_indexed_search_finds_what_reading_does() {
    let fsd = crate::fsd::scratch::Scratch::start(|root| {
        let w = |file: &str, data: &[u8]| write(root, file, data);
        // A git project, so git's rules apply too.
        w(".git/HEAD", b"ref: refs/heads/main\n");
        w(".git/info/exclude", b"excluded.txt\n");
        w(".gitignore", b"ignored.txt\nout/\nback.txt\n");
        w(".ignore", b"kept-out.txt\n!back.txt\nboth.txt\n");
        w(".rgignore", b"!both.txt\nrg.txt\n");
        for name in ["back.txt", "kept-out.txt", "both.txt", "rg.txt"] {
            w(name, b"needle by an ignore file\n");
        }
        w(
            "a.txt",
            b"a needle in a haystack\nNeedle 42\na.b(c two words\n",
        );
        w(
            "src/main.rs",
            b"fn needle() {}\r\nneedlele 123\r\ncolor colour\r\n",
        );
        w(
            "src/sub/deep.rs",
            b"let thread = needle;\nneedthread needlethread\n",
        );
        w("case.txt", "KISS \u{212a}\u{131} ki\u{17f}s οδός οδοσ ΟΔΟΣ οδος İSTANBUL Istanbul CAFÉ\n日本語テキスト".as_bytes());
        w("bom.txt", "\u{feff}needle at the start\r".as_bytes());
        let utf16: Vec<u8> = [0xff, 0xfe]
            .into_iter()
            .chain(
                "a needle in UTF-16\ncafé\n"
                    .encode_utf16()
                    .flat_map(u16::to_le_bytes),
            )
            .collect();
        w("utf16.txt", &utf16);
        w("latin1.txt", b"caf\xe9 needle\n");
        w("other.txt", b"nothing here but thread\n");
        w("binary.bin", b"needle\0\0\0\x01\x02");
        w(
            "docs/deep/book.epub",
            &crate::preview::peek::tests::book_with(
                "<html><body><p>A needle in a book</p></body></html>",
            ),
        );
        w("docs/not-one.docx", b"a needle in plain text\n");
        w("docs/broken.xlsx", b"PK\x03\x04\0\0needle\0");
        let mut big = b"needle\n".to_vec();
        big.resize(TOO_BIG as usize + 10, b'x');
        w("big.txt", &big);
        w(".hidden/h.txt", b"hidden needle\n");
        w(".env", b"needle=1\n");
        w("ignored.txt", b"ignored needle\n");
        w("excluded.txt", b"excluded needle\n");
        w("global.log", b"globally ignored needle\n");
        w("out/o.txt", b"needle\n");
        w("node_modules/m.js", b"needle\n");
        w("target/t.txt", b"needle\n");
        // A project of its own inside, with its own rules.
        w("nested/.git/HEAD", b"ref: refs/heads/main\n");
        w("nested/.gitignore", b"*.tmp\n!global.log\n");
        w("nested/x.tmp", b"needle\n");
        w("nested/kept.txt", b"needle\n");
        w("nested/global.log", b"let back in: needle\n");
        #[cfg(unix)]
        std::os::unix::fs::symlink("a.txt", root.join("link.txt")).unwrap();
    });
    // The user's own ignore list, which fsd doesn't read: a scratch one, for this process.
    let home = fsd.dir.path().join("home");
    write(&home, ".config/git/ignore", "global.log\n");
    // SAFETY: an ignored test that's named to run, holding the scratch fsd's lock.
    unsafe {
        std::env::set_var("HOME", &home);
        std::env::set_var("XDG_CONFIG_HOME", home.join(".config"));
    }
    let root = fsd.root.clone();
    let path = platform::app_path(&root);
    let none = HashMap::new();

    fsd.wait("answer", &|| {
        fsd::code::folders().is_ok_and(|f| f.is_some())
    });
    // Not a code folder yet.
    let (_, done) = search(true, &path, &asks()[0], false, &none);
    assert_eq!(done.how, How::Read(CodeState::NotIndexed));
    let of = fsd::code::of(&path).unwrap();
    assert_eq!((of.folder, of.watched), (None, true));
    let outside = fsd::code::of(&platform::app_path(fsd.dir.path())).unwrap();
    assert_eq!((outside.folder, outside.watched), (None, false));

    fsd::code::add(&path, false).unwrap();
    let listed = || fsd::code::folders().unwrap().unwrap();
    fsd.wait("read the code folder", &|| {
        listed()[0].state == CodeState::Ready && listed()[0].files >= 15
    });
    assert_eq!(listed()[0].path, path);
    assert_eq!(
        fsd::code::of(&format!("{path}/src"))
            .unwrap()
            .folder
            .unwrap()
            .path,
        path
    );
    // Files are indexed once unchanged for a few seconds: until then they're read.
    let rare = Ask {
        text: "haystack".into(),
        ..Ask::default()
    };
    fsd.wait("narrow a search", &|| {
        let done = search(true, &path, &rare, false, &none).1;
        done.how == How::Indexed && done.files <= 2
    });
    let indexed = agree(&path, &none, "as made");
    assert!(indexed > 40, "{indexed}");
    agree(&format!("{path}/src"), &none, "a folder within");
    agree(&format!("{path}/nested"), &none, "a project within");

    // A tab's text not saved: searched though the file holds nothing of it, or isn't found
    // though the file does.
    let unsaved: HashMap<String, Unsaved> = [
        ("other.txt", "now a needle in a haystack, not saved\n"),
        ("a.txt", "none\n"),
    ]
    .map(|(path, text)| {
        let u = Unsaved {
            text: text.into(),
            encoding: Encoding::Utf8,
        };
        (path.to_string(), u)
    })
    .into();
    agree(&path, &unsaved, "with unsaved tabs");
    let (found, done) = search(true, &path, &rare, false, &unsaved);
    assert_eq!(done.how, How::Indexed);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!((found[0].0.as_str(), found[0].1), ("other.txt", true));

    // Changes, asked about at once and again when the index has them.
    write(&root, "other.txt", "a needle in the haystack now\n");
    write(&root, "a.txt", "gone\n");
    write(&root, "new/fresh.txt", "a fresh needle\n");
    agree(&path, &none, "just edited");
    std::fs::rename(root.join("src"), root.join("moved")).unwrap();
    std::fs::rename(root.join("case.txt"), root.join("renamed.txt")).unwrap();
    agree(&path, &none, "just renamed");
    std::fs::remove_file(root.join("bom.txt")).unwrap();
    std::fs::remove_dir_all(root.join("new")).unwrap();
    agree(&path, &none, "just deleted");
    write(&root, ".gitignore", "other.txt\n");
    agree(&path, &none, "the ignore file just changed");
    write(&root, ".ignore", "!back.txt\nmoved/\n");
    agree(&path, &none, "the .ignore just changed");
    fsd.wait("index the changes", &|| {
        let done = search(true, &path, &rare, false, &none).1;
        done.how == How::Indexed && done.files <= 2
    });
    agree(&path, &none, "once indexed again");

    // A folder nobody may open.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let locked = root.join("locked");
        write(&root, "locked/l.txt", "needle\n");
        let mode = |m| std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(m));
        mode(0o000).unwrap();
        std::thread::sleep(Duration::from_secs(5));
        let (_, done) = search(true, &path, &asks()[0], false, &none);
        assert_eq!((done.how, done.unread_folders), (How::Indexed, 1));
        agree(&path, &none, "with a folder that can't be opened");
        mode(0o755).unwrap();
    }

    fsd::code::remove(&path).unwrap();
    let (_, done) = search(true, &path, &rare, false, &none);
    assert_eq!(done.how, How::Read(CodeState::NotIndexed));
    // Outside every watch path: watched first, when that's been agreed to.
    let beside = fsd.dir.path().join("beside");
    write(&beside, "b.txt", "needle\n");
    let beside = platform::app_path(&beside);
    let refused = fsd::code::add(&beside, false).unwrap_err();
    assert!(refused.contains("NOT_WATCHED"), "{refused}");
    let folders = fsd::code::add(&beside, true).unwrap();
    assert_eq!(folders.len(), 1);
    assert!(fsd::code::of(&beside).unwrap().watched);

    // An fsd that takes a question and never answers: the search gives up and reads.
    #[cfg(unix)]
    {
        let silent = fsd.dir.path().join("silent.sock");
        let _listener = std::os::unix::net::UnixListener::bind(&silent).unwrap();
        // SAFETY: as above.
        unsafe { std::env::set_var("FERRY_FSD_IPC", &silent) };
        let started = std::time::Instant::now();
        let (found, done) = search(true, &path, &asks()[0], false, &none);
        let took = started.elapsed();
        assert_eq!(done.how, How::NoAnswer);
        assert!(!found.is_empty());
        assert!(took < Duration::from_secs(6), "{took:?}");
        // Stop, while it's still being asked.
        let stop = AtomicBool::new(false);
        let started = std::time::Instant::now();
        std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(Duration::from_millis(200));
                stop.store(true, Ordering::Relaxed);
            });
            let query = Query::new(&rare).unwrap();
            in_folder_indexed(
                &path,
                walk::Options::quick(false),
                &none,
                &query,
                &stop,
                &|_| {},
            )
            .unwrap();
            let options = walk::Options {
                ignore_rules: true,
                follow_links: false,
                ..walk::Options::quick(false)
            };
            in_folder_indexed(&path, options, &none, &query, &stop, &|_| {}).unwrap();
        });
        assert!(started.elapsed() < Duration::from_secs(2));
    }
}
