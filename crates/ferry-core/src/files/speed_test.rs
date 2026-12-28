//! How fast copying and ZIP files go on this computer, for Settings > Files: small files by how
//! many are copied at once, a big one, and a ZIP made and unpacked, beside the system's own copy.
//! `examples/ops_bench.rs` measures more, from a terminal.
//!
//! Everything is made in a scratch folder in the system's temporary folder and deleted after,
//! also when it's stopped.

use crate::device::{Device, basename};
use crate::platform::{self, app_path, copy_threads, cpu_times};
use crate::transfer::{Opts, run_transfer};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Instant;

/// How much a test makes: small files of 4 KB, and a big file's bytes.
struct Amount {
    small: usize,
    big: usize,
    rounds: usize,
}

const FULL: Amount = Amount {
    small: 3000,
    big: 256 << 20,
    rounds: 3,
};
const SMALL_FILE: usize = 4096;

/// How long one job took: the middle of its rounds.
#[derive(Clone, Debug, PartialEq)]
pub struct Timed {
    pub what: String,
    pub secs: f64,
    pub files: usize,
    pub bytes: u64,
    /// How busy the processors were meanwhile, in percent, where that's known (Windows).
    pub busy: Option<u32>,
}

impl Timed {
    /// "3,000 files a second" for many files, else "812 MB a second".
    pub fn rate(&self) -> String {
        let secs = self.secs.max(1e-6);
        let mut s = if self.files > 1 {
            format!("{:.0} files a second", self.files as f64 / secs)
        } else {
            format!("{:.0} MB a second", self.bytes as f64 / 1e6 / secs)
        };
        if let Some(b) = self.busy {
            s.push_str(&format!(", processors {b}% busy"));
        }
        s
    }
}

/// The results as text, to paste somewhere: the computer first, then a line for each.
pub fn as_text(all: &[Timed]) -> String {
    let mut s = format!(
        "{} {}, {} processor threads, {} small files at once at most\n",
        std::env::consts::OS,
        std::env::consts::ARCH,
        std::thread::available_parallelism().map_or(1, |n| n.get()),
        copy_threads(&[app_path(&std::env::temp_dir())]),
    );
    for t in all {
        s.push_str(&format!("{}: {:.2} s, {}\n", t.what, t.secs, t.rate()));
    }
    s
}

/// Runs the test, telling `now` what it's doing. An error in plain words, or "Stopped.".
pub fn run(stop: &AtomicBool, now: impl Fn(&str)) -> Result<Vec<Timed>, String> {
    measure(&FULL, stop, now)
}

/// Bytes that don't compress or repeat: a xorshift stream from `seed`.
fn noise(seed: u64, len: usize) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut out = Vec::with_capacity(len + 8);
    while out.len() < len {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        out.extend_from_slice(&x.to_le_bytes());
    }
    out.truncate(len);
    out
}

/// Text that packs about as well as notes and code do.
fn text(seed: usize, len: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(len + 32);
    let mut i = seed;
    while out.len() < len {
        out.extend_from_slice(format!("line {i} of {}\n", i * 7919 % 10_007).as_bytes());
        i += 1;
    }
    out.truncate(len);
    out
}

fn system_copy(from: &Path, to: &Path) -> Option<()> {
    let ok = if cfg!(windows) {
        platform::command("robocopy")
            .arg(from)
            .arg(to.join(from.file_name()?))
            .args(["/E", "/MT:16", "/NFL", "/NDL", "/NJH", "/NJS", "/NP"])
            .output()
            .ok()?
            .status
            .code()
            .is_some_and(|c| c < 8)
    } else {
        platform::command("cp")
            .arg("-R")
            .args([from, to])
            .output()
            .ok()?
            .status
            .success()
    };
    ok.then_some(())
}

/// A folder of the test's own, deleted with all it holds when the test ends, however it does.
struct Scratch(PathBuf);

impl Scratch {
    fn new(temp: &Path) -> std::io::Result<Scratch> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = temp.join(format!("ferry-speed-test-{}-{n}", std::process::id()));
        // It fails when something is there already, so only what this made is ever deleted.
        std::fs::create_dir(&dir)?;
        Ok(Scratch(dir))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// What a round of the small files does.
enum Case {
    AtOnce(Option<usize>),
    System,
}

fn measure(a: &Amount, stop: &AtomicBool, now: impl Fn(&str)) -> Result<Vec<Timed>, String> {
    let io = |e: std::io::Error| format!("Couldn't write the test's files: {e}");
    let go_on = || match stop.load(Ordering::Relaxed) {
        true => Err("Stopped.".to_string()),
        false => Ok(()),
    };
    // The files, a copy of them, the ZIP and what's unpacked from it.
    let small_bytes = (a.small * SMALL_FILE) as u64;
    let need = (small_bytes + a.big as u64) * 3;
    let temp = std::env::temp_dir();
    if platform::free_space(&app_path(&temp)).is_some_and(|(free, _)| free < need * 2) {
        return Err(format!(
            "The speed test needs {} MB free on the disk with the temporary folder.",
            need * 2 / 1_000_000
        ));
    }
    now("Making the test's files…");
    let scratch = Scratch::new(&temp).map_err(io)?;
    let root = scratch.0.as_path();
    let (small, big, out) = (root.join("small"), root.join("big"), root.join("out"));
    for i in 0..a.small {
        let dir = small.join(format!("folder {}", i / 100));
        if i % 100 == 0 {
            go_on()?;
            std::fs::create_dir_all(&dir).map_err(io)?;
        }
        std::fs::write(dir.join(format!("{i}.txt")), text(i, SMALL_FILE)).map_err(io)?;
    }
    std::fs::create_dir(&big).map_err(io)?;
    std::fs::write(big.join("big.bin"), noise(1, a.big)).map_err(io)?;

    let dev = Device::new(Box::new(crate::local::Local));
    let copy = |from: &str, at_once: Option<usize>| -> Result<(), String> {
        let opts = Opts {
            at_once,
            ..Opts::default()
        };
        let to = app_path(&out);
        let done = run_transfer(
            &dev,
            &dev,
            true,
            1,
            &[from.to_string()],
            &to,
            opts,
            stop,
            |_| {},
        );
        go_on()?;
        match done?.skipped.first() {
            Some(s) => Err(format!("The speed test couldn't copy a file: {s:?}")),
            None => Ok(()),
        }
    };
    // Each job into an empty folder; its making and deletion aren't timed. None: it couldn't run.
    let timed = |job: &dyn Fn() -> Result<Option<()>, String>| {
        go_on()?;
        std::fs::create_dir(&out).map_err(io)?;
        let before = cpu_times();
        let t = Instant::now();
        let ran = job()?;
        let secs = t.elapsed().as_secs_f64();
        let busy = before.zip(cpu_times()).and_then(|(b, a)| a.busy_since(&b));
        std::fs::remove_dir_all(&out).map_err(io)?;
        Ok::<_, String>(ran.map(|()| (secs, busy)))
    };

    let n = a.small;
    let small_cases = [
        (format!("Copy {n} small files"), Case::AtOnce(None)),
        (
            format!("Copy {n} small files, 4 at once"),
            Case::AtOnce(Some(4)),
        ),
        (
            format!("Copy {n} small files, 8 at once"),
            Case::AtOnce(Some(8)),
        ),
        (
            format!("Copy {n} small files, 16 at once"),
            Case::AtOnce(Some(16)),
        ),
        (
            format!("Copy {n} small files, the system's own copy"),
            Case::System,
        ),
    ];
    let mb = a.big / 1_000_000;
    let mut all = vec![];
    let mut took = vec![vec![]; small_cases.len()];
    for round in 0..a.rounds {
        now(&format!(
            "Copying small files, {} of {}…",
            round + 1,
            a.rounds
        ));
        // They take turns, each round starting with another, so that what else the computer does
        // slows them alike.
        for k in 0..small_cases.len() {
            let i = (round + k) % small_cases.len();
            took[i].extend(timed(&|| match small_cases[i].1 {
                Case::AtOnce(at_once) => copy(&app_path(&small), at_once).map(Some),
                Case::System => Ok(system_copy(&small, &out)),
            })?);
        }
    }
    for ((what, _), took) in small_cases.into_iter().zip(took) {
        all.extend(middle(what, took, n, small_bytes));
    }

    let mut took = [vec![], vec![]];
    for round in 0..a.rounds {
        now(&format!(
            "Copying a big file, {} of {}…",
            round + 1,
            a.rounds
        ));
        took[0].extend(timed(&|| copy(&app_path(&big), None).map(Some))?);
        took[1].extend(timed(&|| Ok(system_copy(&big, &out)))?);
    }
    let [ferry, system] = took;
    let bytes = a.big as u64;
    all.extend(middle(format!("Copy a {mb} MB file"), ferry, 1, bytes));
    let what = format!("Copy a {mb} MB file, the system's own copy");
    all.extend(middle(what, system, 1, bytes));

    let mut took = [vec![], vec![]];
    for round in 0..a.rounds {
        now(&format!(
            "Making and unpacking a ZIP, {} of {}…",
            round + 1,
            a.rounds
        ));
        let zip = root.join("small.zip");
        took[0].extend(timed(&|| {
            let made = super::pack::archive(
                &dev,
                &[app_path(&small)],
                basename(&app_path(&zip)),
                stop,
                &|_| {},
            );
            go_on()?;
            made.map(|_| Some(()))
        })?);
        took[1].extend(timed(&|| {
            copy(&format!("{}!/small", app_path(&zip)), None).map(Some)
        })?);
        std::fs::remove_file(&zip).map_err(io)?;
    }
    let [made, unpacked] = took;
    all.extend(middle(
        format!("Make a ZIP of {n} small files"),
        made,
        n,
        small_bytes,
    ));
    all.extend(middle(
        format!("Unpack a ZIP of {n} small files"),
        unpacked,
        n,
        small_bytes,
    ));
    Ok(all)
}

/// The middle one of a job's rounds, or None when it never ran.
fn middle(
    what: String,
    mut took: Vec<(f64, Option<u32>)>,
    files: usize,
    bytes: u64,
) -> Option<Timed> {
    took.sort_by(|a, b| a.0.total_cmp(&b.0));
    let &(secs, busy) = took.get(took.len() / 2)?;
    Some(Timed {
        what,
        secs,
        files,
        bytes,
        busy,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const LITTLE: Amount = Amount {
        small: 120,
        big: 1 << 20,
        rounds: 1,
    };

    #[test]
    fn every_job_is_timed() {
        let said = std::sync::Mutex::new(vec![]);
        let all = measure(&LITTLE, &AtomicBool::new(false), |s| {
            said.lock().unwrap().push(s.to_string())
        })
        .unwrap();
        let what: Vec<&str> = all.iter().map(|t| t.what.as_str()).collect();
        for w in [
            "Copy 120 small files",
            "Copy 120 small files, 16 at once",
            "Copy a 1 MB file",
            "Make a ZIP of 120 small files",
            "Unpack a ZIP of 120 small files",
        ] {
            assert!(what.contains(&w), "{w}: {what:?}");
        }
        assert!(all.iter().all(|t| t.secs > 0.));
        assert_eq!(as_text(&all).lines().count(), all.len() + 1);
        assert!(!said.lock().unwrap().is_empty());
    }

    #[test]
    fn stop_ends_it() {
        let e = measure(&LITTLE, &AtomicBool::new(true), |_| {});
        assert_eq!(e, Err("Stopped.".into()));
    }

    #[test]
    fn rates_are_by_file_for_many_and_by_size_for_one() {
        let mut t = Timed {
            what: "x".into(),
            secs: 2.,
            files: 1,
            bytes: 100_000_000,
            busy: None,
        };
        assert_eq!(t.rate(), "50 MB a second");
        (t.files, t.busy) = (3000, Some(40));
        assert_eq!(t.rate(), "1500 files a second, processors 40% busy");
    }
}
