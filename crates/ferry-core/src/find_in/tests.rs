use super::*;
use std::path::PathBuf;

/// A scratch folder, removed when dropped.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Folder {
        let dir = std::env::temp_dir().join(format!("ferry-findin-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Folder(dir)
    }

    fn write(&self, file: &str, data: impl AsRef<[u8]>) {
        let p = self.0.join(file);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, data).unwrap();
    }

    fn path(&self) -> String {
        platform::app_path(&self.0)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn ask(text: &str) -> Ask {
    Ask {
        text: text.into(),
        ..Ask::default()
    }
}

fn options() -> walk::Options {
    walk::Options {
        hidden: false,
        ignore_rules: true,
        skip: walk::SKIPPED,
        max_files: walk::MOST_FILES,
        follow_links: false,
    }
}

fn find_with(
    root: &str,
    ask: &Ask,
    unsaved: &HashMap<String, Unsaved>,
    options: walk::Options,
) -> (Vec<Found>, Done) {
    let out = Mutex::new(vec![]);
    let done = in_folder(
        root,
        options,
        unsaved,
        &Query::new(ask).unwrap(),
        &AtomicBool::new(false),
        &|f| out.lock().unwrap().push(f),
    )
    .unwrap();
    let mut out = out.into_inner().unwrap();
    out.sort_by(|a, b| a.path.cmp(&b.path));
    (out, done)
}

fn find(root: &str, ask: &Ask) -> (Vec<Found>, Done) {
    find_with(root, ask, &HashMap::new(), options())
}

/// Each match as "path:line:from-to", lines from 1.
fn places(found: &[Found]) -> Vec<String> {
    found
        .iter()
        .flat_map(|f| {
            f.lines.iter().flat_map(move |l| {
                l.matches.iter().map(move |m| {
                    format!(
                        "{}:{}:{}-{}",
                        f.path,
                        l.number + 1,
                        m.cols.start,
                        m.cols.end
                    )
                })
            })
        })
        .collect()
}

#[test]
fn case_words_and_expressions() {
    let f = Folder::new("options");
    f.write("a.txt", "Cat concat CAT\ncat_1 cat.\nÉTÉ été\n");
    let root = f.path();
    let all = |a: &Ask| places(&find(&root, a).0);
    assert_eq!(
        all(&ask("cat")),
        [
            "a.txt:1:0-3",
            "a.txt:1:7-10",
            "a.txt:1:11-14",
            "a.txt:2:0-3",
            "a.txt:2:6-9"
        ]
    );
    let mut a = ask("cat");
    a.opts.case = true;
    assert_eq!(all(&a), ["a.txt:1:7-10", "a.txt:2:0-3", "a.txt:2:6-9"]);
    a.opts.word = true;
    assert_eq!(all(&a), ["a.txt:2:6-9"]);
    // Beyond ASCII.
    assert_eq!(all(&ask("été")), ["a.txt:3:0-5", "a.txt:3:6-11"]);
    let mut a = ask("^cat|T$");
    a.opts.regex = true;
    assert_eq!(all(&a), ["a.txt:1:0-3", "a.txt:1:13-14", "a.txt:2:0-3"]);
    // Plain text is not an expression.
    assert_eq!(all(&ask("t.")), ["a.txt:2:8-10"]);
}

#[test]
fn empty_matches_and_bad_asks() {
    let f = Folder::new("empty");
    f.write("a.txt", "aaa\nbbb\n");
    let mut a = ask("x*");
    a.opts.regex = true;
    assert!(find(&f.path(), &a).0.is_empty());
    a.text = "b*".into();
    assert_eq!(places(&find(&f.path(), &a).0), ["a.txt:2:0-3"]);

    let mut a = ask("(");
    a.opts.regex = true;
    let why = Query::new(&a).unwrap_err();
    assert!(
        why.starts_with("That regular expression doesn't work:"),
        "{why}"
    );
    a.text = r"a\nb".into();
    assert!(Query::new(&a).unwrap_err().contains("one line"));
    a.text = r"a[^\n]b".into();
    assert!(Query::new(&a).is_ok());
    a.text = r"a\\nb".into();
    assert!(Query::new(&a).is_ok());
    assert!(Query::new(&ask("a\nb")).is_err());
    assert!(Query::new(&ask("")).is_err());
    let mut a = ask("a");
    a.include = "[".into();
    assert!(Query::new(&a).unwrap_err().contains("isn't a name"));
}

#[test]
fn line_ends_and_byte_ranges() {
    let f = Folder::new("lines");
    f.write("crlf.txt", "one\r\ntwo x\r\nx\r\n");
    f.write("cr.txt", "a\rx\r");
    f.write("bom.txt", "\u{feff}x é x\n");
    let (found, _) = find(&f.path(), &ask("x"));
    assert_eq!(
        places(&found),
        [
            "bom.txt:1:0-1",
            "bom.txt:1:5-6",
            "cr.txt:2:0-1",
            "crlf.txt:2:4-5",
            "crlf.txt:3:0-1"
        ]
    );
    // The bytes count the mark and the line ends.
    let bytes: Vec<_> = found
        .iter()
        .flat_map(|f| f.lines.iter().flat_map(|l| &l.matches))
        .map(|m| m.bytes.clone())
        .collect();
    assert_eq!(bytes, [3..4, 8..9, 2..3, 9..10, 12..13]);
    let mut a = ask("x$");
    a.opts.regex = true;
    assert_eq!(places(&find(&f.path(), &a).0).len(), 4);
}

#[test]
fn encodings_binaries_and_big_files() {
    let f = Folder::new("encodings");
    let text = "hello needle\r\nand more words here\r\n";
    let utf16: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let marked: Vec<u8> = [0xFF, 0xFE].into_iter().chain(utf16.clone()).collect();
    let big: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
    f.write("le.txt", &utf16);
    f.write("marked.txt", marked);
    f.write("be.txt", big);
    f.write("latin.txt", b"caf\xe9 needle\n");
    f.write("binary.bin", b"needle\0\x01\x02\x03\0\0");
    f.write("edge.txt", {
        let mut v = b"needle\n".to_vec();
        v.resize(TOO_BIG as usize, b'a');
        v
    });
    f.write("big.txt", {
        let mut v = b"needle\n".to_vec();
        v.resize(TOO_BIG as usize + 1, b'a');
        v
    });
    let (found, done) = find(&f.path(), &ask("needle"));
    let seen: Vec<_> = found.iter().map(|f| (&*f.path, f.encoding)).collect();
    assert_eq!(
        seen,
        [
            ("be.txt", Encoding::Utf16Be),
            ("edge.txt", Encoding::Utf8),
            ("latin.txt", Encoding::Latin1),
            ("le.txt", Encoding::Utf16Le),
            ("marked.txt", Encoding::Utf16Le),
        ]
    );
    assert_eq!((done.files, done.big, done.binary), (5, 1, 1));
    // The columns are the decoded line's.
    assert_eq!(found[0].lines[0].matches[0].cols, 6..12);
    assert_eq!(found[2].lines[0].shown, "café needle");
    assert_eq!(found[2].stamp.size, 12);
    assert!(found[2].stamp.modified.is_some());
}

#[test]
fn a_match_far_into_a_file_and_a_long_line() {
    let f = Folder::new("long");
    // Across where a read in pieces would cut.
    let mut text = "a".repeat(65_534);
    text.push_str("needle");
    text.push_str(&"é".repeat(1_000));
    f.write("a.txt", &text);
    f.write("b.txt", "\t\t  needle\there\n");
    let (found, _) = find(&f.path(), &ask("needle"));
    let l = &found[0].lines[0];
    assert_eq!(l.matches[0].cols, 65_534..65_540);
    assert_eq!(l.matches[0].bytes, 65_534..65_540);
    assert!(l.shown.len() <= SHOWN + 6, "{}", l.shown.len());
    assert!(l.shown.starts_with('…') && l.shown.ends_with('…'));
    assert_eq!(&l.shown[l.marks[0].clone()], "needle");
    let l = &found[1].lines[0];
    assert_eq!(l.shown, "needle here");
    assert_eq!(
        (l.marks[0].clone(), l.matches[0].cols.clone()),
        (0..6, 4..10)
    );
}

#[test]
fn names_to_include_and_leave_out() {
    let f = Folder::new("names");
    for p in [
        "a.rs",
        "a.txt",
        "src/b.RS",
        "src/deep/c.rs",
        "docs/d.md",
        "other/src/e.md",
    ] {
        f.write(p, "x");
    }
    let root = f.path();
    let got = |include: &str, exclude: &str| {
        let mut a = ask("x");
        (a.include, a.exclude) = (include.into(), exclude.into());
        let found = find(&root, &a).0;
        found.into_iter().map(|f| f.path).collect::<Vec<_>>()
    };
    assert_eq!(got("*.rs", ""), ["a.rs", "src/b.RS", "src/deep/c.rs"]);
    assert_eq!(
        got("src", ""),
        ["other/src/e.md", "src/b.RS", "src/deep/c.rs"]
    );
    assert_eq!(got("src/", "deep"), ["other/src/e.md", "src/b.RS"]);
    assert_eq!(got("/src", ""), ["src/b.RS", "src/deep/c.rs"]);
    assert_eq!(got("docs/*.md, a.txt", ""), ["a.txt", "docs/d.md"]);
    assert_eq!(got("*.{md,txt}", "docs"), ["a.txt", "other/src/e.md"]);
    assert_eq!(got("", "*.rs, *.md"), ["a.txt"]);
    assert_eq!(got(" , ", "").len(), 6);
}

#[test]
fn ignored_files_and_unsaved_tabs() {
    let f = Folder::new("ignored");
    f.write(".git/HEAD", "needle");
    f.write(".gitignore", "out/\n");
    f.write("out/a.txt", "needle");
    f.write("node_modules/m.js", "needle");
    f.write("a.txt", "needle");
    f.write("b.txt", "nothing");
    let root = f.path();
    let paths = |found: Vec<Found>| found.into_iter().map(|f| f.path).collect::<Vec<_>>();
    assert_eq!(paths(find(&root, &ask("needle")).0), ["a.txt"]);
    let all = walk::Options {
        ignore_rules: false,
        skip: &[".git"],
        ..options()
    };
    let found = find_with(&root, &ask("needle"), &HashMap::new(), all).0;
    assert_eq!(paths(found), ["a.txt", "node_modules/m.js", "out/a.txt"]);

    // As on screen, not as on the disk.
    let unsaved = HashMap::from([
        (
            "a.txt".to_string(),
            Unsaved {
                text: "gone".into(),
                encoding: Encoding::Utf8,
            },
        ),
        (
            "b.txt".to_string(),
            Unsaved {
                text: "one\r\nneedle typed".into(),
                encoding: Encoding::Utf16Le,
            },
        ),
    ]);
    let (found, _) = find_with(&root, &ask("needle"), &unsaved, options());
    assert_eq!(places(&found), ["b.txt:2:0-6"]);
    assert!(found[0].unsaved);
    assert_eq!(found[0].encoding, Encoding::Utf16Le);
    assert_eq!(found[0].stamp.size, 7);
}

#[test]
fn stops_at_the_limits_and_when_told() {
    let f = Folder::new("limits");
    for i in 0..12 {
        f.write(&format!("{i:02}.txt"), "x\n".repeat(1_000));
    }
    let (found, done) = find(&f.path(), &ask("x"));
    let lines: usize = found.iter().map(|f| f.lines.len()).sum();
    assert_eq!((lines, done.full, done.limited), (MOST_LINES, true, false));

    // Exactly the limit is not more than it.
    let f = Folder::new("exact");
    f.write("a.txt", "x\n".repeat(MOST_LINES));
    assert!(!find(&f.path(), &ask("x")).1.full);
    f.write("a.txt", "x\n".repeat(MOST_LINES + 1));
    assert!(find(&f.path(), &ask("x")).1.full);

    let f = Folder::new("matches");
    f.write("a.txt", "x".repeat(MOST_MATCHES + 10));
    let (found, done) = find(&f.path(), &ask("x"));
    assert_eq!(found[0].lines[0].matches.len(), MOST_MATCHES);
    assert!(done.full);

    // The walk's own limit is said.
    let f = Folder::new("walk");
    for i in 0..10 {
        f.write(&format!("{i}.txt"), "x");
    }
    let few = walk::Options {
        max_files: 3,
        ..options()
    };
    let (found, done) = find_with(&f.path(), &ask("x"), &HashMap::new(), few);
    assert_eq!((found.len(), done.limited, done.full), (3, true, false));

    // Told to stop: nothing more is passed on.
    let stop = AtomicBool::new(true);
    let done = in_folder(
        &f.path(),
        options(),
        &HashMap::new(),
        &Query::new(&ask("x")).unwrap(),
        &stop,
        &|_| panic!("passed on after the stop"),
    )
    .unwrap();
    assert_eq!(done.files, 0);

    // Stopped by the first result, with more files than threads.
    let f = Folder::new("stop");
    for i in 0..500 {
        f.write(&format!("{i}.txt"), "x");
    }
    let stop = AtomicBool::new(false);
    let seen = AtomicUsize::new(0);
    let done = in_folder(
        &f.path(),
        options(),
        &HashMap::new(),
        &Query::new(&ask("x")).unwrap(),
        &stop,
        &|_| {
            seen.fetch_add(1, Ordering::Relaxed);
            stop.store(true, Ordering::Relaxed);
        },
    )
    .unwrap();
    assert!(done.files < 500 && seen.into_inner() < 500);
}

#[test]
fn a_folder_that_isnt_there() {
    let done = in_folder(
        "/no/such/folder/here",
        options(),
        &HashMap::new(),
        &Query::new(&ask("x")).unwrap(),
        &AtomicBool::new(false),
        &|_| {},
    );
    assert!(done.is_err());
}

#[cfg(unix)]
#[test]
fn links_pipes_and_what_cant_be_read() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let out = Folder::new("outside");
    out.write("secret.txt", "needle");
    let f = Folder::new("special");
    f.write("a.txt", "needle");
    f.write("locked.txt", "needle");
    symlink(out.0.join("secret.txt"), f.0.join("file-link")).unwrap();
    symlink(&out.0, f.0.join("folder-link")).unwrap();
    symlink(&f.0, f.0.join("loop")).unwrap();
    let fifo = std::ffi::CString::new(f.0.join("pipe").as_os_str().as_encoded_bytes()).unwrap();
    // SAFETY: a path ending in a zero byte, in a folder of this test's.
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
    let _socket = std::os::unix::net::UnixListener::bind(f.0.join("sock")).unwrap();
    let locked = f.0.join("locked.txt");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o0)).unwrap();
    let (found, done) = find(&f.path(), &ask("needle"));
    let paths: Vec<_> = found.iter().map(|f| &*f.path).collect();
    // Root reads what has no permissions.
    let root_reads = std::fs::read(&locked).is_ok();
    assert_eq!(done.unreadable, usize::from(!root_reads));
    assert_eq!(paths.len(), 1 + usize::from(root_reads), "{paths:?}");
    assert_eq!(paths[0], "a.txt");

    // Asked for a pipe itself, as a file put in place of one listed: nothing waits.
    let done = search(
        &f.path(),
        ["pipe".to_string(), "file-link".to_string()].into_iter(),
        &HashMap::new(),
        &Query::new(&ask("needle")).unwrap(),
        &AtomicBool::new(false),
        &|_| panic!("read"),
    );
    assert_eq!((done.files, done.unreadable), (0, 2));
}

/// How long it takes: `FERRY_TEST_TREE=/folder cargo test -p ferry-core --release
/// find_in::tests::timing -- --ignored --nocapture` (only reads).
#[test]
#[ignore = "needs FERRY_TEST_TREE"]
fn timing() {
    let root = std::env::var("FERRY_TEST_TREE").expect("FERRY_TEST_TREE names a folder");
    let root = platform::app_path(std::path::Path::new(&root));
    let asks = [
        ("common word", "the", false),
        ("rare word", concat!("Zeit", "geber"), false),
        ("expression", r"fn \w+_test\(", true),
        ("no match", concat!("qzxjv_no_", "such_text"), false),
        ("stops early", "e", false),
    ];
    // Once over to have the files in memory.
    find(&root, &ask(concat!("qzxjv_no_", "such_text")));
    for (what, text, regex) in asks {
        let mut a = ask(text);
        a.opts.regex = regex;
        let mut times = vec![];
        let (mut lines, mut done, mut first) = (0, Done::default(), Duration::MAX);
        for _ in 0..3 {
            let count = AtomicUsize::new(0);
            let at_first = Mutex::new(None);
            let start = std::time::Instant::now();
            done = in_folder(
                &root,
                options(),
                &HashMap::new(),
                &Query::new(&a).unwrap(),
                &AtomicBool::new(false),
                &|f| {
                    at_first.lock().unwrap().get_or_insert(start.elapsed());
                    count.fetch_add(f.lines.len(), Ordering::Relaxed);
                },
            )
            .unwrap();
            times.push(start.elapsed());
            lines = count.into_inner();
            first = first.min(at_first.into_inner().unwrap().unwrap_or(Duration::MAX));
        }
        times.sort();
        println!(
            "{what:12} {text:22} median {:>8.1?} (best {:.1?}), first result {}, {} files, {} bytes, \
             {lines} lines, big {} binary {} unreadable {} cloud {} full {} limited {}",
            times[1],
            times[0],
            if first == Duration::MAX {
                "none".to_string()
            } else {
                format!("{first:.1?}")
            },
            done.files,
            done.bytes,
            done.big,
            done.binary,
            done.unreadable,
            done.cloud,
            done.full,
            done.limited,
        );
    }
}

#[test]
fn stops_at_the_limit_of_text_kept() {
    let folder = Folder::new("text");
    let line = format!("needle{}", " ".repeat(TOO_BIG as usize - 6));
    for i in 0..18 {
        folder.write(&format!("{i}.txt"), &line);
    }
    let (found, done) = find(&folder.path(), &ask("needle"));
    assert!(done.full);
    assert_eq!(found.len(), MOST_TEXT / TOO_BIG as usize);
}
