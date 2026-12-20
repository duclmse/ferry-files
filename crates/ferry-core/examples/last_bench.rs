//! How long keeping and loading the last result of a folder set takes, and how much room it
//! takes, at the size of a drive of pictures:
//! `cargo run --release -p ferry-core --example last_bench -- [--pictures N] [--looks N]`
//!
//!   --pictures N  made-up pictures in the result (default 2000000)
//!   --looks N     made-up AI pairs with it (default: one for every ten pictures)
//!
//! It works on a scratch cache, deleted afterwards, so Ferry's isn't touched.
use ferry_core::similar::last::{self, Last};
use ferry_core::similar::{Look, Picture};
use std::time::Instant;

fn main() {
    let (mut n, mut looks) = (2_000_000usize, None);
    let mut it = std::env::args().skip(1);
    while let Some(k) = it.next() {
        let v = it.next().unwrap_or_else(|| panic!("{k} needs a value"));
        match k.as_str() {
            "--pictures" => n = v.parse().expect("--pictures takes a number"),
            "--looks" => looks = Some(v.parse().expect("--looks takes a number")),
            _ => panic!("unknown option {k}; see the top of examples/last_bench.rs"),
        }
    }
    let looks = looks.unwrap_or(n / 10);
    // Like a drive's paths: a few thousand folders, names a camera gives.
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let started = Instant::now();
    let pictures: Vec<Picture> = (0..n)
        .map(|i| {
            let r = next();
            Picture {
                at: (r % 3) as usize,
                path: format!(
                    "/Volumes/Photos/{}/{:02}/Trip {}/IMG_{:05}.JPG",
                    2000 + r % 25,
                    1 + (r >> 8) % 12,
                    (r >> 16) % 300,
                    i % 100_000
                ),
                name: format!("IMG_{:05}.JPG", i % 100_000),
                size: 1_000_000 + (r >> 20) % 9_000_000,
                mtime: 946_684_800 + ((r >> 24) % 800_000_000) as i64,
                w: 6000,
                h: 4000,
                hash: next(),
                detail: [next(), next(), next(), next()],
            }
        })
        .collect();
    let looks: Vec<Look> = (0..looks)
        .map(|_| {
            let r = next();
            ((r % n as u64) as u32, ((r >> 32) % n as u64) as u32, 0.9)
        })
        .collect();
    let kept = Last {
        when: 1_700_000_000,
        folders: (0..3)
            .map(|i| ("pc".into(), format!("/Volumes/Photos{i}"), true))
            .collect(),
        pictures,
        looks,
        model: None,
        checked: (0..1000).map(|i| (i, i + 1, i % 2 == 0)).collect(),
        files: n as u32,
        unread: 0,
    };
    println!("made {n} pictures in {:.1?}", started.elapsed());

    let scratch = tempfile::tempdir().expect("a scratch folder");
    let cache = scratch.path().join("similar.sqlite");
    let key = last::key(
        kept.folders.iter().map(|f| (f.0.as_str(), f.1.as_str())),
        false,
    );
    let t = Instant::now();
    last::save(&cache, &key, &kept).expect("kept");
    let saved = t.elapsed();
    let room = std::fs::metadata(&cache).map(|m| m.len()).unwrap_or(0);
    let t = Instant::now();
    let raw = last::load_raw(&cache, &key).expect("its bytes");
    let read = t.elapsed();
    let t = Instant::now();
    let back = last::load(&cache, &key).expect("loaded");
    let loaded = t.elapsed();
    assert_eq!(back.pictures.len(), n);
    assert!(back.pictures == kept.pictures, "loaded as kept");
    println!(
        "kept in {saved:.1?}: {:.1} MB on disk ({:.0} bytes a picture)",
        room as f64 / 1e6,
        room as f64 / n as f64
    );
    println!(
        "loaded in {loaded:.1?} (read and inflated to {:.1} MB alone in {read:.1?})",
        raw.len() as f64 / 1e6
    );
}
