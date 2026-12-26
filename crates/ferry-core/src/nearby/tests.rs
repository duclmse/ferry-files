use super::*;
use std::path::Path;
use std::sync::mpsc;

struct End {
    n: Nearby,
    events: Mutex<mpsc::Receiver<Event>>,
    dir: tempfile::TempDir,
}

fn end() -> End {
    let dir = tempfile::tempdir().unwrap();
    let (tx, events) = mpsc::channel();
    let pc = Arc::new(Device::new(Box::new(crate::local::Local)));
    let tx = Mutex::new(tx);
    let n = Nearby::open(dir.path().join("state"), pc, move |e| {
        let _ = hold(&tx).send(e);
    })
    .unwrap();
    std::fs::create_dir_all(dir.path().join("in")).unwrap();
    End {
        n,
        events: Mutex::new(events),
        dir,
    }
}

impl End {
    fn at(&self) -> Vec<SocketAddr> {
        let port = hold(&self.n.0.port).as_ref().unwrap().number;
        vec![SocketAddr::from((Ipv4Addr::LOCALHOST, port))]
    }

    fn print(&self) -> Print {
        self.n.0.me().print()
    }

    fn found(&self) -> Found {
        Found {
            id: short(&self.print()),
            name: "x".into(),
            at: self.at(),
        }
    }

    fn inbox(&self) -> std::path::PathBuf {
        self.dir.path().join("in")
    }

    fn next(&self) -> Event {
        loop {
            match hold(&self.events)
                .recv_timeout(Duration::from_secs(20))
                .unwrap()
            {
                Event::Changed => {}
                e => return e,
            }
        }
    }

    fn code(&self) -> (String, Sender<bool>) {
        match self.next() {
            Event::Pairing { code, answer, .. } => (code, answer),
            _ => panic!("no code"),
        }
    }

    /// Says yes to the next offer, into the folder "in".
    fn take(&self, stop: Arc<AtomicBool>) {
        let Event::Offer { answer, .. } = self.next() else {
            panic!("no offer")
        };
        let to = platform::app_path(&self.inbox());
        let emit = Box::new(|_| ());
        answer
            .send(Take {
                job: 7,
                to,
                emit,
                stop,
            })
            .unwrap();
    }

    fn report(&self) -> Report {
        match self.next() {
            Event::Received { job: 7, report, .. } => report,
            _ => panic!("no report"),
        }
    }

    fn send(&self, to: &End, paths: &[&Path]) -> Result<Sent, String> {
        self.send_until(to, paths, Arc::new(AtomicBool::new(false)))
    }

    fn send_until(&self, to: &End, paths: &[&Path], stop: Arc<AtomicBool>) -> Result<Sent, String> {
        let paths: Vec<String> = paths.iter().map(|p| platform::app_path(p)).collect();
        let who = Paired {
            print: hex::encode(to.print()),
            name: "to".into(),
        };
        let i = &self.n.0;
        i.send(&who, &to.at(), &i.pc, &paths, |_| (), stop)
    }
}

fn never() -> Arc<AtomicBool> {
    Arc::new(AtomicBool::new(false))
}

/// Two that know each other, the second receiving.
fn pair_of() -> (End, End) {
    let (a, b) = (end(), end());
    hold(&a.n.0.state).pair(&b.print(), "b").unwrap();
    hold(&b.n.0.state).pair(&a.print(), "a").unwrap();
    b.n.set_receiving(true).unwrap();
    (a, b)
}

fn pairing(a_says: bool, b_says: bool) -> (End, End, Result<String, String>) {
    let (a, b) = (end(), end());
    b.n.set_pairing(true);
    b.n.start().unwrap();
    let r = std::thread::scope(|s| {
        let r = s.spawn(|| a.n.pair(&b.found(), never()));
        let (one, a_answer) = a.code();
        let (two, b_answer) = b.code();
        assert_eq!(one, two);
        a_answer.send(a_says).unwrap();
        b_answer.send(b_says).unwrap();
        r.join().unwrap()
    });
    assert!(matches!(b.next(), Event::Paired(p) if p.is_ok() == r.is_ok()));
    (a, b, r)
}

#[test]
fn both_must_say_the_code_is_the_same() {
    let (a, b, r) = pairing(true, true);
    r.unwrap();
    assert!(hold(&a.n.0.state).knows(&b.print()).is_some());
    assert!(hold(&b.n.0.state).knows(&a.print()).is_some());
    for (x, y) in [(true, false), (false, true), (false, false)] {
        let (a, b, r) = pairing(x, y);
        assert!(r.is_err());
        assert!(a.n.paired().is_empty() && b.n.paired().is_empty());
    }
}

#[test]
fn a_question_closed_is_a_no() {
    let (a, b) = (end(), end());
    b.n.set_pairing(true);
    b.n.start().unwrap();
    std::thread::scope(|s| {
        let r = s.spawn(|| a.n.pair(&b.found(), never()));
        a.code().1.send(true).unwrap();
        drop(b.code());
        assert!(r.join().unwrap().is_err());
    });
    assert!(a.n.paired().is_empty() && b.n.paired().is_empty());
}

/// Someone who changes the number after hearing the other's is caught before a code is shown.
#[test]
fn a_number_not_the_one_held_to_ends_the_pairing() {
    let (a, b) = (end(), end());
    b.n.set_pairing(true);
    b.n.start().unwrap();
    let mut l = a.n.0.connect(&b.at(), never(), |_| true).unwrap();
    let commit = pair::commitment(&a.print(), &b.print(), &[1; 32]);
    let hello = Hello::Pair {
        name: "a".into(),
        commit: hex::encode(commit),
    };
    wire::write(&mut l.stream, &hello).unwrap();
    assert!(wire::read::<Answer>(&mut l.stream, SMALL).unwrap().yes);
    let _: Number = wire::read(&mut l.stream, SMALL).unwrap();
    let reveal = Reveal {
        nonce: hex::encode([2; 32]),
    };
    wire::write(&mut l.stream, &reveal).unwrap();
    assert!(wire::read::<Answer>(&mut l.stream, SMALL).is_err());
    assert!(hold(&b.events).try_recv().is_err());
}

#[test]
fn one_that_is_not_known_gets_nowhere() {
    let (a, b) = pair_of();
    let f = a.dir.path().join("f");
    std::fs::write(&f, "x").unwrap();
    // Forgotten.
    b.n.forget(&hex::encode(a.print())).unwrap();
    let e = a.send(&b, &[&f]).unwrap_err();
    assert_eq!(e, tls::NOT_PAIRED);
    // Pairing open lets it in, but only to pair.
    b.n.set_pairing(true);
    b.n.start().unwrap();
    assert_eq!(a.send(&b, &[&f]).unwrap_err(), tls::NOT_PAIRED);
    b.n.set_pairing(false);
    b.n.start().unwrap();
    assert!(a.n.pair(&b.found(), never()).is_err());
    assert!(hold(&b.events).try_recv().is_err());
    // Another computer at the address of one that's known.
    let c = end();
    c.n.set_pairing(true);
    c.n.start().unwrap();
    let who = Paired {
        print: hex::encode(b.print()),
        name: "b".into(),
    };
    let i = &a.n.0;
    let paths = [platform::app_path(&f)];
    let e = i.send(&who, &c.at(), &i.pc, &paths, |_| (), never());
    assert!(e.unwrap_err().contains("in its place"));
}

#[test]
fn receiving_off_and_no_are_said() {
    let (a, b) = pair_of();
    let f = a.dir.path().join("f");
    std::fs::write(&f, "x").unwrap();
    std::thread::scope(|s| {
        let r = s.spawn(|| a.send(&b, &[&f]));
        let Event::Offer {
            from,
            names,
            files,
            bytes,
            answer,
            ..
        } = b.next()
        else {
            panic!("no offer")
        };
        assert_eq!((&from[..], &names[0][..], files, bytes), ("a", "f", 1, 1));
        drop(answer);
        assert!(r.join().unwrap().unwrap_err().contains("said no"));
    });
    assert!(matches!(b.next(), Event::OfferOver));
    b.n.set_pairing(true);
    b.n.start().unwrap();
    b.n.set_receiving(false).unwrap();
    assert!(a.send(&b, &[&f]).unwrap_err().contains("Receiving is off"));
    assert!(std::fs::read_dir(b.inbox()).unwrap().next().is_none());
    b.n.set_pairing(false);
    b.n.start().unwrap();
    assert!(hold(&b.n.0.port).is_none());
}

#[test]
fn folders_and_files_arrive_as_they_were() {
    let (a, b) = pair_of();
    let top = a.dir.path().join("photos");
    std::fs::create_dir_all(top.join("deep/empty")).unwrap();
    let big: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
    std::fs::write(top.join("deep/big"), &big).unwrap();
    std::fs::write(top.join("none"), "").unwrap();
    let old = SystemTimeAt(1_500_000_000);
    old.set(&top.join("deep/big"));
    #[cfg(unix)]
    std::os::unix::fs::symlink("/etc/hosts", top.join("link")).unwrap();
    let other = a.dir.path().join("b/photos");
    std::fs::create_dir_all(other.parent().unwrap()).unwrap();
    std::fs::write(&other, "a file of that name").unwrap();
    // One there already stays as it is.
    std::fs::create_dir(b.inbox().join("photos")).unwrap();
    std::fs::write(b.inbox().join("photos/mine"), "mine").unwrap();

    let sent = std::thread::scope(|s| {
        let r = s.spawn(|| a.send(&b, &[&top, &other]));
        b.take(never());
        r.join().unwrap().unwrap()
    });
    let r = b.report();
    assert_eq!((sent.saved, r.saved), (3, 3), "{r:?}");
    assert!(sent.failed.is_empty() && r.failed.is_empty() && r.lost.is_none());
    #[cfg(unix)]
    assert_eq!(sent.skipped[0].0, "photos/link");
    assert_eq!(r.tops.len(), 2);
    let got = platform::native(&r.tops[0]);
    assert!(std::fs::read(got.join("deep/big")).unwrap() == big);
    assert!(got.join("deep/empty").is_dir() && !got.join("link").exists());
    assert_eq!(std::fs::read(got.join("none")).unwrap(), b"");
    let m = std::fs::metadata(got.join("deep/big")).unwrap();
    assert_eq!(m.modified().unwrap(), old.when());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let plain = std::fs::metadata(top.join("none")).unwrap();
        assert_eq!(m.permissions().mode(), plain.permissions().mode());
    }
    #[cfg(target_os = "macos")]
    assert!(
        xattr::get(got.join("none"), "com.apple.quarantine")
            .unwrap()
            .is_some()
    );
    let second = std::fs::read(platform::native(&r.tops[1])).unwrap();
    assert_eq!(second, b"a file of that name");
    let mine: Vec<_> = std::fs::read_dir(b.inbox().join("photos"))
        .unwrap()
        .collect();
    assert_eq!(mine.len(), 1);
}

struct SystemTimeAt(u64);

impl SystemTimeAt {
    fn when(&self) -> std::time::SystemTime {
        std::time::UNIX_EPOCH + Duration::from_secs(self.0)
    }

    fn set(&self, at: &Path) {
        let f = std::fs::File::options().write(true).open(at).unwrap();
        f.set_modified(self.when()).unwrap();
    }
}

/// A sender that isn't Ferry: `items` offered, then `bytes` as they are.
fn raw(a: &End, b: &End, items: Vec<wire::Item>, bytes: &[u8]) -> io::Result<Answer> {
    let mut l = a.n.0.connect(&b.at(), never(), |_| true).unwrap();
    wire::write(&mut l.stream, &Hello::Send)?;
    assert!(wire::read::<Answer>(&mut l.stream, SMALL)?.yes);
    wire::write(&mut l.stream, &Offer { items })?;
    let answer = wire::read::<Answer>(&mut l.stream, SMALL)?;
    if answer.yes {
        io::Write::write_all(&mut l.stream, bytes)?;
        io::Write::flush(&mut l.stream)?;
    }
    Ok(answer)
}

fn item(path: &str, dir: bool, size: u64) -> wire::Item {
    wire::Item {
        path: path.into(),
        dir,
        size,
        mtime: 0,
    }
}

#[test]
fn a_bad_offer_is_refused_without_asking() {
    let (a, b) = pair_of();
    for path in ["../out", "/etc/x", "a/b"] {
        let r = raw(&a, &b, vec![item(path, false, 1)], b"").unwrap();
        assert!(!r.yes && !r.why.is_empty());
    }
    assert!(hold(&b.events).try_recv().is_err());
}

#[test]
fn a_folder_named_as_an_archive_does_not_reach_into_one() {
    let (a, b) = pair_of();
    let zip = b.inbox().join("a.zip");
    std::fs::write(&zip, "the user's own").unwrap();
    let mut bytes = Vec::new();
    wire::send_file(&mut bytes, &mut &b"x"[..], 1, || Ok(()), |_| ())
        .unwrap()
        .unwrap();
    let items = vec![item("a.zip!", true, 0), item("a.zip!/f", false, 1)];
    std::thread::scope(|s| {
        s.spawn(|| raw(&a, &b, items, &bytes).unwrap());
        b.take(never());
    });
    assert_eq!(b.report().saved, 1);
    assert_eq!(std::fs::read(&zip).unwrap(), b"the user's own");
    assert_eq!(std::fs::read(b.inbox().join("a.zip_/f")).unwrap(), b"x");
}

#[test]
fn a_connection_cut_leaves_no_half_file() {
    let (a, b) = pair_of();
    let mut bytes = Vec::new();
    wire::send_file(&mut bytes, &mut &b"whole"[..], 5, || Ok(()), |_| ())
        .unwrap()
        .unwrap();
    bytes.extend(100u32.to_be_bytes());
    bytes.extend(b"half");
    let items = vec![item("one", false, 5), item("two", false, 100)];
    std::thread::scope(|s| {
        s.spawn(|| raw(&a, &b, items, &bytes).unwrap());
        b.take(never());
    });
    let r = b.report();
    assert_eq!((r.saved, r.lost.is_some()), (1, true));
    let names: Vec<_> = std::fs::read_dir(b.inbox())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names, ["one"]);
}

#[test]
fn either_side_can_stop() {
    for receiver in [true, false] {
        let (a, b) = pair_of();
        let f = a.dir.path().join("big");
        std::fs::File::create(&f)
            .unwrap()
            .set_len(20 << 30)
            .unwrap();
        let (mine, theirs) = (never(), never());
        std::thread::scope(|s| {
            let r = s.spawn(|| a.send_until(&b, &[&f], mine.clone()));
            b.take(theirs.clone());
            std::thread::sleep(Duration::from_millis(300));
            let stop = if receiver { &theirs } else { &mine };
            stop.store(true, Ordering::Relaxed);
            let sent = r.join().unwrap().unwrap_err();
            let lost = b.report().lost.unwrap();
            assert_eq!(if receiver { &lost } else { &sent }, "Stopped.");
        });
        assert!(std::fs::read_dir(b.inbox()).unwrap().next().is_none());
    }
}

#[test]
fn what_is_kept_is_private_and_a_damaged_file_is_not_replaced() {
    let e = end();
    let dir = e.dir.path().join("state");
    let print = e.print();
    e.n.rename("Ann\u{202e}'s").unwrap();
    e.n.set_receiving(true).unwrap();
    let port = e.at()[0].port();
    e.n.set_receiving(false).unwrap();
    let again = identity::State::open(&dir, "x").unwrap();
    assert_eq!(
        (again.me.print(), again.name(), again.port()),
        (print, "Ann's", port)
    );
    let at = dir.join("nearby.json");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&at).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    std::fs::write(&at, "{").unwrap();
    assert!(
        identity::State::open(&dir, "x")
            .err()
            .unwrap()
            .contains("damaged")
    );
    assert_eq!(std::fs::read(&at).unwrap(), b"{");
}

/// Announces and finds itself over the real network: run by hand.
#[test]
#[ignore]
fn computers_find_each_other() {
    let (tx, rx) = mpsc::channel();
    let one = find::Finder::new("0".repeat(SHORT), move || {
        let _ = tx.send(());
    })
    .unwrap();
    let two = find::Finder::new("1".repeat(SHORT), || ()).unwrap();
    two.announce(&"1".repeat(SHORT), "Two's \"Mac\"", Some(4321))
        .unwrap();
    let until = std::time::Instant::now() + Duration::from_secs(15);
    while one.found().iter().all(|f| f.id != "1".repeat(SHORT)) {
        assert!(std::time::Instant::now() < until, "not found");
        let _ = rx.recv_timeout(Duration::from_secs(1));
    }
    println!("{:?}", one.found());
    two.announce("", "", None).unwrap();
    while one.found().iter().any(|f| f.id == "1".repeat(SHORT)) {
        assert!(std::time::Instant::now() < until, "still there");
        let _ = rx.recv_timeout(Duration::from_secs(1));
    }
}
