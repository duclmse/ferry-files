# Benchmarks

How long Ferry's own work on the computer takes. The search daemon's numbers
(indexing, queries, memory, and beside Everything) are in
[fs/BENCHMARKS.md](fs/BENCHMARKS.md).

**Machine:** M1 Pro (8 cores, 16 GB), internal disk, macOS 27.2.1, release build
of `792d9e39`, 28 December 2026, unless a section says otherwise. Windows and
Linux haven't been measured yet. **It wasn't idle**: fsd, installed as Ferry's
search service, and macOS's own work ran too, and the load average was 22 to 52.

## Copying

`ops_bench --copies 5`, run twice, each time the median of 5 rounds. The system's
copy is `cp -R`.

| Case                                      |  Ferry, two runs | The system's copy |
| ----------------------------------------- | ---------------: | ----------------: |
| 10,000 files of 4 KB                      | **1.34, 1.16 s** |      5.85, 4.15 s |
| Mixed: 5,000 files of 4 KB and 4 of 64 MB | **0.80, 0.69 s** |      2.44, 2.46 s |
| Replacing 5,000 files, each one backed up |     4.56, 3.97 s |         not timed |

Reading every copy back to check it takes the mixed copy from 0.56 to 1.19 s
(one round).

### How many files at once

`ops_bench --compare 7` on the same Mac, built from `c3490531` (load 9 to 26):
10,000 files of 4 KB, the median of 7 rounds, the cases taking turns.

| At once            |   Time |       Range |
| ------------------ | -----: | ----------: |
| 4                  | 1.35 s | 1.18–1.73 s |
| 8                  | 1.32 s | 0.97–1.44 s |
| 16                 | 1.28 s | 0.96–1.38 s |
| as Ferry picks (4) | 1.50 s | 1.18–1.79 s |
| `cp -R`            | 4.11 s | 3.75–6.96 s |

Ferry's pick is 4 here too, so the first and fourth rows are the same work: more at
once gained less than those two differ by, and the Mac stays at 4. Linux hasn't
been measured and stays at 4.

On Windows an NVMe disk inside the computer gets one for each processor thread, from
4 to 16, and fewer (down to 4) while the processors are 90% busy or the memory 92%
used. **That hasn't been measured or run on Windows yet**: the numbers it starts from
are rustyfiles'. To measure it, on the disk to be measured (`TMP` picks another):

```powershell
$env:TMP = "D:\scratch"    # an existing folder; leave out for the system's disk
cargo run --release -p ferry-core --example ops_bench -- --compare 5
```

Settings > Files > Test the speed does a shorter one in the app, and copies its results.

## Duplicates and pictures

`ops_bench`, one run.

| Work                                     |      Result |
| ---------------------------------------- | ----------: |
| Find the duplicates among 10,008 files   |      0.59 s |
| Thumbnail of a 4032×3024 JPEG            |       63 ms |
| Thumbnails, 7 at once                    | 62 a second |
| Preview of the same JPEG, fitted to 2560 |       74 ms |

## Listing a folder of 100,000 items

`list_bench`: read, sorted and encoded as JSON, without drawing it. Two passes
at a load of 22 to 52, medians of 5 runs each; the fastest run is in brackets.

| Pass |         Read |       Sort |  JSON |        Total |
| ---- | -----------: | ---------: | ----: | -----------: |
| 1    | 394 ms (291) | 24 ms (17) | 24 ms | 477 ms (331) |
| 2    | 488 ms (441) | 30 ms (20) | 23 ms | 531 ms (487) |

- The sort took 134–152 ms before it used every core
  ([below](#beside-rustyfiles-on-one-mac)).
- Reading follows how busy the computer is: at a load of 6 to 20 it took 184 ms
  ([below](#beside-rustyfiles-on-one-mac)). It needs running on an idle computer.

## Archives

After `9060824d`, 28 December 2026, on the same Mac, busy (load 46 to 66). Medians
of two runs, 13 rounds each, the programs taking turns; rustyfiles is its own archive
crate at `fc23e843`. "Ferry before" is `b7bfd044`, and `ditto`, the system's tool, was
timed earlier the same day.

| Work                                    | Ferry before |             Ferry |    rustyfiles | `ditto` |
| --------------------------------------- | -----------: | ----------------: | ------------: | ------: |
| Make a ZIP of 10,000 text files of 8 KB |        6.6 s |   **0.27–0.33 s** |        0.41 s |  10.9 s |
| Unpack it                               |       30.7 s |       0.64–0.80 s |   0.71–0.78 s |  13.0 s |
| Make a ZIP of 4 files of 50 MB          |        2.4 s |   **0.44–0.46 s** |   0.72–0.73 s |   5.6 s |
| Unpack it                               |       0.68 s | **0.086–0.087 s** | 0.098–0.100 s |  0.36 s |

Unpacking many small files is a tie: each program was ahead in one of the two runs.

A ZIP, `.tar.gz` and `.tar.zst` are compressed on every core. A `.tar.bz2` isn't: that
takes several bzip2 streams in one file, and some programs read only the first.

Copying text files of 8 KB out of a `.tar.gz` used to unpack it from its start for each
file, so the time grew with the square of their number. Now it's gone through once:

| Files | Before |        Now |
| ----: | -----: | ---------: |
|   250 | 0.84 s | **0.04 s** |
|   500 | 2.82 s | **0.06 s** |
| 1,000 | 10.6 s | **0.11 s** |

## Going through folders

The same work and Mac, on Ferry's own `target` (about 170,000 items), medians of 5. The two
columns were timed in different runs, at different loads.

| Work                            | One folder at a time |     Several |
| ------------------------------- | -------------------: | ----------: |
| Find by name, without the index |               1.25 s | 0.46–0.93 s |
| List everything for a copy      |               2.06 s | 0.57–0.61 s |

## Beside rustyfiles, on one Mac

[rustyfiles](https://github.com/gelenmedya/rustyfiles) at `fc23e843`, on the same
M1 Pro and the same files, taking turns, with Ferry's change to `sort_listing`
(below). fsd was stopped, the load was 6 to 20, and macOS's Storage settings and
photo analysis still took about 2 of the 8 cores. Medians of 15 rounds for folders,
5 and 4 for copies; the range is in brackets.

| Work                                    |                  Ferry |         rustyfiles | `cp -R` |
| --------------------------------------- | ---------------------: | -----------------: | ------: |
| Open a folder of 10,000 items           |      **18 ms** (16–19) |      24 ms (23–25) |       - |
| Open a folder of 100,000 items          |   **208 ms** (191–224) |   246 ms (240–256) |       - |
| of that, reading it                     |             **184 ms** |             199 ms |       - |
| of that, sorting it                     |          **16 + 3 ms** |              47 ms |       - |
| Copy 10,000 files of 4 KB               | **1.21 s** (1.09–1.42) | 1.47 s (1.31–1.54) |  2.92 s |
| Copy 5,000 files of 4 KB and 4 of 64 MB |     0.78 s (0.53–0.79) | 0.71 s (0.62–0.79) |  1.59 s |

The mixed copy is too close to call. A busier run (load 21 to 55) had Ferry ahead on
both copies, 1.21 against 1.81 s and 0.76 against 0.96 s.

- **Opening** is the work before anything is drawn: `Device::listdir` and then the
  app's own sort, against rustyfiles' `Folder::open`. The parts were timed alone,
  so they don't add up exactly.
- **Ferry sorts twice**: `Device::listdir` with `sort_listing`, then the app in the
  order its columns ask for. `sort_listing` used to run on one thread and lowercase
  both names again at every comparison: 132 ms, and 322 ms to open the folder, in
  the same run. It now lowercases each name once and uses every core from 10,000
  items.
- **Reading**: Ferry asks for many items' details in one call
  (`getattrlistbulk`), rustyfiles for each item's on every core.
- **Copying**: both clone files on APFS, so no contents are written. Ferry copies
  4 small files at once, rustyfiles makes one `copyfile` call for the whole folder.
  Bare clones on 4 threads took 0.93 s and 0.31 s: the rest of Ferry's time is
  its temporary names, checks and progress.
- rustyfiles' copy is its call and flags (`Transfers.swift`) made from Rust,
  without its progress callback, and Ferry's app sort is a copy of `ferry-ui`'s.
  Neither window was timed.

## Beside rustyfiles' published numbers

These are the ones its README publishes, from a Ryzen 7 9800X3D with 32 GB, NVMe
SSDs and Windows 11. **The computers, systems and tests differ, so no row says
which app is faster**: the section above does, for a Mac.

| Work                            |                 Ferry |                                    rustyfiles | What differs                                                                                           |
| ------------------------------- | --------------------: | --------------------------------------------: | ------------------------------------------------------------------------------------------------------ |
| Copy 10,000 small files (40 MB) |           1.16–1.34 s |                                     **1.0 s** | Ferry: within one disk. rustyfiles: from one SSD to another                                            |
| The same, the system's tools    |     `cp -R` 4.2–5.9 s | File Explorer 17.0 s, `robocopy /MT:16` 1.0 s | What each is compared with                                                                             |
| Read a folder of 100,000 items  |            184–488 ms |                                    **~70 ms** | Ferry: a busy computer                                                                                 |
| Open that folder in a window    |             not timed |              101 ms, 237 ms from a cold start |                                                                                                        |
| A JPEG's preview                |      74 ms, 4032×3024 |                           24–86 ms, 3840×2160 | rustyfiles: from the key press to the picture shown. Ferry: making the picture alone                   |
| Search by name                  | 1.3 ms, 1.44M entries |                          0.38 s, 3.6M entries | Ferry: fsd's answer alone, for a word not there. rustyfiles: until the results on screen stop changing |
| The index in memory             | 114 MB, 1.44M entries |                       **61 MB**, 4.8M entries | rustyfiles: a name index. fsd's has records and a path index too                                       |

Beside its own system's usual copy, Ferry is 2.4 to 4.4 times as fast on small files
and rustyfiles 17, but File Explorer is a much slower thing to beat than `cp -R`:
`robocopy` ties with rustyfiles.

## Run them yourself

Both make their files in the system's temporary folder and delete them after.
`HOME` is a scratch folder so that your own caches and backups are left alone.

```sh
cargo build --release -p ferry-core --example list_bench --example ops_bench
target/release/examples/list_bench
HOME=$(mktemp -d) target/release/examples/ops_bench --copies 5
HOME=$(mktemp -d) target/release/examples/ops_bench
```
