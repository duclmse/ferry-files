//! How soon a change on disk is told, by the system (`platform::follow_folders`) and by an fsd,
//! and what an fsd costs while many files change:
//! `cargo run --release -p ferry-core --features fsd --example follow_bench -- --fsd PATH [options]`
//!
//!   --fsd PATH   the fsd program; it runs on a scratch folder, index and socket of its own
//!   --window MS  fsd's watcher.debounce_ms (default: fsd's own)
//!   --fill N     files already there, 1,000 a folder, for an index of some size (default 0)
//!   --files N    single files made, a second and a half apart, for the delays (default 8)
//!   --secs N     how long files are then written without a pause, for the CPU (default 10)
//!
//! The scratch folder is in the system's temp folder and deleted afterwards. CPU is what `ps`
//! says, so it isn't measured on Windows.

#[cfg(not(feature = "fsd"))]
fn main() {
    eprintln!("Build it with --features fsd.");
}

#[cfg(feature = "fsd")]
fn main() {
    bench::main();
}

#[cfg(feature = "fsd")]
mod bench {
    use ferry_core::platform::{app_path, follow_folders};
    use std::path::Path;
    use std::process::{Child, Command, Stdio};
    use std::sync::mpsc::{Receiver, channel};
    use std::time::{Duration, Instant};

    struct Running(Child);

    impl Drop for Running {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// CPU seconds used so far, from "minutes:seconds" (with hours before, once there are any).
    fn cpu(pid: u32) -> Option<f64> {
        let out = Command::new("ps")
            .args(["-o", "time=", "-p", &pid.to_string()])
            .output()
            .ok()?;
        String::from_utf8(out.stdout)
            .ok()?
            .trim()
            .split(':')
            .try_fold(0.0, |t, p| Some(t * 60.0 + p.parse::<f64>().ok()?))
    }

    /// Ms from `t` until `dir` is told.
    fn heard(rx: &Receiver<(Instant, Vec<String>)>, dir: &str, t: Instant) -> f64 {
        loop {
            let (at, dirs) = rx
                .recv_timeout(Duration::from_secs(20))
                .expect("not told in 20 s");
            if at >= t && (dirs.is_empty() || dirs.iter().any(|d| d == dir)) {
                return (at - t).as_secs_f64() * 1000.0;
            }
        }
    }

    fn stats(name: &str, mut v: Vec<f64>) {
        v.sort_by(f64::total_cmp);
        println!(
            "{name:<24} {:>7.0} {:>7.0} {:>7.0}",
            v[0],
            v[v.len() / 2],
            v[v.len() - 1]
        );
    }

    pub fn main() {
        let (mut exe, mut window, mut fill, mut files, mut secs) = (None, None, 0, 8, 10);
        let mut it = std::env::args().skip(1);
        while let Some(k) = it.next() {
            let v = it.next().unwrap_or_else(|| panic!("{k} needs a value"));
            match k.as_str() {
                "--fsd" => exe = Some(v),
                "--window" => window = Some(v.parse::<u64>().expect("--window takes a number")),
                "--fill" => fill = v.parse::<u64>().expect("--fill takes a number"),
                "--files" => files = v.parse::<usize>().expect("--files takes a number").max(1),
                "--secs" => secs = v.parse().expect("--secs takes a number"),
                _ => panic!("unknown option {k}; see the top of examples/follow_bench.rs"),
            }
        }
        let exe = exe.expect("--fsd PATH is needed");

        let scratch = tempfile::Builder::new()
            .prefix("ferry-follow-bench-")
            .tempdir()
            .unwrap();
        let root = scratch.path().join("files");
        std::fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        for n in 0..fill {
            let d = root.join(format!("filled {}", n / 1000));
            if n % 1000 == 0 {
                std::fs::create_dir(&d).unwrap();
            }
            std::fs::File::create(d.join(format!("{n}.txt"))).unwrap();
        }
        #[cfg(windows)]
        let ipc = std::path::PathBuf::from(format!(r"\\.\pipe\ferry-bench-{}", std::process::id()));
        #[cfg(not(windows))]
        let ipc = scratch.path().join("fsd.sock");
        let lit = |p: &Path| format!("'{}'", p.display());
        let config = scratch.path().join("config.toml");
        let text = format!(
            "watch_paths = [{}]\ndata_dir = {}\nlog_dir = {}\n\n[exclusions]\npath_patterns = []\n\n\
             [archive_index]\nenabled = false\n\n[watcher]\n{}\n\n\
             [api]\nrest_enabled = false\ngrpc_enabled = false\nipc_path = {}\n",
            lit(&root),
            lit(&scratch.path().join("index")),
            lit(&scratch.path().join("logs")),
            window.map_or(String::new(), |w| format!("debounce_ms = {w}")),
            lit(&ipc),
        );
        std::fs::write(&config, text).unwrap();
        // SAFETY: nothing else runs yet.
        unsafe { std::env::set_var("FERRY_FSD_IPC", &ipc) };
        let fsd = Running(
            Command::new(exe)
                .arg("-c")
                .arg(&config)
                .arg("daemon")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("start fsd"),
        );
        let up = Instant::now();
        while !matches!(ferry_core::fsd::about(), Ok(Some(_))) {
            assert!(up.elapsed() < Duration::from_secs(30), "fsd didn't answer");
            std::thread::sleep(Duration::from_millis(100));
        }
        let (tx, by_fsd) = channel();
        ferry_core::fsd::follow_at_once(move |d| {
            let _ = tx.send((Instant::now(), d));
        });
        let (tx, by_system) = channel();
        let followed = follow_folders(move |d| {
            let _ = tx.send((Instant::now(), d));
        })
        .expect("follow folders");
        let dir = app_path(&root);
        followed.set(vec![dir.clone()]);
        // Until its first crawl is over: two seconds that costs next to nothing.
        let mut used = cpu(fsd.0.id());
        loop {
            std::thread::sleep(Duration::from_secs(2));
            let now = cpu(fsd.0.id());
            if now.unwrap_or(0.0) - used.unwrap_or(0.0) < 0.05 {
                break;
            }
            used = now;
        }

        let (mut system, mut fsds) = (vec![], vec![]);
        for i in 0..files {
            let t = Instant::now();
            std::fs::write(root.join(format!("one {i}.txt")), "x").unwrap();
            system.push(heard(&by_system, &dir, t));
            fsds.push(heard(&by_fsd, &dir, t));
            std::thread::sleep(Duration::from_millis(1500));
        }
        println!(
            "{:<24} {:>7} {:>7} {:>7}   ({files} files, ms)",
            "told by", "min", "median", "max"
        );
        stats("the system", system);
        stats("fsd, as Ferry hears it", fsds);

        // As a build does: files written again and again, new ones made and moved into place.
        let before = cpu(fsd.0.id());
        let (start, mut n) = (Instant::now(), 0u64);
        while start.elapsed() < Duration::from_secs(secs) {
            let d = root.join(format!("d{}", n % 20));
            std::fs::create_dir_all(&d).unwrap();
            let tmp = d.join("being written");
            std::fs::write(&tmp, n.to_string()).unwrap();
            std::fs::rename(&tmp, d.join(format!("{}.o", n / 20 % 50))).unwrap();
            n += 1;
            std::thread::sleep(Duration::from_millis(2));
        }
        // What the last window holds is applied too.
        std::thread::sleep(Duration::from_secs(2));
        if let (Some(a), Some(b)) = (before, cpu(fsd.0.id())) {
            println!(
                "fsd's CPU for {n} files written in {secs} s: {:.2} s",
                b - a
            );
        }
    }
}
