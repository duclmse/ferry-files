//! How Find similar pictures does on a whole drive of pictures, as one of about 2,000,000:
//! `cargo run --release -p ferry-core --example drive_bench -- --dir /Volumes/Photos [options]`
//! (`--features fsd` lists the computer's pictures through Ferry Service's index, as the app
//! does; `--features ai` is needed for --ai).
//!
//!   --dir PATH        the drive or folder to look in; it's only read
//!   --max N           pictures at most (default: all; the app stops at 200,000)
//!   --runs N          searches one after another (default 2: the first reads every picture, the
//!                     next only what the cache lacks: past its 3,000,000 pictures, the rest)
//!   --cache PATH      the hash cache, kept (default: a scratch one, deleted afterwards, so
//!                     Ferry's isn't touched)
//!   --ai MODEL        look with the AI model too: small or base
//!   --closeness LIST  the closenesses to group at afterwards (default 2,4,8,12)
//!   --synthetic N     group N made-up hashes too, one in ten a near copy of another (default
//!                     2000000, 0 for none): the grouping alone at that size, nothing read
//!
//! Each search says where its time went (listing, reading, the AI model, grouping), when its
//! first groups came and how many times the groups so far were handed on (what the panel shows
//! while it looks), and the most memory the program had used by then. Ctrl-C stops a search and
//! reports what it did. Without --dir, only the made-up hashes are grouped.
use ferry_core::device::Device;
use ferry_core::similar::{find_up_to, regroup, Model, Picture, DEFAULT_CLOSENESS};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

static STOP: AtomicBool = AtomicBool::new(false);

#[cfg(unix)]
fn stop_on_ctrl_c() {
    extern "C" fn stop(_: libc::c_int) {
        STOP.store(true, Ordering::Relaxed);
    }
    // SAFETY: the handler only stores to an atomic, which is safe in a signal handler.
    unsafe {
        libc::signal(
            libc::SIGINT,
            stop as extern "C" fn(libc::c_int) as libc::sighandler_t,
        );
    }
}

#[cfg(not(unix))]
fn stop_on_ctrl_c() {}

/// The most memory the program has used so far, in MB.
#[cfg(unix)]
fn peak_mb() -> Option<u64> {
    // SAFETY: getrusage fills the struct it's given.
    let mut u: libc::rusage = unsafe { std::mem::zeroed() };
    if unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut u) } != 0 {
        return None;
    }
    let max = u.ru_maxrss as u64;
    // Bytes on macOS, KiB elsewhere.
    Some(if cfg!(target_os = "macos") {
        max >> 20
    } else {
        max >> 10
    })
}

#[cfg(not(unix))]
fn peak_mb() -> Option<u64> {
    None
}

fn memory() -> String {
    peak_mb().map_or("not measured here".into(), |m| format!("{m} MB"))
}

/// What a search was doing, by its progress message.
fn phase(text: &str) -> &'static str {
    match text {
        t if t.starts_with("Asking Ferry Service") || t.starts_with("Looked at") => "listing",
        t if t.starts_with("Loading the AI model") => "loading the AI model",
        t if t.starts_with("Grouping the pictures seen before") => "grouping the cached",
        t if t.starts_with("Reading pictures") => "reading",
        t if t.starts_with("Comparing pictures") => "the AI model comparing",
        t if t.starts_with("Grouping") => "grouping",
        _ => "other",
    }
}

fn secs(d: Duration) -> String {
    format!("{:.1} s", d.as_secs_f64())
}

fn search(folder: &str, max: usize, ai: Option<Model>, cache: &std::path::Path, run: usize) {
    let devs = vec![(
        Arc::new(Device::new(Box::new(ferry_core::local::Local))),
        folder.to_string(),
    )];
    let start = Instant::now();
    // Each phase as it began, and the last message told.
    let phases: Mutex<Vec<(&'static str, Instant)>> = Mutex::new(vec![]);
    let told = Mutex::new(start);
    let first_groups = Mutex::new(None::<(Duration, usize, usize)>);
    let shown = AtomicU32::new(0);
    let r = find_up_to(
        &devs,
        false,
        DEFAULT_CLOSENESS,
        ai,
        cache,
        &STOP,
        |text| {
            let now = Instant::now();
            if let Ok(mut p) = phases.lock() {
                let ph = phase(&text);
                if p.last().is_none_or(|l| l.0 != ph) {
                    p.push((ph, now));
                }
            }
            if let Ok(mut t) = told.lock() {
                if now - *t >= Duration::from_secs(5) {
                    *t = now;
                    eprintln!("  {}  {text}", secs(now - start));
                }
            }
        },
        |s| {
            shown.fetch_add(1, Ordering::Relaxed);
            if let Ok(mut f) = first_groups.lock() {
                f.get_or_insert((start.elapsed(), s.pictures.len(), s.groups.len()));
            }
        },
        max,
    );
    let took = start.elapsed();
    let end = Instant::now();
    println!(
        "search {run}: {} pictures, {} read now, {} unread, {} groups ({} pictures in them), {}{}",
        r.files,
        r.read,
        r.unread,
        r.groups.len(),
        r.groups.iter().map(Vec::len).sum::<usize>(),
        secs(took),
        if r.complete {
            ""
        } else {
            " (stopped early or cut short)"
        }
    );
    // Listing is from the start to the first other phase.
    let p = phases.into_inner().unwrap_or_default();
    let mut at = start;
    let mut name = "listing";
    for &(ph, t) in p.iter().filter(|(ph, _)| *ph != "listing") {
        println!("  {name}: {}", secs(t - at));
        (name, at) = (ph, t);
    }
    println!("  {name}: {}", secs(end - at));
    if r.read > 0 {
        let reading: Duration = p
            .iter()
            .zip(p.iter().skip(1).map(|x| x.1).chain([end]))
            .filter(|((ph, _), _)| *ph == "reading")
            .map(|((_, a), b)| b - *a)
            .sum();
        println!(
            "  {:.2} ms a picture read ({:.0} a second)",
            reading.as_secs_f64() * 1000.0 / r.read as f64,
            r.read as f64 / reading.as_secs_f64().max(1e-9)
        );
    }
    if let Some(m) = ai {
        println!(
            "  AI ({}): {} looked at now, {} pairs, {}",
            m.name(),
            r.embedded,
            r.looks.len(),
            r.ai_problem.as_deref().unwrap_or("no problem")
        );
    }
    match first_groups.into_inner().unwrap_or_default() {
        Some((t, pictures, groups)) => println!(
            "  first groups at {} ({groups} of {pictures} pictures), handed on {} times",
            secs(t),
            shown.load(Ordering::Relaxed)
        ),
        None => println!("  no groups before the end"),
    }
    let cache_mb = std::fs::metadata(cache).map_or(0, |m| m.len() >> 20);
    println!("  cache {cache_mb} MB; memory at most {}", memory());
    if run == 1 || STOP.load(Ordering::Relaxed) {
        regroups(&r.pictures);
    }
}

static CLOSENESS: Mutex<Vec<u32>> = Mutex::new(Vec::new());

/// How long the panel's closeness choices take to group `pictures` again.
fn regroups(pictures: &[Picture]) {
    if pictures.is_empty() {
        return;
    }
    let pc = [true];
    for &t in CLOSENESS
        .lock()
        .map(|c| c.clone())
        .unwrap_or_default()
        .iter()
    {
        let s = Instant::now();
        let groups = regroup(&pc, pictures, t);
        let took = s.elapsed();
        let mut sizes: Vec<usize> = groups.iter().map(Vec::len).collect();
        sizes.sort_unstable_by(|a, b| b.cmp(a));
        println!(
            "  closeness {t:2}: {:.3} s, {} groups, {} pictures in them, the biggest {:?}",
            took.as_secs_f64(),
            groups.len(),
            sizes.iter().sum::<usize>(),
            &sizes[..sizes.len().min(5)]
        );
    }
}

/// `n` made-up pictures: random hashes, one in ten a near copy of the one before it (up to 3 of
/// 64 bits and 8 of the finer 256 changed).
fn made_up(n: usize) -> Vec<Picture> {
    let mut r = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = move || {
        r ^= r << 13;
        r ^= r >> 7;
        r ^= r << 17;
        r
    };
    let mut out: Vec<Picture> = Vec::with_capacity(n);
    for i in 0..n {
        let p = match out.last() {
            Some(last) if i % 10 == 9 => {
                let mut p = last.clone();
                for _ in 0..next() % 4 {
                    p.hash ^= 1 << (next() % 64);
                }
                for _ in 0..next() % 9 {
                    let b = next() % 256;
                    p.detail[(b / 64) as usize] ^= 1 << (b % 64);
                }
                p.w /= 2;
                p.h /= 2;
                p
            }
            _ => Picture {
                hash: next(),
                detail: [next(), next(), next(), next()],
                w: 4032,
                h: 3024,
                size: 3_000_000 + next() % 1_000_000,
                ..Default::default()
            },
        };
        out.push(Picture {
            path: format!("/made/p{i:07}.jpg"),
            name: format!("p{i:07}.jpg"),
            ..p
        });
    }
    out
}

fn main() {
    let (mut dir, mut max, mut runs, mut cache) = (None, usize::MAX, 2usize, None);
    let (mut ai, mut synthetic) = (None::<Model>, 2_000_000usize);
    let mut closeness = vec![2, 4, 8, 12];
    let mut it = std::env::args().skip(1);
    while let Some(k) = it.next() {
        let v = it.next().unwrap_or_else(|| panic!("{k} needs a value"));
        match k.as_str() {
            "--dir" => dir = Some(v),
            "--max" => max = v.parse().expect("--max takes a number"),
            "--runs" => runs = v.parse().expect("--runs takes a number"),
            "--cache" => cache = Some(std::path::PathBuf::from(v)),
            "--ai" => ai = Some(Model::from_key(&v)),
            "--synthetic" => synthetic = v.parse().expect("--synthetic takes a number"),
            "--closeness" => {
                closeness = v
                    .split(',')
                    .map(|t| t.trim().parse().expect("--closeness takes numbers"))
                    .collect()
            }
            _ => panic!("unknown option {k}; see the top of examples/drive_bench.rs"),
        }
    }
    if let Ok(mut c) = CLOSENESS.lock() {
        *c = closeness;
    }
    stop_on_ctrl_c();
    if let Some(dir) = dir {
        let folder = ferry_core::platform::app_path(std::path::Path::new(&dir));
        let scratch = tempfile::tempdir().expect("a scratch folder");
        let cache = cache.unwrap_or_else(|| scratch.path().join("similar.sqlite"));
        println!(
            "{folder}: {} searches, {}, cache {}",
            runs,
            if max == usize::MAX {
                "every picture".to_string()
            } else {
                format!("{max} pictures at most")
            },
            cache.display()
        );
        for run in 1..=runs {
            search(&folder, max, ai, &cache, run);
            if STOP.load(Ordering::Relaxed) {
                break;
            }
        }
    }
    if synthetic > 0 && !STOP.load(Ordering::Relaxed) {
        let t = Instant::now();
        let pictures = made_up(synthetic);
        println!(
            "{synthetic} made-up pictures ({} s to make):",
            t.elapsed().as_secs()
        );
        regroups(&pictures);
        println!("  memory at most {}", memory());
    }
}
