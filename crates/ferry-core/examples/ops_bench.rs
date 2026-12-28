//! How long Ferry's slow jobs on the computer take, beside what the system's own tools take for
//! the same work: `cargo run --release -p ferry-core --example ops_bench [-- options]`
//!
//!   --small N   small files to copy (default 5000, 4 KiB each, 100 to a folder)
//!   --big N     big files to copy (default 4, 64 MiB each)
//!   --photos N  photos to make thumbnails of (default 24, 4032×3024 JPEGs with no EXIF picture)
//!   --copies N  only the copies, N times over, with the median of each: 10,000 small files, a
//!               mixed tree (--small, --big), and replacing the mixed tree's small files, each
//!               of which is backed up under HOME
//!   --at-once N  with --copies: small files copied at once (default: as the disk takes them)
//!   --compare N  only 10,000 small files, N times over, 4, 8 and 16 at once and as Ferry picks
//!               (fewer while the computer is busy), beside the system's own copy, with how busy
//!               the processors were on Windows
//!
//! Everything is made in a scratch folder in the system's temp folder and deleted afterwards.
//! Thumbnails and previews go in the caches under HOME: run it with HOME set to a scratch folder
//! (`HOME=$(mktemp -d) cargo run …`), or your own caches get the bench's pictures.
use ferry_core::device::Device;
use ferry_core::dupes::find_dupes;
use ferry_core::local::Local;
use ferry_core::platform::{app_path, copy_threads, cpu_times};
use ferry_core::preview::thumbs;
use ferry_core::transfer::{Opts, run_transfer};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

struct Args {
    small: usize,
    big: usize,
    photos: usize,
    copies: usize,
    at_once: Option<usize>,
    compare: usize,
}

fn args() -> Args {
    let mut a = Args {
        small: 5000,
        big: 4,
        photos: 24,
        copies: 0,
        at_once: None,
        compare: 0,
    };
    let mut it = std::env::args().skip(1);
    while let Some(k) = it.next() {
        let v: usize = it
            .next()
            .and_then(|v| v.parse().ok())
            .unwrap_or_else(|| panic!("{k} takes a number"));
        match k.as_str() {
            "--small" => a.small = v,
            "--big" => a.big = v,
            "--photos" => a.photos = v,
            "--copies" => a.copies = v,
            "--at-once" => a.at_once = Some(v),
            "--compare" => a.compare = v,
            _ => panic!("unknown option {k}; see the top of examples/ops_bench.rs"),
        }
    }
    a
}

/// Bytes that don't compress or repeat: a simple xorshift stream from `seed`.
fn noise(seed: u64, len: usize) -> Vec<u8> {
    let mut x = seed | 1;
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

fn make_tree(root: &Path, small: usize, big: usize) -> u64 {
    let mut bytes = 0;
    for i in 0..small {
        let d = root.join(format!("folder {:03}", i / 100));
        std::fs::create_dir_all(&d).unwrap();
        let data = noise(i as u64, 4096);
        bytes += data.len() as u64;
        std::fs::write(d.join(format!("file {i}.txt")), data).unwrap();
    }
    std::fs::create_dir_all(root.join("big")).unwrap();
    for i in 0..big {
        let data = noise(1_000_000 + i as u64, 64 << 20);
        bytes += data.len() as u64;
        std::fs::write(root.join(format!("big/video {i}.bin")), data).unwrap();
    }
    bytes
}

fn secs(t: Instant) -> f64 {
    t.elapsed().as_secs_f64()
}

fn line(what: &str, s: f64, bytes: u64, files: usize) {
    println!(
        "{what:<34} {s:>7.2} s  {:>8.0} MB/s  {:>8.0} files/s",
        bytes as f64 / 1e6 / s,
        files as f64 / s
    );
}

fn copy_with_ferry(dev: &Device, from: &Path, to: &Path, verify: bool) -> f64 {
    copy_as(
        dev,
        from,
        to,
        Opts {
            verify,
            ..Opts::default()
        },
    )
}

fn copy_as(dev: &Device, from: &Path, to: &Path, opts: Opts) -> f64 {
    std::fs::create_dir_all(to).unwrap();
    let stop = AtomicBool::new(false);
    let t = Instant::now();
    let r = run_transfer(
        dev,
        dev,
        true,
        1,
        &[app_path(from)],
        &app_path(to),
        opts,
        &stop,
        |_| {},
    )
    .expect("copy");
    let s = secs(t);
    assert!(r.skipped.is_empty(), "skipped: {:?}", &r.skipped[..1]);
    s
}

fn system_copy(from: &Path, to: &Path) -> Option<f64> {
    system_copy_with(from, to, &[])
}

/// `more`: robocopy's further options.
fn system_copy_with(from: &Path, to: &Path, more: &[&str]) -> Option<f64> {
    std::fs::create_dir_all(to).unwrap();
    let t = Instant::now();
    let ok = if cfg!(windows) {
        std::process::Command::new("robocopy")
            .arg(from)
            .arg(to.join(from.file_name()?))
            .args(["/E", "/NFL", "/NDL", "/NJH", "/NJS", "/NP"])
            .args(more)
            .status()
            .ok()?
            .code()
            .is_some_and(|c| c < 8)
    } else {
        std::process::Command::new("cp")
            .arg("-R")
            .arg(from)
            .arg(to)
            .status()
            .ok()?
            .success()
    };
    ok.then(|| secs(t))
}

/// The copies alone, `a.copies` times over: every case in each round, so whatever else the
/// computer is doing slows them alike.
fn copies(dev: &Device, root: &Path, a: &Args) {
    const MANY: usize = 10_000;
    let (many, mixed) = (root.join("many"), root.join("mixed"));
    let many_bytes = make_tree(&many, MANY, 0);
    let mixed_bytes = make_tree(&mixed, a.small, a.big);
    let small_bytes = a.small as u64 * 4096;
    let mut took: Vec<Vec<f64>> = vec![vec![]; 5];
    let out = root.join("out");
    let opts = Opts {
        at_once: a.at_once,
        ..Opts::default()
    };
    for _ in 0..a.copies {
        took[0].push(copy_as(dev, &many, &out, opts));
        std::fs::remove_dir_all(&out).unwrap();
        took[1].extend(system_copy(&many, &out));
        std::fs::remove_dir_all(&out).unwrap();
        took[2].push(copy_as(dev, &mixed, &out, opts));
        std::fs::remove_dir_all(out.join("mixed/big")).unwrap();
        // Only the small files are replaced, so the backups stay small.
        let small = root.join("small/mixed");
        std::fs::create_dir_all(small.parent().unwrap()).unwrap();
        std::fs::rename(&mixed, &small).unwrap();
        let big = root.join("big");
        std::fs::rename(small.join("big"), &big).unwrap();
        let replace = Opts {
            replace: true,
            ..opts
        };
        took[3].push(copy_as(dev, &small, &out, replace));
        std::fs::rename(&big, small.join("big")).unwrap();
        std::fs::rename(&small, &mixed).unwrap();
        std::fs::remove_dir_all(&out).unwrap();
        took[4].extend(system_copy(&mixed, &out));
        std::fs::remove_dir_all(&out).unwrap();
    }
    let all = a.small + a.big;
    for (i, what, bytes, files) in [
        (0, "10,000 small files, Ferry", many_bytes, MANY),
        (1, "10,000 small files, the system", many_bytes, MANY),
        (2, "mixed tree, Ferry", mixed_bytes, all),
        (4, "mixed tree, the system", mixed_bytes, all),
        (3, "replacing small files, Ferry", small_bytes, a.small),
    ] {
        let t = &mut took[i];
        if t.is_empty() {
            println!("{what}: couldn't run");
            continue;
        }
        t.sort_by(f64::total_cmp);
        line(what, t[t.len() / 2], bytes, files);
    }
}

/// Small files, by how many are copied at once. The cases take turns, each round starting with
/// another, so that a busy computer or a warm disk favours none.
fn compare(dev: &Device, root: &Path, rounds: usize) {
    const MANY: usize = 10_000;
    let from = root.join("many");
    let bytes = make_tree(&from, MANY, 0);
    let out = root.join("out");
    println!(
        "{} processor threads; Ferry picks up to {} at once for this disk\n",
        std::thread::available_parallelism().map_or(1, |n| n.get()),
        copy_threads(&[app_path(root)])
    );
    let system = if cfg!(windows) {
        "robocopy /MT:16"
    } else {
        "cp -R"
    };
    let cases = [
        ("4 at once", Some(Some(4))),
        ("8 at once", Some(Some(8))),
        ("16 at once", Some(Some(16))),
        ("as Ferry picks", Some(None)),
        (system, None),
    ];
    let mut took = vec![vec![]; cases.len()];
    let mut busy = vec![vec![]; cases.len()];
    for round in 0..rounds {
        for k in 0..cases.len() {
            let i = (round + k) % cases.len();
            // What the last case left the system to do: its files' deletion, a virus scan.
            std::thread::sleep(std::time::Duration::from_secs(1));
            let before = cpu_times();
            let s = match cases[i].1 {
                Some(at_once) => {
                    let opts = Opts {
                        at_once,
                        ..Opts::default()
                    };
                    Some(copy_as(dev, &from, &out, opts))
                }
                None => system_copy_with(&from, &out, &["/MT:16"]),
            };
            let after = cpu_times();
            took[i].extend(s);
            busy[i].extend(before.zip(after).and_then(|(b, a)| a.busy_since(&b)));
            std::fs::remove_dir_all(&out).unwrap();
        }
    }
    for (i, (what, _)) in cases.iter().enumerate() {
        let (t, b) = (&mut took[i], &mut busy[i]);
        if t.is_empty() {
            println!("{what}: couldn't run");
            continue;
        }
        t.sort_by(f64::total_cmp);
        b.sort();
        line(what, t[t.len() / 2], bytes, MANY);
        print!("{:>34} {:.2} to {:.2} s", "", t[0], t[t.len() - 1]);
        match b.get(b.len() / 2) {
            Some(b) => println!(", processors {b}% busy"),
            None => println!(),
        }
    }
}

fn make_photos(dir: &Path, n: usize) -> Vec<std::path::PathBuf> {
    std::fs::create_dir_all(dir).unwrap();
    (0..n)
        .map(|i| {
            // A smooth picture with some grain, so it compresses as a photo does (about 3 MB).
            let grain = noise(i as u64 + 7, 4032 * 3024);
            let img = image::RgbImage::from_fn(4032, 3024, |x, y| {
                let g = grain[(y * 4032 + x) as usize] % 24;
                image::Rgb([
                    ((x / 16) as u8).wrapping_add(g),
                    ((y / 12) as u8).wrapping_add(g),
                    ((x + y + i as u32 * 40) / 28) as u8,
                ])
            });
            let p = dir.join(format!("IMG_{i:04}.JPG"));
            img.save(&p).unwrap();
            p
        })
        .collect()
}

fn main() {
    let a = args();
    if cfg!(debug_assertions) {
        println!("note: a debug build; add --release for numbers worth comparing");
    }
    let scratch = tempfile::Builder::new()
        .prefix("ferry-ops-bench-")
        .tempdir()
        .expect("make the scratch folder");
    let root = scratch.path();
    let dev = Arc::new(Device::new(Box::new(Local)));
    if a.compare > 0 {
        compare(&dev, root, a.compare);
        return;
    }
    if a.copies > 0 {
        copies(&dev, root, &a);
        return;
    }

    // Copies: Ferry's, then the system's, each into a folder of its own.
    let src = root.join("source");
    let t = Instant::now();
    let bytes = make_tree(&src, a.small, a.big);
    let files = a.small + a.big;
    println!(
        "made {files} files, {:.0} MB, in {:.1} s\n",
        bytes as f64 / 1e6,
        secs(t)
    );
    let s = copy_with_ferry(&dev, &src, &root.join("ferry-copy"), false);
    line("copy, Ferry", s, bytes, files);
    let s = copy_with_ferry(&dev, &src, &root.join("ferry-copy-verified"), true);
    line("copy, Ferry, verified", s, bytes, files);
    match system_copy(&src, &root.join("system-copy")) {
        Some(s) => line("copy, the system (cp -R / robocopy)", s, bytes, files),
        None => println!("copy, the system: couldn't run"),
    }
    // Small files alone, to tell the cost of each file from the cost of each byte.
    let small_src = root.join("small-only");
    std::fs::create_dir_all(&small_src).unwrap();
    for e in std::fs::read_dir(&src).unwrap().flatten() {
        if e.file_name() != "big" {
            std::fs::rename(e.path(), small_src.join(e.file_name())).unwrap();
        }
    }
    let small_bytes = a.small as u64 * 4096;
    let s = copy_with_ferry(&dev, &small_src, &root.join("ferry-small"), false);
    line("copy small files, Ferry", s, small_bytes, a.small);
    if let Some(s) = system_copy(&small_src, &root.join("system-small")) {
        line("copy small files, the system", s, small_bytes, a.small);
    }
    std::fs::remove_dir_all(root.join("system-small")).unwrap();
    std::fs::remove_dir_all(root.join("ferry-small")).unwrap();
    std::fs::remove_dir_all(root.join("system-copy")).unwrap();
    std::fs::remove_dir_all(root.join("ferry-copy-verified")).unwrap();

    // Duplicates: every file of the source is in the Ferry copy too.
    println!();
    let stop = AtomicBool::new(false);
    let dirs = [
        (dev.clone(), app_path(&small_src)),
        (dev.clone(), app_path(&src)),
        (dev.clone(), app_path(&root.join("ferry-copy"))),
    ];
    let t = Instant::now();
    let r = find_dupes(&dirs, false, 0, &stop, |_| {}, |_| {});
    let s = secs(t);
    println!(
        "{:<34} {s:>7.2} s  {} files, {} groups",
        "duplicates",
        r.files,
        r.groups.len()
    );
    // Read once by the duplicates search, so the file cache is warm.
    let read = Instant::now();
    let mut n = 0u64;
    for g in &r.groups {
        for d in g {
            n += std::fs::read(ferry_core::platform::native(&d.path))
                .unwrap()
                .len() as u64;
        }
    }
    line(
        "  reading them all once, warm",
        secs(read),
        n,
        r.files as usize,
    );

    // Thumbnails and previews of photos with no picture of their own in EXIF.
    println!();
    let photos = make_photos(&root.join("photos"), a.photos);
    let src_key = format!("ops-bench-{}", std::process::id());
    let t = Instant::now();
    for p in &photos {
        let m = std::fs::metadata(p).unwrap();
        thumbs::make(&src_key, &dev, &app_path(p), m.len(), 1).expect("thumbnail");
    }
    let s = secs(t);
    println!(
        "{:<34} {:>7.1} ms each",
        "thumbnail, 4032×3024 JPEG",
        s * 1000.0 / photos.len() as f64
    );
    // Several at once, as the app makes the computer's: 3 before, a core each (but one) now.
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    for workers in [3, cores.saturating_sub(1).clamp(3, 8)] {
        let next = std::sync::atomic::AtomicUsize::new(0);
        // A new key each round, so none come from the cache.
        let key = format!("{src_key}-{workers}");
        let t = Instant::now();
        std::thread::scope(|s| {
            for _ in 0..workers {
                s.spawn(|| {
                    while let Some(p) = photos.get(next.fetch_add(1, Ordering::Relaxed)) {
                        let m = std::fs::metadata(p).unwrap();
                        thumbs::make(&key, &dev, &app_path(p), m.len(), 1).expect("thumbnail");
                    }
                });
            }
        });
        println!(
            "{:<34} {:>7.1} per second",
            format!("  thumbnails, {workers} at once"),
            photos.len() as f64 / secs(t)
        );
    }
    let t = Instant::now();
    for p in &photos {
        let m = std::fs::metadata(p).unwrap();
        thumbs::fitted(&src_key, &dev, &app_path(p), m.len(), 1).expect("preview");
    }
    let s = secs(t);
    println!(
        "{:<34} {:>7.1} ms each",
        "preview (fit 2560), same JPEGs",
        s * 1000.0 / photos.len() as f64
    );
    // Where a thumbnail's time goes: decoding the photo; shrinking and encoding are small.
    let data = std::fs::read(&photos[0]).unwrap();
    let t = Instant::now();
    let img = image::load_from_memory(&data).unwrap();
    let dec = secs(t);
    let small = img.resize(320, 320, image::imageops::FilterType::Triangle);
    let t = Instant::now();
    let mut out = vec![];
    small
        .write_to(
            &mut std::io::Cursor::new(&mut out),
            image::ImageFormat::Jpeg,
        )
        .unwrap();
    let enc = secs(t);
    println!(
        "  decode {:.1} ms, encode 320 px {:.1} ms ({:.1} MB JPEG)",
        dec * 1000.0,
        enc * 1000.0,
        data.len() as f64 / 1e6
    );
    // `scratch` is deleted here.
}
