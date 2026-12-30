# Benchmarks

fsd's indexing, searches and memory. Each section says which computer and build
it's from:

| Computer                            | Measured                   |
| ----------------------------------- | -------------------------- |
| [Mac](#mac) (M1 Pro)                | 28 December 2026           |
| [Windows](#windows) (i7-10700K)     | 22 November 2026 or before |
| [All of C:, in CI](#all-of-c-in-ci) | 1 and 2 December 2026      |
| Linux                               | not yet                    |

The Windows numbers are older than the Mac's, and fsd has changed since: don't
compare the two. How to rerun everything is in
[DEVELOPMENT.md §8](DEVELOPMENT.md#8-benchmarks).

## Mac

**Machine:** M1 Pro (8 cores, 16 GB), internal disk (APFS), macOS 27.2.1,
release fsd built from `792d9e39`, 28 December 2026. **It wasn't idle**: the
installed fsd and macOS's own storage and indexing work ran too, with a load
average of 9 to 21 for the first two tables and 20 to 43 for live changes and
2M entries.

fsd watched `/System/Library` (456,746 entries: 296,273 files, 160,473 folders)
with an index of its own and content indexing off. Three runs, each from an
empty index; ranges are over the runs.

| Stage                              |                                    Result |
| ---------------------------------- | ----------------------------------------: |
| Crawl                              |               **3.2–3.3 s** (18–19 s CPU) |
| Peak memory, crawl                 |                                  71–74 MB |
| Memory, idle after the crawl       |                                  72–76 MB |
| CPU, 3 s idle                      |                                    0.01 s |
| `index.fsid`                       |                  **3.7 MB** (8.1 B/entry) |
| 8 clients searching for 15 s       | 474–491/s, p50 1.0–1.4 ms, p99 139–147 ms |
| Peak memory, 8 clients             |                                120–125 MB |
| Clean stop                         |                               0.05–0.06 s |
| Restart until it answers           |                                    0.05 s |
| Restart until caught up (FSEvents) |                                     0.3 s |
| Peak memory, restart               |                                  58–60 MB |

**Crawl threads** (`indexer.crawl_threads`), measured again on 30 December 2026
with macOS 27.2.1 and fsd from `0c48b490`: `/System/Library`, each run from an
empty index, five runs for each count in rotating order after one to warm the
disk's cache. Load average 2 to 8, most of it these runs. Medians, with the
range of the times:

| Threads |              Crawl | User CPU | System CPU |
| ------: | -----------------: | -------: | ---------: |
|       2 | 5.52 s (5.32–5.59) |   1.46 s |     10.1 s |
|       4 | 3.45 s (3.40–3.49) |   1.58 s |     12.4 s |
|       6 | 2.97 s (2.96–3.01) |   1.85 s |     15.3 s |
|       8 | 2.83 s (2.77–2.86) |   1.81 s |     16.6 s |
|      12 | 2.75 s (2.74–2.83) |   1.80 s |     16.6 s |

The default, a thread for each core (8 here), is the fewest within 5% of the
fastest, so it stays. 4 threads take a quarter less system CPU and 22% longer. A
cold cache wasn't measured.

The three runs' medians of 15 searches each over `/search`, 100 results asked:

| Query                                  |        ms |
| -------------------------------------- | --------: |
| `zzqx` (no match)                      |       0.3 |
| `*.zzq` (no match)                     |   0.3–0.4 |
| `readme`                               |   2.1–2.5 |
| `sort:name readme`                     |   2.1–2.6 |
| `*.rs` (no match)                      |   1.1–1.6 |
| `*.toml` (no match)                    |       0.6 |
| `ext:rs` (no match)                    |       0.2 |
| `ext:md \| ext:toml`                   |   1.2–1.8 |
| `!ext:rs size:>100kb`                  |       0.3 |
| `size:>1mb`                            |       0.5 |
| `dm:today`                             |   1.4–1.9 |
| `parent:/System/Library/Frameworks`    |   0.2–0.3 |
| `under:` one framework, `zzqx`         |       0.2 |
| `path: zzqx` (no match)                |   6.4–6.6 |
| `path:/System/Library/zzqx` (no match) |       0.3 |
| `depth:99` (no match)                  | 16.8–17.7 |
| `fuzzy:main`                           | 20.1–20.3 |
| `dupe: count:10`                       | 13.6–14.0 |
| `sizedupe: count:10`                   |   4.7–4.8 |

`path:/System/Library/zzqx` was measured later the same day, after a fix: it took
18 ms in the build above. A `path:` prefix gathered the folder's entries up to an
eighth of the index, threw them away when there were more, and then read every
entry. It now gathers only the folder's children whose names start as the prefix
does, and what's under them.

The searches a second can't be compared with
[14 December's](#what-changed-the-searches), which used another mix of queries.

### Live changes on the Mac

`python3 -I scripts/bench-live.py target/release/fsd --backends native`, three
runs: 40 folders × 1,000 files a burst, timed until a search returns the
expected count.

| Scenario                       | FSEvents (`native`) |
| ------------------------------ | ------------------: |
| One new file until searchable  | 223–224 ms, max 240 |
| 40 folders created             |           2.4–4.1 s |
| Those folders deleted          |           0.9–2.1 s |
| 40,000 files in one folder     |          7.9–12.0 s |
| Those files deleted one by one |           4.2–6.2 s |
| Folder of 1,000 files renamed  |               0.3 s |

- 200 ms of the first row is the debounce window.
- FSEvents dropped events under these bursts, and fsd ran 7 or 8 recovery scans
  a run. Every search still came to the right count. On 14 December, with one
  recovery in the run, 40,000 files in one folder took 3.5 s and their deletion
  4.2 s.
- fsd itself isn't what got slower: that day's build (`4d03bebc`), run again on
  28 December, needed 13 recoveries and stopped at 39,972 of the 40,000 files.
  macOS dropped as many events for a small test program that did nothing with
  them, and its `fseventsd` was at about 190% CPU.
- The times depend on what else the Mac does. In five more runs that day, at a
  load average of 6 to 58, the 40,000 files took from 1.9 to 44 s: FSEvents can
  deliver nothing for over 10 s, and only then report what it dropped.

### A burst in a folder left out

Changed after the table above, which has no left-out folder in it. fsd used to
follow the whole watch path, so 30,000 files made and deleted in a folder its
settings leave out filled FSEvents' buffer, and fsd scanned for what was lost.
It now follows the folders around that one. Two rounds each on 28 December 2026,
the two builds with the same settings, 101 other changes made during the burst;
a pair is the two rounds.

| Watching                          | Build  | Losses | Scans | fsd's CPU    | All 101 seen after |
| --------------------------------- | ------ | -----: | ----: | -----------: | -----------------: |
| The whole disk, load 64 to 72     | before |   5, 1 |  4, 1 | 74.3, 19.7 s |         7.4, 6.3 s |
|                                   | now    |   0, 0 |  0, 0 |   0.4, 0.2 s |        23.6, 7.0 s |
| One folder tree, load 50          | before |   7, 7 |  6, 7 |   2.4, 3.1 s |         1.3, 0.6 s |
|                                   | now    |   0, 0 |  0, 0 |   0.1, 0.2 s |       10.8, 28.8 s |

- Nothing was missed, but the last changes came later: macOS delivers late
  under load, and the scans used to find those changes before it did.
- Only a folder left out by its full path is kept out so. A burst under
  `**/target/**` still ends in a scan.
- An idle Mac wasn't measured. Why it's done this way:
  [technical-choices.md](../technical-choices.md#the-mac-and-bursts).

### What changed the searches

Measured back to back on the same Mac on 14 December 2026, the code before the
changes built from `77d5e3ba`. A debug Ferry used about a core throughout.

- A `path:` contains term reads each entry's tail against what is already known
  of its folder (whether its path matched, and its last bytes, where a match
  could cross into the tail), instead of building each folder's path.
- `parent:`, `under:` and a `path:` prefix read the folder's own entries when
  they are under an eighth of the index, instead of scanning every entry.
- A scan's own thread scans its blocks, and pool workers join only when idle. A
  round handed to the pool used to queue behind the blocks other queries had
  split there.

| Stage                                |                     Before |                    After |
| ------------------------------------ | -------------------------: | -----------------------: |
| Searches under load                  |    596–716/s, p99 75–88 ms | 1,710–1,745/s, p99 23 ms |
| `path: zzqx` under load (p99)        |                  95–113 ms |                 30–32 ms |
| `readme` under load (p99)            |                   59–64 ms |                 16–18 ms |
| `path: zzqx`                         |                      18 ms |               6.3–7.0 ms |
| `path:/System/Library/zzqx`          |                      26 ms |               9.3–9.7 ms |
| `parent:/System/Library/Frameworks`  |                     1.9 ms |                   0.3 ms |
| Ferry's folder filter, one framework | 26 ms (a `path:` contains) |        0.4 ms (`under:`) |

The scheduling alone, with the new matching on both sides: 8–10% more searches a
second and `readme`'s p99 from 31 to 20 ms, while the quickest queries' p99 rose
from about 7 to 11 ms, as each query's own thread now competes with the pool for
the 8 cores. `cargo bench --bench memory_search` on both: `path: zzqx` 9.3 → 7.1
ms, `parent:` 3.4–3.5 → 0.7 ms, `path:/zzqx` 12.4 → 6.1 ms: it was a contains
with a separator, and is now read from the path's start (a plain `path:zzqx`
still finds it anywhere).

### The debounce window, 500 or 200 ms

`follow_bench`
(`cargo run --release -p ferry-core --features fsd --example follow_bench -- --fsd PATH --window MS`),
macOS on 26 December 2026, on a busy machine: how long after a file is made
Ferry hears of it from fsd (median), and fsd's CPU time while about 220 files a
second are written and moved into place.

| `debounce_ms` | Told after | CPU, empty index, 8 s | CPU, 100,000 files indexed, 10 s |
| ------------- | ---------: | --------------------: | -------------------------------: |
| 500           |     525 ms |                0.16 s |                           0.19 s |
| 200           |     223 ms |                0.22 s |                           0.28 s |
| 100           |     122 ms |                0.26 s |                     not measured |

200 ms is the default since: 0.3 s sooner, for 3% of a core rather than 2% while
files keep changing. Folders the system tells Ferry of itself
(`platform::follow_folders`) were told within 3 ms.

On 28 December, at 200 ms: told after 219 ms (median of 8 files), with 0.28 s of
CPU over 10 s on an empty index and 0.32 s with 100,000 files indexed.

## Windows

**Machine:** Intel i7-10700K (8C/16T), 32 GB RAM, Windows 11 Pro 26100, index
and tree both on `C:` (NTFS). Not elevated, so catch-up used the timestamp scan
and the crawl used the directory walk (no USN journal, no file table). The
numbers are from the second of two runs in a row, with a warm file cache.

Summary and live-change tables measured 2026-11-22 on `d7f961b` with
`watcher.backend = "native"` (the default since); the
[query latency](#end-to-end-query-latency-cwindows) and
[process profile](#process-profile-cwindows) are from `1c734c7` plus the
optimizations listed in [Findings](#findings).

### Summary

`scripts\bench.ps1 windows -TargetDir C:\Windows` (defaults: 8 clients, 20 s
load, 15 s idle, 5 iterations); C:\Windows is 348,615 entries.

|                                        |                                 Result |
| -------------------------------------- | -------------------------------------: |
| Crawl                                  |            **4.8 s** (73.3k entries/s) |
| Peak working set, whole run            |                             **105 MB** |
| Working set, idle after crawl          |                                  71 MB |
| Index on disk                          | **6.2 MB** `index.fsid` (18.7 B/entry) |
| Restart catch-up, all 9 checks visible |                              **3.0 s** |
| Clean stop (Ctrl+C)                    |                                  1.1 s |
| 8-client load, 20 s                    |                  211 req/s, p50 2.8 ms |

### How it moved

| Measure       | 29e870f | 1c734c7 |   6464789 | d7f961b, `native` |
| ------------- | ------: | ------: | --------: | ----------------: |
| Catch-up      |   7.7 s |   7.7 s | **2.9 s** |             3.0 s |
| 8-client load |       – |       – | 104 req/s |     **211 req/s** |
| Crawl         |   4.9 s |   4.9 s |     4.4 s |             4.8 s |

The 6464789 column is before the rebase onto the fuzzy-search work (`16968e5`);
the load gain in the last column is that work plus `notify`'s watcher no longer
running (on `16968e5` with `notify`: 168 req/s).

### Live changes per watcher backend

`python -I scripts/bench-live.py target/release/fsd.exe --backends notify,native,usn --es es.exe`
from an elevated console, on `d7f961b`. A fresh temp folder per backend;
Everything 1.5 (the installed one, which reads the USN journal) is polled through `es.exe`, which adds about 36 ms per poll. Times are until a
search returns the expected count; "stale" is what was still indexed after 15 s
without progress. Bursts are 40 folders × 1,000 files.

| Scenario                         |         `notify` | `native` |     `usn` | Everything |
| -------------------------------- | ---------------: | -------: | --------: | ---------: |
| One new file until searchable    |    576 ms median |   520 ms |    552 ms |     695 ms |
| 40 folders created               |            0.5 s |    0.5 s |     0.5 s |      0.6 s |
| Those folders deleted (`rmtree`) | **39,528 stale** |    0.5 s |     0.6 s |      0.6 s |
| 40,000 files in one folder       |            0.9 s |    0.5 s |     0.5 s |      0.9 s |
| Those files deleted one by one   | **39,563 stale** |    0.3 s |     0.3 s |      0.6 s |
| Folder of 1,000 files renamed    |            0.8 s |    0.6 s |     0.6 s |      0.6 s |
| fsd CPU over all scenarios       |           45.8 s |    8.1 s | **5.3 s** |          – |
| fsd CPU, 10 s idle               |            16 ms |     0 ms |     31 ms |          – |

- These are three watchers fsd had then. It now has `native` and `folders`;
  `notify` and `usn` are other names for `native`.
- `notify` loses nearly every delete in a burst. Its Windows backend reads into
  16 KiB and handles each event (debouncer bookkeeping included) before it reads
  again, and drops the overflow without a signal. It also costs 5–9× the CPU of
  the other two for the same changes.
- `native` (`watcher/live/rdcw.rs`, the default on Windows) never overflowed
  here, even with a 4 KiB buffer: it starts the next read before parsing the
  last one.
- `usn` (`watcher/live/usn.rs`) reads the whole volume's journal, so it spends a
  little CPU on unrelated changes when idle (31 ms per 10 s here), and the least
  while busy.
- Forced loss: fsd suspended while `del /q` removed 20,000 files from one
  folder. `native` (64 KiB buffer) reported the overflow, its recovery scan took
  0.4 s, and the index was right 0.6 s after resume. `usn` needed no recovery:
  the journal still held every delete, read 0.6 s after resume.

### End-to-end query latency, `C:\Windows`

`scripts/bench.ps1 windows`, 5 iterations of 100 results each, client-side
median (first run; the post-restart run is within noise of it).

| Query                  |   ms |
| ---------------------- | ---: |
| `*.rs`                 |  4.4 |
| `*.toml`               |  3.4 |
| `size:>1mb`            |  2.9 |
| `dm:today`             |  3.4 |
| `ext:rs`               |  3.4 |
| `fuzzy:main`           | 82.2 |
| `!ext:rs size:>100kb`  |  2.8 |
| `ext:md \| ext:toml`   |  3.8 |
| `zzqx`                 |  4.3 |
| `readme`               |  6.0 |
| `depth:99`             | 12.3 |
| `dupe: count:10`       | 41.9 |
| `parent:C:\Windows`    |  2.7 |
| `path:C:\Windows\zzqx` | 11.0 |

### Process profile, `C:\Windows`

CPU % is of one core (1600 % = all 16 threads).

| Phase            |   Time |    CPU | Peak working set |
| ---------------- | -----: | -----: | ---------------: |
| Crawl            |  4.3 s |  673 % |            78 MB |
| Idle             | 15.3 s |    0 % |            66 MB |
| 8-client load    | 20.6 s | 1364 % |            93 MB |
| Restart catch-up |  2.3 s |  880 % |            74 MB |

Catch-up is now cheaper than the crawl: it lists every folder but writes only
what changed.

## All of C:, in CI

The `windows-everything` job of `.github/workflows/fs.yml` on three pushes to main: `15317df` (run 46618135176),
`23df8bf` (46667340181) and `af14ee8` (46789667077), 2026-12-01 to 02. GitHub's
`windows-latest`: Windows Server 2025, 4 vCPUs (AMD EPYC 7763 or 9V74, whichever
the runner had), 16 GB, elevated, content off. C: holds about 1.44M entries
(1.23M files, 214k folders). Ranges are over the three runs; one value means
they agreed within a few percent.

|                                           |         Everything 1.4.1 |                        fsd |
| ----------------------------------------- | -----------------------: | -------------------------: |
| Index all of C: from the file table       | 14.0 s / 85.6 s / 80.4 s |              **5.7–6.7 s** |
| File table read alone                     |                        – |                  3.5–3.8 s |
| Working set once built, `af14ee8`         |                   139 MB |                     136 MB |
| Peak working set, whole run               |                   233 MB |                     263 MB |
| Index on disk                             |     53.4 MB (37 B/entry) | **15.5 MB** (11.2 B/entry) |
| Restart, all 9 changes visible, `af14ee8` |                   0.90 s |                 **0.69 s** |

- Everything runs first in its job, so its file table read is the cold one, and
  fsd follows it. That may explain part of the gap; it does not explain the
  14 s / 80 s spread between Everything's own runs, which we have not looked
  into.
- fsd peaks during the crawl (260 MB) and settles at 136 MB; its own count of the
  store is 114 MB (records 66, names 36, path index 10).

Queries that match nothing make each tool look at every entry, so they compare
fairly; queries with hits do not, as `es.exe` returns every hit and fsd 100.
Median ms on `af14ee8`, first start. Everything's figures have `es.exe`'s own
43.6 ms (its time for an empty query) taken off.

| Query (no match unless noted) | Everything |     fsd |
| ----------------------------- | ---------: | ------: |
| `zzqx`                        |         95 | **1.3** |
| `depth:99`                    |         51 |  **36** |
| `path:C:\zzqx`                |        189 |  **32** |
| `dupe: count:10` (10 hits)    |        392 | **168** |

8 clients for 5 s: 97–112 req/s (p50 21–44 ms), on 4 vCPUs against 16 threads in
the C:\Windows run above.

Arke (Windows only) publishes about 10 s and 130 MB for a whole-disk index of
about 4M files on an i9-13900 with a 990 PRO, from its own file table service.
That is about 400k entries/s, against fsd's 215k on four cloud vCPUs. The
machines differ too much to call either faster; a run of both on one machine
would settle it.

## Release binaries

`cargo build --release`, stripped (`strip = true`), x86_64-pc-windows-msvc.
Sizes in MiB.

| Binary             |  Size |
| ------------------ | ----: |
| `fsd.exe`          | 20.03 |
| `fs-ext-sftpd.exe` |  6.47 |
| `fs.exe`           |  1.80 |

## `index.fsid` size

| Index                                 |   Entries | `index.fsid` | Per entry |             Save |              Load |
| ------------------------------------- | --------: | -----------: | --------: | ---------------: | ----------------: |
| Real tree, `C:\Windows` + fixture     |   348,610 |       6.2 MB |    18.7 B |  (in 1.1 s stop) |  (in 0.5 s start) |
| Synthetic, `benches/memory_search.rs` | 2,000,000 |     28.5 MiB |    14.9 B |           555 ms |            272 ms |
| `/System/Library`, Mac                |   456,746 |       3.7 MB |     8.1 B | (in 0.05 s stop) | (in 0.05 s start) |
| Synthetic, Mac                        | 2,000,000 |     18.9 MiB |     9.9 B |           284 ms |            136 ms |

The first two rows are from the Windows computer with version 5, the last two
from the Mac on 28 December with version 6.

Format version 5 compresses the body as one zstd frame
([index-fsid-format.md](reference/index-fsid-format.md)); against the
uncompressed version 4 the synthetic file went from 107.2 MiB to 28.5 MiB,
saving from 248 ms to 555 ms and loading from 342 ms to 272 ms (two threads).
Saving only runs at shutdown and every `store.snapshot_interval_secs`.

Version 6 cuts the parts into 16 KiB blocks compressed alone, so the file can be
read in place, and numbers entries folder by folder, so a query touches fewer
blocks. A real 1,124,496-entry index went from 18.3 MB to 17.5 MB, loading from
130 ms to 100 ms (blocks decompressed in parallel), and saved in 125 ms
(`a_real_index_saves_as_version_6`, release build, M-series Mac). Why 16 KiB:
[Choosing the blocks](reference/index-fsid-format.md#choosing-the-blocks).

The full-text index (Tantivy) was empty in the `C:\Windows` runs, which hold
nothing that matches the default `content.extension_limits`.

## 2M entries (criterion)

`cargo bench -p fs-daemon --bench memory_search`, median of 15 samples: on the
Mac on 28 December 2026 (`792d9e39`, load 20 to 41), and on the Windows computer
on `29e870f`.

| Query                                  |          Mac, now | Windows, `29e870f` |
| -------------------------------------- | ----------------: | -----------------: |
| `readme` (contains, common)            |             74 µs |              92 µs |
| `zzqx` (contains, no match)            |            100 µs |             8.9 ms |
| `*.pdf` (suffix, common)               |             39 µs |              82 µs |
| `*.zzq` (suffix, no match)             |             94 µs |             7.8 ms |
| `*report*zzq*`                         |            104 µs |            17.8 ms |
| `"zzqx.txt"` (whole name)              |            101 µs |             9.1 ms |
| `ext:zzq`                              |             13 µs |             6.0 ms |
| `path:/zzqx` (prefix, no match)        |            6.4 ms |            11.0 ms |
| `path:/bench/report` (prefix, common)  |             78 µs |              73 µs |
| `path: zzqx` (path contains)           |            7.4 ms |             9.0 ms |
| `parent:` (shared prefix / one folder) | 0.75 ms / 0.77 ms |    7.5 ms / 8.0 ms |
| `depth:` (no match)                    |            7.4 ms |             9.1 ms |
| `sort:name readme`                     |            6.1 ms |             8.4 ms |
| `sort:size readme`                     |            2.0 ms |             2.0 ms |
| `sort:size` (all)                      |             62 µs |              97 µs |
| `sort:dm zzqx`                         |            112 µs |             9.5 ms |
| `sizedupe: count:100`                  |             19 ms |             127 ms |
| Engine, REST, IPC, no match            |  461, 226, 343 µs |   8.51, 8.72 ms, - |
| Engine, REST, IPC, 100 hits            |   51, 154, 120 µs |      96, 277 µs, - |

- A name that isn't there is found missing in about 0.1 ms, as each block of
  entries keeps a filter of what its names hold and is skipped without being
  read (`name_filter.rs`). These names are made of 20 words, which suits the
  filter; the [real tree](#mac) took 0.3 ms for 457,000 entries.
- `path:/bench/report` was measured after the fix [above](#mac): it took 1.9 ms
  before. An unsorted search of a big folder now reads the index's first 4,096
  entries, and gathers the folder only when those don't fill the page.
- What still reads every entry takes 6–8 ms, under the 50 ms target.
- REST adds about 0.1 ms for 100 hits, and IPC 0.07 ms. The no-match row of
  the three is too noisy to order them.

## Findings

1. **Catch-up opened every folder (fixed).** A folder's times in its parent's
   listing are a copy NTFS does not refresh when the folder's contents change,
   so the timestamp scan asked each folder for its own: `symlink_metadata`, then
   `GetFileAttributesExW` (`1c734c7`). Both open the folder, about 155 µs each,
   which was 2.5 s of the 7.5 s scan of C:\Windows's 167k folders;
   `GetFileAttributesExW` saved nothing. A folder's listing begins with its own
   `.` entry, which carries the current times (checked: it changes when a child
   is added, renamed or deleted; the parent's copy does not).
   `watcher/journal/scan/walk.rs` now lists folders with `FindFirstFileExW` and
   reads `.`; `ignore` and `std::fs::read_dir` drop that entry. The walk alone
   takes 2.7 s against 5.0 s for `ignore`, and catch-up went from 7.7 s to 2.9 s
   with 9/9 checks. Unlike the `ignore` walk then, it does not honour `.ignore`
   files; no walk does now.
2. **Fixed: a directory deleted while `fsd` was stopped could leave its contents
   in the index.** A live watcher event during the timestamp scan ran the
   stale-sibling sweep, which removed the vanished directory's row only; the
   catch-up plan then never saw its children. The sweep now calls `remove_path`.
   Regression test:
   `indexer::crawler::tests::sibling_sweep_removes_a_vanished_directory_with_its_contents`.
3. **Fixed: `bench-query.ps1` and `bench.ps1` read the wrong log.** Both waited
   for readiness lines in `daemon*.out.log`, but the daemon logs to stderr, so
   `bench-query.ps1` always timed out after 600 s and `bench.ps1` never noticed
   a reused index.
4. **Benchmark harness:** when `bench-windows.ps1` is started from Git Bash (or
   another host that ignores Ctrl+C), the daemon inherits "ignore Ctrl+C", the
   clean stop fails and the script kills it. fsd then never writes
   `index.fsid`. Run it from a normal PowerShell or Windows Terminal window.
