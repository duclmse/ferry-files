//! How long Find similar pictures takes on the computer:
//! `cargo run --release -p ferry-core --example similar_bench [-- options]`
//!
//!   --make N     pictures to make in a scratch folder (default 300), deleted afterwards
//!   --side W:H   their size (default 4032:3024, a 12-megapixel phone photo)
//!   --dir PATH   search this folder instead of making one; it's only read
//!   --cache PATH the hash cache (default: one in the scratch folder, so Ferry's isn't touched)
//!   --show N     list the first N groups, with each picture's distance from the first (its
//!                pHash's, then its finer hash's, out of 256)
//!   --ai MODEL   look with the AI model too, small or base (feature `ai`; `FERRY_AI_MODEL`
//!                names its file, else the one Settings downloads; 1: the one that file is), and
//!                say how many groups each likeness makes (with --show N: the first N groups the
//!                AI's pairs made, too)
//!   --looks A:B  list the AI model's pairs whose likeness is from A to B (as 0.85:0.92)
//!
//! It searches twice: the first run reads every picture (a cold cache), the second only what
//! changed (nothing). Made pictures are a gradient with noise, so JPEG has work to do; one in ten
//! is a smaller copy of another, to be grouped.
use ferry_core::device::Device;
use ferry_core::similar::{ai as model, find_with, Model, DEFAULT_CLOSENESS};
use image::{Rgb, RgbImage};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

/// A scene of its own for each seed: a two-colour gradient, a few shapes, and noise.
fn photo(w: u32, h: u32, seed: u32) -> RgbImage {
    let mut r = seed.wrapping_mul(2654435761) ^ 0x9e3779b9 | 1;
    let mut next = move || {
        r ^= r << 13;
        r ^= r >> 17;
        r ^= r << 5;
        r
    };
    let (top, bottom) = (
        [next() as u8, next() as u8, next() as u8],
        [next() as u8, next() as u8, next() as u8],
    );
    let shapes: Vec<(f32, f32, f32, bool, [u8; 3])> = (0..6)
        .map(|_| {
            let (x, y) = (
                (next() % 1000) as f32 / 1000.0,
                (next() % 1000) as f32 / 1000.0,
            );
            let size = 0.05 + (next() % 250) as f32 / 1000.0;
            let round = next() % 2 == 0;
            (
                x,
                y,
                size,
                round,
                [next() as u8, next() as u8, next() as u8],
            )
        })
        .collect();
    let mut noise = seed | 1;
    RgbImage::from_fn(w, h, |i, j| {
        let (fx, fy) = (i as f32 / w as f32, j as f32 / h as f32);
        let mut c = [0u8; 3];
        for k in 0..3 {
            c[k] = (top[k] as f32 * (1.0 - fy) + bottom[k] as f32 * fy) as u8;
        }
        for &(x, y, size, round, col) in &shapes {
            let (dx, dy) = (fx - x, fy - y);
            let inside = if round {
                dx * dx + dy * dy < size * size
            } else {
                dx.abs() < size && dy.abs() < size * 0.6
            };
            if inside {
                c = col;
            }
        }
        noise ^= noise << 13;
        noise ^= noise >> 17;
        noise ^= noise << 5;
        let n = (noise & 15) as i16 - 8;
        Rgb(c.map(|v| (v as i16 + n).clamp(0, 255) as u8))
    })
}

/// Where the time of one picture goes: reading, decoding, and the 32×32 gray copy.
fn parts(file: &std::path::Path) {
    let t = Instant::now();
    let data = std::fs::read(file).expect("read");
    let read = t.elapsed();
    let t = Instant::now();
    let img = image::load_from_memory(&data).expect("decode");
    let decode = t.elapsed();
    let t = Instant::now();
    let mut d = jpeg_decoder::Decoder::new(&data[..]);
    let scaled = d.scale(256, 256).ok();
    let _ = d.decode();
    let small = t.elapsed();
    println!(
        "  at 1/8 ({scaled:?}): {:.1} ms",
        small.as_secs_f64() * 1000.0
    );
    let t = Instant::now();
    let _ = ferry_core::similar::gray(&img);
    let resize = t.elapsed();
    println!(
        "one picture ({}×{}, one thread): read {:.1} ms, decode {:.1} ms, 32×32 gray {:.1} ms",
        img.width(),
        img.height(),
        read.as_secs_f64() * 1000.0,
        decode.as_secs_f64() * 1000.0,
        resize.as_secs_f64() * 1000.0
    );
}

fn main() {
    let (mut make, mut side, mut dir, mut cache, mut show) =
        (300usize, (4032u32, 3024u32), None, None, 0usize);
    let (mut ai, mut looks) = (None::<Model>, None::<(f32, f32)>);
    let mut it = std::env::args().skip(1);
    while let Some(k) = it.next() {
        let v = it.next().unwrap_or_else(|| panic!("{k} needs a value"));
        match k.as_str() {
            "--make" => make = v.parse().expect("--make takes a number"),
            "--side" => {
                let (w, h) = v.split_once(':').expect("--side takes W:H");
                side = (w.parse().expect("width"), h.parse().expect("height"));
            }
            "--dir" => dir = Some(v),
            "--cache" => cache = Some(std::path::PathBuf::from(v)),
            "--show" => show = v.parse().expect("--show takes a number"),
            "--ai" => {
                ai = match v.as_str() {
                    "0" => None,
                    "1" => Some(
                        Model::of_file(&model::model_file(Model::Small))
                            .expect("FERRY_AI_MODEL names a DINOv2 small or base"),
                    ),
                    k => Some(Model::from_key(k)),
                }
            }
            "--looks" => {
                let (a, b) = v.split_once(':').expect("--looks takes A:B");
                looks = Some((a.parse().expect("A"), b.parse().expect("B")));
            }
            _ => panic!("unknown option {k}; see the top of examples/similar_bench.rs"),
        }
    }
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let folder = match dir {
        Some(d) => d,
        None => {
            let root = scratch.path().join("pictures");
            std::fs::create_dir_all(&root).expect("the pictures folder");
            let t = Instant::now();
            let mut bytes = 0;
            for i in 0..make {
                let img = if i % 10 == 9 {
                    let big = photo(side.0, side.1, i as u32 - 1);
                    image::imageops::resize(
                        &big,
                        side.0 / 2,
                        side.1 / 2,
                        image::imageops::FilterType::Triangle,
                    )
                } else {
                    photo(side.0, side.1, i as u32)
                };
                let mut out = Vec::new();
                image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 88)
                    .encode_image(&img)
                    .expect("encode");
                bytes += out.len();
                let file = root.join(format!("p{i:05}.jpg"));
                std::fs::write(&file, &out).expect("write");
                // Settled, or the cache doesn't keep it and the warm search reads it again.
                std::fs::File::options()
                    .write(true)
                    .open(&file)
                    .and_then(|f| f.set_modified(SystemTime::now() - Duration::from_secs(60)))
                    .expect("its time");
            }
            eprintln!(
                "made {make} pictures, {} MB, in {:.1} s",
                bytes / 1_000_000,
                t.elapsed().as_secs_f64()
            );
            ferry_core::platform::app_path(&root)
        }
    };
    if let Some(first) = std::fs::read_dir(ferry_core::platform::native(&folder))
        .ok()
        .and_then(|d| {
            d.flatten()
                .map(|e| e.path())
                .find(|p| ferry_core::similar::is_picture(&p.to_string_lossy()))
        })
    {
        parts(&first);
    }
    let cache = cache.unwrap_or_else(|| scratch.path().join("similar.sqlite"));
    let devs = vec![(
        Arc::new(Device::new(Box::new(ferry_core::local::Local))),
        folder,
    )];
    let stop = AtomicBool::new(false);
    let mut last = None;
    for run in ["cold", "warm"] {
        let t = Instant::now();
        let r = find_with(
            &devs,
            false,
            DEFAULT_CLOSENESS,
            ai,
            &cache,
            &stop,
            |_| {},
            |_| {},
        );
        let s = t.elapsed().as_secs_f64();
        println!(
            "{run}: {} pictures, {} read, {} unread, {} groups ({} pictures in them), {:.2} s{}",
            r.files,
            r.read,
            r.unread,
            r.groups.len(),
            r.groups.iter().map(|g| g.len()).sum::<usize>(),
            s,
            if r.read > 0 {
                format!(", {:.1} ms a picture read", s * 1000.0 / r.read as f64)
            } else {
                String::new()
            }
        );
        if let Some(m) = ai {
            println!(
                "  AI ({}): {} looked at now, {} pairs from {}, {}",
                m.name(),
                r.embedded,
                r.looks.len(),
                ferry_core::similar::likeness(m).min,
                r.ai_problem.as_deref().unwrap_or("no problem")
            );
        }
        last = Some(r);
    }
    if let Some(r) = last {
        let pc = vec![true];
        for t in [2, 4, 8, 12] {
            let groups = ferry_core::similar::regroup(&pc, &r.pictures, t);
            let mut sizes: Vec<usize> = groups.iter().map(|g| g.len()).collect();
            sizes.sort_unstable_by(|a, b| b.cmp(a));
            println!(
                "closeness {t}: {} groups, {} pictures in them, the biggest {:?}",
                groups.len(),
                sizes.iter().sum::<usize>(),
                &sizes[..sizes.len().min(6)]
            );
        }
        for l in [0.80, 0.85, 0.88, 0.90, 0.92, 0.94, 0.96]
            .into_iter()
            .filter(|_| ai.is_some())
        {
            let groups = ferry_core::similar::regroup_with(
                &pc,
                &r.pictures,
                DEFAULT_CLOSENESS,
                &r.looks,
                Some(l),
            );
            let mut sizes: Vec<usize> = groups.iter().map(|g| g.len()).collect();
            sizes.sort_unstable_by(|a, b| b.cmp(a));
            let by_ai = groups
                .iter()
                .filter(|g| {
                    g[1..].iter().any(|&b| {
                        !ferry_core::similar::is_copy(&r.pictures, DEFAULT_CLOSENESS, g[0], b)
                    })
                })
                .count();
            println!(
                "likeness {l}: {} groups ({by_ai} with the AI's), {} pictures in them, the biggest {:?}",
                groups.len(),
                sizes.iter().sum::<usize>(),
                &sizes[..sizes.len().min(6)]
            );
        }
        if let Some((lo, hi)) = looks {
            let mut band: Vec<_> = r
                .looks
                .iter()
                .filter(|l| (lo..=hi).contains(&l.2))
                .filter(|l| {
                    !ferry_core::similar::is_copy(
                        &r.pictures,
                        DEFAULT_CLOSENESS,
                        l.0 as usize,
                        l.1 as usize,
                    )
                })
                .collect();
            band.sort_by(|a, b| b.2.total_cmp(&a.2));
            println!(
                "-- the AI's pairs from {lo} to {hi} that aren't copies: {}",
                band.len()
            );
            for (a, b, l) in band {
                let (a, b) = (&r.pictures[*a as usize], &r.pictures[*b as usize]);
                println!("  {l:.3}  {}\n         {}", a.path, b.path);
            }
        }
        if let (Some(m), true) = (ai, show > 0) {
            let groups = ferry_core::similar::regroup_with(
                &pc,
                &r.pictures,
                DEFAULT_CLOSENESS,
                &r.looks,
                Some(ferry_core::similar::likeness(m).alike),
            );
            let score = |a: usize, b: usize| {
                r.looks
                    .iter()
                    .find(|l| (l.0 as usize, l.1 as usize) == (a.min(b), a.max(b)))
                    .map_or(0.0, |l| l.2)
            };
            println!("-- groups with the AI's pairs, likeness from the first:");
            for g in groups
                .iter()
                .filter(|g| {
                    g[1..].iter().any(|&b| {
                        !ferry_core::similar::is_copy(&r.pictures, DEFAULT_CLOSENESS, g[0], b)
                    })
                })
                .take(show)
            {
                println!("--");
                for &i in g {
                    println!("  {:.3}  {}", score(g[0], i), r.pictures[i].path);
                }
            }
        }
        for g in r.groups.iter().take(show) {
            let first = r.pictures[g[0]].hash;
            println!("--");
            for &i in g {
                let p = &r.pictures[i];
                let d = ferry_core::similar::distance(first, p.hash);
                let fine =
                    ferry_core::similar::detail_distance(&r.pictures[g[0]].detail, &p.detail);
                println!("  {d:2} {fine:3}  {}×{}  {}", p.w, p.h, p.path);
            }
        }
    }
}
