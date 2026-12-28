//! Memory of a first crawl from the NTFS file table, on a synthetic volume.
//!
//! A volume of `FERRY_BENCH_ENTRIES` files and folders (default 300k) is made
//! up as it is read, so the generator holds a few bytes per record, and is
//! parsed by `MftIndex` and walked into a `FileStore` the way
//! `crawl_from_mft` does it: one reserve, then rows through a channel to a
//! writer thread in batches.
//!
//! Records are numbered in creation order, which keeps a folder's files near
//! each other as on a fresh install; `FERRY_BENCH_SHUFFLE` (0 to 1, default
//! 0.3) renumbers that share of them at random, as reuse of freed records
//! does on a volume in use. `FERRY_BENCH_JUMP` (default 0.02) is the
//! chance that the next file is made in a random folder rather than the one
//! last worked in; `FERRY_BENCH_UP` (default 0.1, folders about 11 deep
//! on average) the chance that work moves up to the folder's parent.
//! `FERRY_BENCH_DRY` writes folders only, to time the reading alone.
//!
//! The peak reported is live heap minus the store's room reserved and not
//! yet written: Windows commits a large block's pages as they are first
//! written, so that room is not in the working set. macOS's own peak RSS is
//! printed beside it as a check, though its allocator keeps some freed
//! memory.
//!
//! `FERRY_BENCH_VARIANT`: `keep` holds the table until the walk ends;
//! `free` (the default) frees it a page at a time as the walk goes;
//! `twice` reads the table twice, holding only its folders (`MftFolders`).
//!
//! cargo bench -p fs-daemon --bench mft_memory
//! FERRY_BENCH_ENTRIES=1500000 FERRY_BENCH_SHUFFLE=1 cargo bench -p fs-daemon --bench mft_memory

use std::alloc::{GlobalAlloc, Layout, System};
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::Instant;

use fs_daemon::indexer::mft::{MftFile, MftFolders, MftIndex, Volume};
use fs_daemon::store::memory_store::MemoryStore;
use fs_daemon::store::{FileRecord, FileStore};

struct Counting;

static LIVE: AtomicUsize = AtomicUsize::new(0);

// SAFETY: forwards to the system allocator, only counting the bytes.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            LIVE.fetch_add(layout.size(), Ordering::Relaxed);
        }
        p
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc_zeroed(layout) };
        if !p.is_null() {
            LIVE.fetch_add(layout.size(), Ordering::Relaxed);
        }
        p
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
        LIVE.fetch_sub(layout.size(), Ordering::Relaxed);
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new: usize) -> *mut u8 {
        let p = unsafe { System.realloc(ptr, layout, new) };
        if !p.is_null() {
            LIVE.fetch_sub(layout.size(), Ordering::Relaxed);
            LIVE.fetch_add(new, Ordering::Relaxed);
        }
        p
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

const RECORD: usize = 1024;
const CLUSTER: usize = 4096;
const MFT_LCN: usize = 16;
const ROOT: u32 = 5;
const FIRST_USER: u32 = 24;
const FILETIME_2023: u64 = (1_700_000_000 + 11_644_473_600) * 10_000_000;

/// The tree, by record number: parent and whether it is a folder.
struct Synthetic {
    parent: Vec<u32>,
    dir: Vec<bool>,
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }

    fn chance(&mut self, p: f64) -> bool {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64 <= p
    }
}

fn mix(mut x: u64) -> u64 {
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

impl Synthetic {
    /// Folders and files made one after another as installs and users make
    /// them: mostly in the folder last worked in, sometimes a new folder
    /// there, sometimes elsewhere.
    fn new(entries: usize, shuffle: f64, jump: f64, up: f64) -> Self {
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
        let mut parent_of = Vec::with_capacity(entries);
        let mut is_dir = Vec::with_capacity(entries);
        let mut dirs: Vec<u32> = vec![u32::MAX];
        let mut at = u32::MAX;
        for i in 0..entries as u32 {
            if rng.chance(jump) {
                at = dirs[rng.below(dirs.len() as u64) as usize];
            } else if rng.chance(up) && at != u32::MAX {
                at = parent_of[at as usize];
            }
            let dir = rng.chance(0.15);
            parent_of.push(at);
            is_dir.push(dir);
            if dir {
                dirs.push(i);
                if rng.chance(0.6) {
                    at = i;
                }
            }
        }
        let mut number: Vec<u32> = (0..entries as u32).collect();
        let moved: Vec<usize> = (0..entries).filter(|_| rng.chance(shuffle)).collect();
        let mut values: Vec<u32> = moved.iter().map(|&i| number[i]).collect();
        for i in (1..values.len()).rev() {
            values.swap(i, rng.below(i as u64 + 1) as usize);
        }
        for (&i, v) in moved.iter().zip(values) {
            number[i] = v;
        }
        let record = |i: u32| {
            if i == u32::MAX {
                ROOT
            } else {
                FIRST_USER + number[i as usize]
            }
        };
        let total = FIRST_USER as usize + entries;
        let mut parent = vec![0u32; total];
        let mut dir = vec![false; total];
        for i in 0..entries {
            let r = record(i as u32) as usize;
            parent[r] = record(parent_of[i]);
            dir[r] = is_dir[i];
        }
        Self { parent, dir }
    }

    fn records(&self) -> usize {
        self.parent.len()
    }

    /// 4 to 40 characters, about 18 on average, as file names run.
    fn name(&self, n: u32, out: &mut Vec<u16>) {
        const EXTS: [&str; 8] = [
            ".dll", ".txt", ".png", ".json", ".js", ".mui", ".xml", ".exe",
        ];
        const CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789_-ABCDEFGH";
        let h = mix(u64::from(n));
        let len = 4 + (h % 13 + (h >> 8) % 13 + (h >> 16) % 12) as usize / 2 * 2;
        out.clear();
        let mut x = h;
        for _ in 0..len {
            x = mix(x);
            out.push(u16::from(CHARS[(x % CHARS.len() as u64) as usize]));
        }
        if !self.dir[n as usize] {
            out.extend(EXTS[(h >> 40) as usize % EXTS.len()].encode_utf16());
        }
    }

    fn write_record(&self, n: u32, r: &mut [u8], name: &mut Vec<u16>) {
        r.fill(0);
        let user = n >= FIRST_USER;
        if !(n == 0 || n == ROOT || user) {
            return;
        }
        r[..4].copy_from_slice(b"FILE");
        r[4..6].copy_from_slice(&48u16.to_le_bytes());
        r[6..8].copy_from_slice(&3u16.to_le_bytes());
        r[20..22].copy_from_slice(&56u16.to_le_bytes());
        let mut at = 56;
        let mut flags = 1u16;
        if n == 0 {
            let clusters = (self.records() * RECORD).div_ceil(CLUSTER) as u32;
            let mut runs = [0u8; 9];
            runs[0] = 0x44;
            runs[1..5].copy_from_slice(&clusters.to_le_bytes());
            runs[5..9].copy_from_slice(&(MFT_LCN as u32).to_le_bytes());
            at = non_resident(r, at, 0x80, (self.records() * RECORD) as u64, &runs);
        } else {
            let dir = n == ROOT || self.dir[n as usize];
            if dir {
                flags |= 2;
            }
            let h = mix(u64::from(n) ^ 0x55);
            let mut info = [0u8; 48];
            info[0..8].copy_from_slice(&FILETIME_2023.to_le_bytes());
            let modified = FILETIME_2023 + (h % 1_000_000) * 10_000_000;
            info[8..16].copy_from_slice(&modified.to_le_bytes());
            info[32..36].copy_from_slice(&(if dir { 0x10u32 } else { 0x20 }).to_le_bytes());
            at = resident(r, at, 0x10, &info);
            if n == ROOT {
                name.clear();
                name.push(u16::from(b'.'));
            } else {
                self.name(n, name);
            }
            let parent = if n == ROOT {
                ROOT
            } else {
                self.parent[n as usize]
            };
            let mut c = [0u8; 66 + 2 * 255];
            c[0..8].copy_from_slice(&(u64::from(parent) | (1u64 << 48)).to_le_bytes());
            c[64] = name.len() as u8;
            c[65] = 1;
            for (i, u) in name.iter().enumerate() {
                c[66 + 2 * i..68 + 2 * i].copy_from_slice(&u.to_le_bytes());
            }
            at = resident(r, at, 0x30, &c[..66 + 2 * name.len()]);
            if !dir {
                at = non_resident(r, at, 0x80, h % (8 << 20), &[0x11, 1, 1]);
            }
        }
        r[22..24].copy_from_slice(&flags.to_le_bytes());
        r[at..at + 4].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        let check = [0xAB, 0xCD];
        r[48..50].copy_from_slice(&check);
        for unit in 1..3 {
            let end = unit * 512;
            let saved = [r[end - 2], r[end - 1]];
            r[48 + 2 * unit..50 + 2 * unit].copy_from_slice(&saved);
            r[end - 2..end].copy_from_slice(&check);
        }
    }
}

fn resident(r: &mut [u8], at: usize, kind: u32, content: &[u8]) -> usize {
    let len = (24 + content.len()).next_multiple_of(8);
    let a = &mut r[at..at + len];
    a[0..4].copy_from_slice(&kind.to_le_bytes());
    a[4..8].copy_from_slice(&(len as u32).to_le_bytes());
    a[16..20].copy_from_slice(&(content.len() as u32).to_le_bytes());
    a[20..22].copy_from_slice(&24u16.to_le_bytes());
    a[24..24 + content.len()].copy_from_slice(content);
    at + len
}

fn non_resident(r: &mut [u8], at: usize, kind: u32, size: u64, runs: &[u8]) -> usize {
    let len = (64 + runs.len() + 1).next_multiple_of(8);
    let a = &mut r[at..at + len];
    a[0..4].copy_from_slice(&kind.to_le_bytes());
    a[4..8].copy_from_slice(&(len as u32).to_le_bytes());
    a[8] = 1;
    a[32..34].copy_from_slice(&64u16.to_le_bytes());
    a[48..56].copy_from_slice(&size.to_le_bytes());
    a[64..64 + runs.len()].copy_from_slice(runs);
    at + len
}

impl Volume for Synthetic {
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        buf.fill(0);
        if offset == 0 {
            buf[3..11].copy_from_slice(b"NTFS    ");
            buf[11..13].copy_from_slice(&512u16.to_le_bytes());
            buf[13] = 8;
            buf[48..56].copy_from_slice(&(MFT_LCN as u64).to_le_bytes());
            buf[64] = (-10i8) as u8;
            return Ok(());
        }
        let start = (MFT_LCN * CLUSTER) as u64;
        let mut name = Vec::new();
        for (i, r) in buf.as_chunks_mut::<RECORD>().0.iter_mut().enumerate() {
            let at = offset + (i * RECORD) as u64;
            if at >= start {
                let n = (at - start) / RECORD as u64;
                if (n as usize) < self.records() {
                    self.write_record(n as u32, r, &mut name);
                }
            }
        }
        Ok(())
    }
}

/// Bytes held by the store and not yet written: reserved room, not resident.
fn store_spare(store: &FileStore) -> usize {
    let (parts, ..) = store.0.memory_report();
    parts
        .iter()
        .filter(|p| {
            matches!(
                p.name,
                "records" | "names" | "child links" | "creation dates"
            )
        })
        .map(|p| p.held - p.used)
        .sum()
}

#[cfg(target_os = "macos")]
fn max_rss() -> usize {
    // SAFETY: getrusage fills the struct it is given.
    let mut u: libc::rusage = unsafe { std::mem::zeroed() };
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut u) };
    u.ru_maxrss as usize
}

#[cfg(not(target_os = "macos"))]
fn max_rss() -> usize {
    0
}

struct Peak {
    base: usize,
    peak: usize,
}

impl Peak {
    fn sample(&mut self, store: &FileStore) {
        let now = LIVE
            .load(Ordering::Relaxed)
            .saturating_sub(store_spare(store));
        self.peak = self.peak.max(now.saturating_sub(self.base));
    }
}

fn mb(b: usize) -> String {
    format!("{:.0} MB", b as f64 / 1e6)
}

fn main() {
    let env = |k: &str| std::env::var(k).ok();
    let entries: usize = env("FERRY_BENCH_ENTRIES")
        .and_then(|v| v.parse().ok())
        .unwrap_or(300_000);
    let shuffle: f64 = env("FERRY_BENCH_SHUFFLE")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0.3);
    let jump: f64 = env("FERRY_BENCH_JUMP")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0.02);
    let up: f64 = env("FERRY_BENCH_UP")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0.1);
    let variant = env("FERRY_BENCH_VARIANT").unwrap_or_else(|| "free".into());
    let vol = Synthetic::new(entries, shuffle, jump, up);
    let dir = tempfile::tempdir().expect("scratch folder");
    let store = FileStore::new(MemoryStore::new(dir.path()).expect("store"));
    let rss_before = max_rss();
    let base = LIVE.load(Ordering::Relaxed);
    let peak = std::sync::Mutex::new(Peak { base, peak: 0 });
    let started = Instant::now();

    enum Read {
        Once(MftIndex),
        Twice(MftFolders),
    }
    let mut index = if variant == "twice" {
        Read::Twice(MftFolders::read(&vol, false).expect("synthetic volume reads"))
    } else {
        Read::Once(MftIndex::read(&vol).expect("synthetic volume reads"))
    };
    let read = started.elapsed();
    peak.lock().unwrap().sample(&store);
    let table = LIVE.load(Ordering::Relaxed) - base;
    let parts: Vec<(&str, usize)> = match &index {
        Read::Once(i) => i.heap_parts().to_vec(),
        Read::Twice(f) => f.heap_parts().to_vec(),
    };
    let parts: Vec<String> = parts
        .iter()
        .map(|(name, b)| format!("{name} {}", mb(*b)))
        .collect();
    println!("table: {}", parts.join(", "));
    let root = Path::new("/");
    let (n, name_bytes) = match &mut index {
        Read::Once(i) => i.count_under(root),
        Read::Twice(f) => f.count_under(root),
    }
    .expect("root found");
    store.reserve(n, name_bytes + n);

    const BATCH: usize = 10_000;
    let (tx, rx) = mpsc::sync_channel::<(FileRecord, String)>(4 * BATCH);
    std::thread::scope(|s| {
        let (store, peak) = (&store, &peak);
        s.spawn(move || {
            let mut buf = Vec::with_capacity(BATCH);
            let flush = |buf: &mut Vec<(FileRecord, String)>| {
                store.batch_upsert_crawl(buf, 1).expect("upsert");
                buf.clear();
                peak.lock().unwrap().sample(store);
            };
            for row in rx {
                buf.push(row);
                if buf.len() >= BATCH {
                    flush(&mut buf);
                }
            }
            flush(&mut buf);
        });
        let dry = env("FERRY_BENCH_DRY").is_some();
        let visit = |path: &Path, file: &MftFile| {
            if !dry || file.is_dir {
                let _ = tx.send((record(path, file), "/".to_owned()));
            }
            true
        };
        match index {
            Read::Twice(f) => f.walk(&vol, root, false, visit).expect("walk"),
            Read::Once(i) if variant == "keep" => {
                i.walk(root, visit).expect("walk");
                peak.lock().unwrap().sample(store);
                drop(i);
            }
            Read::Once(i) => i.walk_releasing(root, visit).expect("walk"),
        }
        drop(tx);
    });
    let walked = started.elapsed() - read;
    store.trim();
    let settled = LIVE.load(Ordering::Relaxed) - base;
    let rss_peak = max_rss().saturating_sub(rss_before);
    let (parts, len, ..) = store.0.memory_report();
    let held: usize = parts.iter().map(|p| p.held).sum();
    println!(
        "{variant}: {len} entries ({} records), shuffle {shuffle}, jump {jump}, up {up}: peak {} (macOS RSS {}), table {}, settled {} (store {}); read {:.1} s, walk {:.1} s",
        vol.records(),
        mb(peak.lock().unwrap().peak),
        mb(rss_peak),
        mb(table),
        mb(settled),
        mb(held),
        read.as_secs_f64(),
        walked.as_secs_f64(),
    );
}

fn record(path: &Path, file: &MftFile) -> FileRecord {
    FileRecord {
        id: None,
        path: path.to_string_lossy().into_owned(),
        name: path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        extension: path.extension().map(|e| e.to_string_lossy().to_lowercase()),
        size_bytes: file.size,
        mtime: file.mtime,
        ctime: file.ctime,
        is_dir: file.is_dir,
        is_hidden: false,
        is_symlink: file.is_symlink,
        attrib_bitmask: 0,
        content_indexed: false,
        tantivy_id: None,
        indexed_at: 0,
        archive_path: None,
    }
}
