# Technical choices

What was chosen at each stage of Ferry and its search daemon fsd, what else was
considered, what it gained, and what it costs elsewhere. It's for someone about
to change one of these parts.

- Numbers are from the commit named beside them, on the computer it was measured
  on, mostly an M1 Pro that wasn't idle. Current ones, with their conditions, are
  in [benchmarks.md](benchmarks.md) (the app) and
  [fs/BENCHMARKS.md](fs/BENCHMARKS.md) (fsd).
- "Not measured" and "not recorded" mean that: nobody has the number or wrote
  the reason down.
- Dates are the commits'. fsd had a repository of its own until 25 November 2026.

| Stage                                                       | When           | Main choice                                              |
| ----------------------------------------------------------- | -------------- | -------------------------------------------------------- |
| [1. fsd's index](#1-fsds-index)                             | November, on   | All entries in memory, packed; no database               |
| [2. Searching](#2-searching)                                | November, on   | Read less: filters, folder links, prefixes               |
| [3. The saved index](#3-the-saved-index)                    | November, on   | One file of small compressed blocks                      |
| [4. Crawling](#4-crawling)                                  | November, on   | A parallel walk; the NTFS file table on Windows          |
| [5. Following changes](#5-following-changes)                | November, on   | Each system's own change log, with a scan as the net     |
| [6. fsd's APIs and extensions](#6-fsds-apis-and-extensions) | November, on   | Thin client; extensions as programs                      |
| [7. The app](#7-the-app)                                    | 18 November on | Tauri first, then GPUI on a backend without a UI         |
| [8. File operations](#8-file-operations)                    | 18 November on | Check, back up, write beside, rename; then in parallel   |
| [9. Archives](#9-archives)                                  | December       | A ZIP crate of Ferry's own; RAR in Rust                  |
| [10. Previews and media](#10-previews-and-media)            | December       | C libraries loaded at runtime, never linked              |
| [11. Databases](#11-databases)                              | December       | Server drivers as separate programs                      |
| [12. Pictures, networks, scripts](#12-pictures-networks-scripts) | December  | Local first, and what opens the network is limited       |

## What the speed came from

Most of the gains are one of six ideas. The last column is who pays.

| Idea                                       | Example                                                              | Cost elsewhere                                                              |
| ------------------------------------------ | -------------------------------------------------------------------- | --------------------------------------------------------------------------- |
| Read less                                  | Name filters: a missing word in 10M names, 43.5 → 1.3 ms             | 16 MB for 10M names; a change to a name throws its block's filter away      |
| Keep less                                  | Paths as a tree of parents: 527 → 249 MB for 2.49M entries           | Searches that read every path got 2–5 times slower, partly won back since   |
| Ask the system once for many               | Listing 100,000 items with `getattrlistbulk`: 309 → 157 ms           | Code for macOS alone                                                        |
| Go through a thing once                    | 1,000 files out of a `.tar.gz`: 10.6 → 0.11 s                        | None measured                                                               |
| Use more cores                             | Copying 10,000 small files: 2.42 → 1.10 s                            | More processor and memory in use at once, so other programs get less        |
| Don't do work that's thrown away           | A burst in a left-out folder no longer makes fsd scan the disk       | The last changes after a burst can show later ([below](#the-mac-and-bursts)) |

### Will it affect anything else?

- **Other programs on the computer.** Work on several cores finishes sooner but
  takes more of the computer while it runs. So small copies stop at 4 at once on
  a Mac and Linux, where 8 gained little (0.90 against 1.02 s) for twice the
  memory. On Windows fsd's rescans run at a lower priority; on the Mac and Linux they
  don't. The Windows copy uses up to 16 and drops to 4 while the computer is busy. fsd's fewer
  rescans take load off.
- **Other searches.** Each search change was compared with the others' times. The
  folder links and prefixes left them as they were. The scheduling change of 14
  December gave 8–10% more searches a second, but under load the quickest
  queries' slowest 1% went from about 7 to 11 ms.
- **Files.** No speed-up skips the version check, the backup or the read-back
  after a move. One weakened something: small files out of a ZIP are written
  under their own name, so a crash can leave one cut short ([stage 9](#9-archives)).
- **Windows and Linux.** Nearly all of it was measured on one Mac. What is shared
  code (search, index, ZIP) should gain there too, but isn't measured since. What
  is per system (watchers, copy limits, listing) says so at each stage.
- **Upkeep.** Own bindings, own watchers and an own ZIP crate are code nobody
  else maintains. In return Ferry decides how they behave.

## 1. fsd's index

**Chosen:** every entry in memory, in packed arrays, for the whole life of fsd.
**Before:** SQLite, with a memory store beside it. **Removed** on 14 December
(`4d03bebc`). The commit doesn't record why; what it ended is keeping every query
right in two stores.

| Step                                                | Gain                                                          | Cost                                                                     |
| --------------------------------------------------- | ------------------------------------------------------------- | ------------------------------------------------------------------------ |
| Packed records (`c5a5951b`)                         | 2.38M files: 2.09 GB → 741 MB after a crawl, 264 MB restarted | Harder code: numbers, not references                                     |
| A path is its parent and its own name (`cd2bfdc0`)  | 2.49M: 527 → 249 MB, saved file 401 → 169 MB                  | Reading every path 2–5 times slower (`parent:` 14 → 77 ms, since fixed)  |
| Growing by a fraction, not doubling (`ed655ec3`)    | 1.43M entries: 203 → 156 MB                                   | More, smaller copies as it grows                                         |
| 36-byte entries, rare values beside them (`0fbeeead`) | 89 → 70 bytes a file                                        | An entry that needs a side row takes 177 bytes more                      |
| Entries added before their folder get it as their parent after a crawl or a load, and a load makes room for just its names | 1.30M entries: about 143 → 105 MB; `parent:` 0.85 → 0.02 ms | The first load of an older file takes 117 → 160 ms (later ones 90); all of a big folder by the start of its path 43 → 53 ms, its first 1,000 1.5 → 8.5 ms |
| 28-byte entries: a creation date only where it differs from the modification date, and a link to children only for entries that have any | 1.30M entries: 100 → 87 MB | A load takes 160 → 190 ms, the first sort by date created 24 → 46 ms, a search by date or size about 0.2 to 1 ms more |

- **File names aren't kept once each** (a string pool). Tried on one Mac's index
  of 1.30M entries, 813,000 of them with a name of their own: 5 MB less of 87. It
  finds every match of a common word faster (4.9 → 3.6 ms), but the first 1,000,
  which is what a search shows, slower: 1.4 → 2.9 ms for `json`, 0.2 → 5 ms for
  `a`, as all names are searched before any entry. A disk with far more repeated
  names, as a Windows system disk may be, would save more; not measured.

- **Memory grows with the disk**: about 70 bytes an entry on one Mac, more where
  names are longer or many entries have a side row.
  That's the price of a search that never waits for a disk. A computer short of
  memory pages the index out, and the first search after is slower; event
  batches were changed to touch few pages for that reason (`4e6b09b0`).
- **Ferry lists folders from the disk, not from fsd.** Measured on a busy Mac,
  3,000 ordinary folders took 180 ms from the disk and 260–280 ms from fsd. A
  folder of 100,000 items took 386 against 73 ms, and 1,173 against 76 ms the
  first time. But fsd leaves out excluded folders (`node_modules`, `.git`) and
  ones it may not read, and can be behind the disk, so its list could only be
  shown until the disk's is there.
- **One lock for all of it.** Searches share it and a change waits for them.
  What holds it long was shortened: saving
  copies the arrays under the lock and encodes after letting go (`4332587f`), so
  changes wait about 20 ms.
- **Full text is Tantivy**, on disk, apart from this.

Layout: [memory-layout.md](fs/reference/memory-layout.md).

## 2. Searching

**Chosen:** read the arrays with every core, and avoid reading where something
cheap says there's no match.

- **Name filters** (`98888777`): for each 4,096 entries, a Bloom filter of the
  3-byte pieces in their names. A block that can't match is skipped. A word that
  isn't there, in 10M names: 43.5 → 1.3 ms, for 16 MB. No help for one or two
  letters, `regex:`, or words that are everywhere. Code that names an entry must
  tell the filter, or searches miss it silently.
- **Folder links** (`9b94afc1`): each folder leads to its entries. Listing five
  folders 5.5 → 0.13 ms, removing 52,000 entries 250 → 13 ms. Costs 8 bytes an
  entry.
- **Own folder first** (14 December): `parent:`, `under:` and a `path:` prefix
  read only that folder when it's under an eighth of the index.
- **Path prefixes** (`3c2ce230`, 28 December): a prefix in a *big* folder still
  gathered it, gave up, and read everything. Now only children whose names start
  that way are followed: `path:/System/Library/zzqx` 18 → 0.3 ms. Other queries
  gave the same counts, and times within the noise.
- **A search scans on its own thread**, with helpers joining when idle. Handing
  it to the pool made quick searches wait behind slow ones.

**Still slow by design:** `depth:`, `fuzzy:` and `path:` with a piece of text in
the middle read every entry: 6–20 ms for 457,000.

## 3. The saved index

**Chosen:** one file, `index.fsid`, written whole. fsd has everything in memory, so it needs a file only to start
quickly, and the system's change log fills in what happened since the last save.

- **Version 5** compressed it as one piece: 107 → 28.5 MiB for 2M entries,
  saving 248 → 555 ms.
- **Version 6** (`6a9e0086`, `bb8f6b6f`): pieces of 16 KB compressed alone, and
  entries numbered folder by folder, so Ferry can open and query the file without
  unpacking it. For 1.12M entries, against 64 KB blocks in creation order: 19.2 →
  17.5 MB, walking down to 1,115 folders 24.4 → 0.33 s, 10,000 random paths 1.98
  → 0.44 s. 64 KB blocks were smaller still (15.5 MB) but twice as slow at random
  paths.
- **A crash** loses the changes since the last save from the file, not for good:
  the next start replays the change log, or scans.

Format, and how the block size was picked:
[index-fsid-format.md](fs/reference/index-fsid-format.md#choosing-the-blocks).

## 4. Crawling

- **A walk on several threads**, at most 12. On the Mac `/System/Library`
  (456,746 entries) takes 3.3 s.
- **`getattrlistbulk` for the crawl: measured, not built** (`be7b43f1`). On APFS
  it gained nothing past two cores. For listing one folder in the app it does
  gain, and is used there.
- **The NTFS file table on Windows**, for whole drives and with administrator
  rights: 33 s against 650 s for 1.43M entries. It's slower than a walk for a small folder,
  so `auto` uses it for drives only. It reads the table twice, folders first, to
  hold less: 259 → 163 MB at the peak (`336e90d1`).
- **On Windows, rescans have a lower priority** than first crawls, as they happen
  while the computer is used for something else. Elsewhere they run as any other work.

## 5. Following changes

**Chosen:** the disk's own change log where there is one, else one watch per
folder, and a scan by dates whenever anything was lost. **Before:** the `notify`
crates. On Windows they lost 39,528 of 40,000 deletes in a burst without saying
so, and took 45.8 s of processor time where fsd's own took 8.1 or 5.3 s
(`4c0becb3`).

| System  | With a change log                         | Without                           |
| ------- | ----------------------------------------- | --------------------------------- |
| Windows | USN journal (administrator)               | ReadDirectoryChangesW             |
| macOS   | FSEvents                                  | -                                 |
| Linux   | fanotify (5.9 or later, two capabilities) | inotify, a watch for every folder |

- **The rule:** a watcher that lost something must say so. Late is acceptable,
  wrong isn't.
- **Changes are applied in order by one task**, in batches. Several at once
  reordered one path's events.
- **Changes gather for 200 ms** (500 before): 0.3 s sooner, for 3% of a core
  against 2% while files keep changing.

### The Mac and bursts

**The problem.** When too much happens at once, FSEvents throws its events away
and only says that it did. fsd then replays the history, and if that has gaps
too, scans everything it watches. On the Mac Ferry is
developed on, the installed fsd did this 428 times in one day, 298 of them scans of the whole disk
at 10–25 s each. A burst counts even in a folder its settings leave out.

**What was tried**

| Attempt                                                   | Result                                                                   |
| --------------------------------------------------------- | ------------------------------------------------------------------------ |
| Wait for the burst to settle before scanning              | Fewer scans, changes seen no sooner. Not kept                            |
| FSEvents' own exclusion list                              | No help: applied after the buffer. 31, 44, 39 losses with, 29, 46, 40 without |
| **Follow the folders around a left-out one, not above it** | No losses in any run. Chosen                                             |

**How it works** (`watcher/live/parts.rs`). Each folder above a left-out one is
*split*: the folders in it are followed one by one, except the left-out one, and
what lies directly in it is read from the disk each second.

**What it gains and costs.** 30,000 files made and deleted in a left-out folder,
with 101 other changes, watching the whole disk at a load of 64 to 72, two rounds:

|                                       |      Before |        Now |
| ------------------------------------- | ----------: | ---------: |
| Times events were lost                |        5, 1 |       0, 0 |
| Whole scans                           |        4, 1 |       0, 0 |
| Processor time                        | 74.3, 19.7 s | 0.4, 0.2 s |
| After the burst, all 101 changes seen | 7.4, 6.3 s  | 23.6, 7.0 s |

- **The last changes can come later than before.** In the first round 99 of 101
  were there after 5.9 s and the last two after 23.6. In another test the whole
  took 10.8 and 28.8 s, against 1.3 and 0.6. macOS delivers late when it's busy,
  and the scan used to hide that by finding the changes itself. A small program
  following a single folder was late too, by up to 10.7 s. Whether following many
  folders adds a delay isn't settled.
- A file directly in a split folder shows up to 1 s after it changes, not 0.2.
- **Only folders named by their full path** can be left out so
  (`/private/var/folders/**`). `**/target/**` or `**/node_modules/**` may be
  anywhere, so a burst there still loses events and still causes a scan.
- At most 500 folders are followed and 4,000 entries read each second. A left-out
  folder that needs more is followed as before.
- A folder added beside a left-out one, or a changed exclusion, means a new stream,
  opened from the last event before the old one closes.
- **`WatchRoot` is off.** That FSEvents option opens every folder followed and each
  one above it: some 1,640 files for 286 folders, where launchd gives a service 256.
  As a service, fsd couldn't start its watcher at all. With a higher limit it hung
  on folders macOS asks the user about. Without the option it has 17 files open.
- If FSEvents still refuses that many folders, fsd logs it and follows the watch
  paths whole, as before.
- Windows and Linux are unchanged: they don't use this. An idle Mac wasn't
  measured.

### The Mac and a very large folder

FSEvents can lose one side of a rename, so after each batch of changes fsd lists
the folder they were in and drops what is gone. For a folder of 100,000 files
that took 1–2 s for every batch.

**Now** a folder slow to list rests for 20 times what its last listing took, a
minute at most, and is listed once after that if it changed meanwhile. One that
takes under 20 ms is listed for every batch, as before.

Two fsds at once, each on its own folder of 100,000 files, 2,730 files renamed
and 2,730 made in it over 30 s (one run):

|                                        | Before |    Now |
| -------------------------------------- | -----: | -----: |
| Processor time                         | 99.5 s | 15.2 s |
| After the changes, index right again   | 68.3 s |  8.2 s |

**What it costs.** Where FSEvents loses a rename in such a folder, the old name
can stay in searches for up to about a minute.

### The Mac and private folders

fsd's walks opened a left-out folder before leaving it out, and opening one is
what makes macOS ask. Now they ask the exclusions first. Without Full Disk Access
fsd opens no private folder, cloud folder or media library, and no disk that no
watch path is on. Ferry's Settings > Search opens the system's settings for it;
started with access, fsd crawls what it had left out.

**What it costs.** Those folders aren't searched until access is given. What was
indexed there before stays, and can be out of date.

## 6. fsd's APIs and extensions

- **The client is a small crate of its own** (`fs-protocol`, `1e13a3b2`). Ferry
  and `fs` link no part of the daemon. The cost: both sides must speak the same
  protocol version, and an older fsd gets a plain message to update it.
- **Extensions are programs, not libraries** (`4afbcbc7`). One that crashes
  doesn't take fsd with it, and it can be written in any language. Each call
  crosses a pipe. fsd runs whatever is in that folder, so writes to it are guarded.
- **Network APIs answer only this computer by default.** Tokens are kept as
  BLAKE3 digests.
- **HTTP, gRPC and IPC are build features**, so a bundled fsd leaves out what
  isn't used. CI checks each alone, which takes it longer.

## 7. The app

**First** (18 November, `a3f33c99`): Tauri, with the interface in Rust compiled to
WebAssembly (Leptos). **Now:** GPUI, since 3 December (`749d472e`).

- **The backend moved first** (`23df8bf4`, 1 December) to `ferry-core`, with no
  interface in it, so both apps ran on the same code while the second was written.
  That rule stays: it's what lets the interface change without touching what
  writes files.
- **Why GPUI** isn't recorded in the commits. What it changed: no web view, and
  no JSON between the interface and the files. A list of 100,000 rows
  took 2.1 ms of processor time a frame and about 110 MB on Windows (GPUI 0.2.2). The
  Tauri app's figures weren't recorded, so there is no before and after.
- **What it costs:** few ready-made widgets, so the editor, lists and dialogs are
  Ferry's own; pinned versions for every crate in the workspace; accessibility names
  to add by hand. A patched GPUI was carried for picture memory until 0.3.0
  (`09c64d3e`).
- **`ferry-logic`** holds what needs nothing of the computer, so fsd's web page
  runs the same search words and previews as WebAssembly. It can't use a
  crate that needs files, threads or JavaScript glue.
- **Colouring code:** tree-sitter for the common languages, as it updates the
  tree at each key press; older grammars for the rest (`7e66727b`). Two systems to
  look after.

More: [gpui.md](gpui.md).

## 8. File operations

**Safety, from the start.** Every write and delete goes through `Device`: check
that the file is still the version seen, back it up, write a new file beside it,
then rename. It costs time: replacing 5,000 files takes about 4 s, while copying
10,000 new ones takes about 1.2. That was accepted.

**Speed, from December** ([rustyfiles-plan.md](rustyfiles-plan.md)):

| Choice                                               | Gain                                                | Cost or limit                                                              |
| ---------------------------------------------------- | --------------------------------------------------- | -------------------------------------------------------------------------- |
| A temporary name for each file, never over one there | Lets several be written at once                     | -                                                                          |
| Remembering recent backups                           | Replacing 3,000 files: 10.8 → 1.8 s                 | -                                                                          |
| 4 small files at once, from 200 of them              | 10,000 files: 2.42 → 1.10 s                         | Only disks inside the computer. Replacing isn't faster                     |
| Up to 16 on Windows, fewer when busy (`60688a21`)    | **Not measured on Windows**                         | The numbers come from rustyfiles                                           |
| Keeping permissions, tags and comments               | Nothing's lost in a copy                            | Replacing 10,000 small files 14–21% slower                                 |
| Listing with `getattrlistbulk` (`63e83100`)          | 100,000 items: 309 → 157 ms                         | macOS only                                                                 |
| Sorting on every core, names lowercased once         | 132 → 16 + 3 ms                                     | From 10,000 items; no gain by date, so not there                           |
| Duplicates by BLAKE3, 4 files at once (`c98ed013`)   | 10,008 files: 1.49 → 0.37 s                         | Phones and servers still one at a time                                     |

**Not taken:** writing Recycle Bin records by hand, which is quick, but a mistake
loses files.

## 9. Archives

- **`ferry-zip` instead of the zip crate** (`8412553f`, 23 December), for Ferry,
  fsd and the web page alike. It reads a ZIP through any source, also one of which only
  some pieces were fetched, and never holds a whole entry. Compression itself is
  still flate2, on zlib-rs where size doesn't matter (`e95ede3e`).
- **Changing a ZIP writes a new one**, copying the other entries as they are, and
  puts it in place with a backup. So a small change to a big ZIP costs its whole size
  in writing, and a failure leaves the old one.
- **Every core for ZIP, `.tar.gz` and `.tar.zst`** (`c432cf1e`, `f64152ab`).
  10,000 text files: made in 6.6 → about 0.3 s, unpacked in 30.7 → about 0.7 s.
  `.tar.bz2` stays on one, as several streams in one file aren't read by
  every program.
- **Files up to 1 MB are written under their own name** when unpacked. A temporary
  name and a rename for each took about half as long again. The cost: a crash can leave one
  cut short. Resuming compares them with the ZIP's and mends that; without
  resuming, it stays.
- **RAR with `rarchive`, in Rust, instead of UnRAR's C++** (`6dce017a`): no C++
  compiler, no UnRAR licence. The same names, sizes and checksums on 82 samples. **Lost:** self-extracting
  RARs, RAR 1.3 and 1.4, some old encryption, and dictionaries over 4 GB. It's
  young, so its version is pinned and it's fuzzed. Big archives weren't timed, and
  it wasn't run on Windows.
- **Only ZIPs can be changed.** The others are read.

## 10. Previews and media

- **ffmpeg's libraries in the app, not a program for each picture** (`6e171b38`):
  a seek-bar picture 92 → 17 ms, the first frame after a seek 146 → 80 ms. They're
  loaded at runtime and never linked, as they're LGPL; without them the program
  runs. **Cost:** bindings written by hand for ffmpeg 8 and 9, to check at each new
  version, and a damaged video is now read inside the app.
- **H.264 from the computer's own encoder**, as x264 is GPL. What the
  computer can't encode, Ferry can't.
- **PDFium through Ferry's own bindings** (`ad6523e9`): 48 functions in place of a
  crate binding 497. The plan said building faster was *not* a reason, and it
  wasn't. The reasons were 218,000 fewer lines of dependencies, moving to a new
  PDFium without waiting for the crate, and three bugs that came with it, one of them
  a short read taken for a whole one. **Cost:** several hundred lines of `unsafe` behind one
  lock, so two PDFs aren't drawn at the same time.
  [pdfium-bindings-plan.md](pdfium-bindings-plan.md)
- **Changing PDFs is Ferry's own code**, since PDFium can't write outlines. It
  refuses signed PDFs rather than break the signature. Its tests draw each page
  before and after.
- **EPUBs are changed by splicing the text**, never by writing a parsed document
  back, so what wasn't edited keeps its exact bytes.

## 11. Databases

- **SQLite and file indexes are built in; PostgreSQL, MySQL and Redis are
  programs of their own** (`867465a8`). The app has none of their client
  libraries, and a driver that crashes ends only its connection. Each page
  of rows crosses a pipe.
- **Protocol 2 is protobuf** (`bd9ef0b2`): cells keep their types and bytes go as
  they are, without base64. A driver built for version 1 must be built again. The gain in
  time wasn't recorded.
- **Read-only until allowed**, by the driver and, for SQLite, PostgreSQL and MySQL,
  the database itself. The warning on `DELETE` without `WHERE` looks at words, so
  it's a help and not a protection.

More: [databases.md](databases.md).

## 12. Pictures, networks, scripts

- **Similar pictures** compares small hashes; an AI model (DINOv2, through
  candle) is optional, for crops and heavier edits. Everything runs on this
  computer. The model is about 90 MB to download. candle is carried in `vendor/`,
  changed so that a build for NVIDIA starts without its libraries; the change has to be
  carried to each new version. [similar-pictures-plan.md](similar-pictures-plan.md)
- **Nearby computers** uses TCP with TLS 1.3 and digits to compare. QUIC would
  be quicker with many small files on a poor network, but is far more code reading a
  stranger's bytes. It talks to no other program.
  [nearby.md](nearby.md)
- **fsd downloading from the web** is off until its config file says so, and
  refuses private addresses, so it can't be used to reach into its network. A
  home NAS can't be a source for the same reason.
  [fsd-web-downloads-plan.md](fsd-web-downloads-plan.md)
- **Scripts are Lua with only the `ferry` table.** Their writes go through
  `Device`, with its checks and backups. They can't use Lua's own files or
  programs.
- **Readers of files are fuzzed** (`fuzz/`): a minute each by hand, weekly in CI.

## What isn't known yet

- Windows: the app's speed, and copies at 4, 8 and 16 at once. fsd's figures there
  are from November and early December.
- Linux: no benchmarks at all.
- An idle Mac: every recent figure has other work beside it.
- Bursts in folders like `**/target/**` on the Mac still end in scans. Splitting
  around them would need every such folder followed as it appears, which
  hasn't been tried.
