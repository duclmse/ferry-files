//! How long the computer's folder listing takes on a big folder, the work behind the `list`
//! command: `cargo run --release -p ferry-core --example list_bench [-- options]`
//!
//!   --files N   items in the scratch folder (default 100000; one in ten is a folder)
//!   --runs N    timed runs after one warm-up (default 5)
//!   --dir PATH  list this folder instead of making one; it's only read
//!
//! The scratch folder is made in the system's temp folder and deleted afterwards. Each run reads
//! the folder (`Local::listdir`: one entry and one metadata call per item), sorts it the way
//! `Device::listdir` does, and encodes it as JSON, which is what the web view is sent. Times are
//! with the file cache warm after the warm-up.
use ferry_core::device::{sort_listing, Entry, Transport};
use ferry_core::local::Local;
use ferry_core::platform::app_path;
use std::time::{Duration, Instant};

struct Args {
    files: usize,
    runs: usize,
    dir: Option<String>,
}

fn args() -> Args {
    let mut a = Args {
        files: 100_000,
        runs: 5,
        dir: None,
    };
    let mut it = std::env::args().skip(1);
    while let Some(k) = it.next() {
        let v = it.next().unwrap_or_else(|| panic!("{k} needs a value"));
        match k.as_str() {
            "--files" => a.files = v.parse().expect("--files takes a number"),
            "--runs" => a.runs = v.parse().expect("--runs takes a number"),
            "--dir" => a.dir = Some(v),
            _ => panic!("unknown option {k}; see the top of examples/list_bench.rs"),
        }
    }
    a
}

/// Names of the kinds a real big folder holds: camera files, numbered exports, mixed case.
fn name(i: usize) -> String {
    match i % 5 {
        0 => format!("IMG_{i:06}.JPG"),
        1 => format!("Report {} draft ({i}).pdf", i % 97),
        2 => format!("photo-{i}.heic"),
        3 => format!("Track {:02} - Ünïcode Title {i}.flac", i % 30),
        _ => format!("notes_{i}.txt"),
    }
}

fn make(files: usize) -> tempfile::TempDir {
    let dir = tempfile::Builder::new()
        .prefix("ferry-list-bench-")
        .tempdir()
        .expect("make the scratch folder");
    let t = Instant::now();
    for i in 0..files {
        let p = dir.path().join(name(i));
        if i % 10 == 9 {
            std::fs::create_dir(&p).expect("make a folder");
        } else {
            std::fs::File::create(&p).expect("make a file");
        }
    }
    println!(
        "made {files} items in {} in {:.1} s",
        dir.path().display(),
        t.elapsed().as_secs_f64()
    );
    dir
}

#[derive(Default)]
struct Times {
    read: Vec<Duration>,
    sort: Vec<Duration>,
    json: Vec<Duration>,
    total: Vec<Duration>,
}

fn run(path: &str) -> (usize, [Duration; 3], usize) {
    let t = Instant::now();
    let mut entries: Vec<Entry> = Local.listdir(path).expect("list the folder");
    let read = t.elapsed();
    let t = Instant::now();
    sort_listing(&mut entries);
    let sort = t.elapsed();
    let t = Instant::now();
    let json = serde_json::to_vec(&entries).expect("encode");
    let enc = t.elapsed();
    (entries.len(), [read, sort, enc], json.len())
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

/// Min, median and max, in ms.
fn stats(v: &mut [Duration]) -> String {
    v.sort();
    format!(
        "{:>9.1} {:>9.1} {:>9.1}",
        ms(v[0]),
        ms(v[v.len() / 2]),
        ms(v[v.len() - 1])
    )
}

/// The most memory the process has held, in MB, where the system says.
fn peak_mb() -> Option<f64> {
    #[cfg(unix)]
    {
        let mut u: libc::rusage = unsafe { std::mem::zeroed() };
        if unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut u) } != 0 {
            return None;
        }
        // Bytes on macOS, KiB on Linux.
        let bytes = if cfg!(target_os = "macos") {
            u.ru_maxrss as f64
        } else {
            u.ru_maxrss as f64 * 1024.0
        };
        Some(bytes / 1e6)
    }
    #[cfg(not(unix))]
    None
}

fn main() {
    let a = args();
    assert!(a.runs > 0, "--runs must be at least 1");
    let scratch = match a.dir {
        Some(_) => None,
        None => Some(make(a.files)),
    };
    let path = match (&a.dir, &scratch) {
        (Some(d), _) => d.clone(),
        (None, Some(s)) => app_path(s.path()),
        _ => unreachable!(),
    };
    if cfg!(debug_assertions) {
        println!("note: a debug build; add --release for numbers worth comparing");
    }
    let before = peak_mb();

    let (n, warm, bytes) = run(&path);
    println!(
        "listed {n} items; warm-up {:.1} ms; {:.1} MB of JSON",
        ms(warm.iter().sum()),
        bytes as f64 / 1e6
    );
    let mut t = Times::default();
    for _ in 0..a.runs {
        let (_, [read, sort, json], _) = run(&path);
        t.read.push(read);
        t.sort.push(sort);
        t.json.push(json);
        t.total.push(read + sort + json);
    }
    println!(
        "{:<6} {:>9} {:>9} {:>9}   ({} runs, ms)",
        "phase", "min", "median", "max", a.runs
    );
    println!("{:<6} {}", "read", stats(&mut t.read));
    println!("{:<6} {}", "sort", stats(&mut t.sort));
    println!("{:<6} {}", "json", stats(&mut t.json));
    println!("{:<6} {}", "total", stats(&mut t.total));
    match (before, peak_mb()) {
        (Some(b), Some(p)) => println!("peak memory {p:.0} MB ({b:.0} MB before listing)"),
        _ => println!("peak memory: not measured on this system"),
    }
    // `scratch` is deleted here.
    drop(scratch);
}
