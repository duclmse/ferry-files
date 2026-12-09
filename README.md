# Ferry

A desktop file browser for macOS, Windows and Linux (all Rust, drawn with
[GPUI](https://gpui.rs)) for Android phones, iPhones and other MTP devices over USB, servers,
and the computer's own files and disks, with tools for EPUB books.

## Features

- **Panes**: one or two (⌘\\), each with tabs (⌘T, ⌘W; drag them between panes), shown as a
  list, thumbnails or columns. The list can show a folder tree and group items by name, kind,
  date or size. Sort, filter (⌘F), show hidden files (⌘.), type a path (⌘L; on the computer
  `~` and environment variables, `$HOME` or `%USERPROFILE%`, are filled in). Edges resize and
  sizes are remembered. Typing a name's first letters picks it. Folders on the computer list
  again when fsd sees them change, and Get Info (Properties) opens the system's window for them.
- **Preview** beside the files:
  - pictures: zoom, turn, full screen (F), the next one read ahead;
  - video and audio streamed from the device, with full screen, a pop-out window and
    subtitles (.srt, .sub, .vtt; named like the video or dropped on it, two at once);
  - text and code in colour (about 50 languages), and hex with go-to-offset;
  - PDFs drawn by PDFium, with an outline, search, selectable text and links (needs PDFium);
  - fonts, EPUBs (cover or a chapter at a time, with Edit for the EPUB editor), and ZIP, APK
    and JAR contents, read without unpacking; RAR, 7z and tar contents too, and Convert to ZIP
    for them (a phone's or server's archive is copied to the computer first).
- **Files**: copy, move, rename, delete, new file or folder, by menu, F5/F6, ⌘C/⌘X/⌘V (shared
  with Finder) or drag and drop. Copies merge folders, never replace a file, show progress and
  can be cancelled. A file over 4 GB isn't copied to a FAT32 disk.
- **Filter and search**: the Filter box (⌘F) filters the open folder as you type, by name,
  pattern or regular expression (with match case and whole word), and by kind, size and date;
  Replace with (⌘R) renames what it shows, and can preserve case. On an Everything server it
  searches the server's index under the folder, or all drives (the search button beside the
  server in the sidebar). ⌘⇧F finds files anywhere on the
  computer from fsd's index (the search service of [fs](crates/README.md), in this repo), in fsd's search syntax
  (`case:`, `ww:`, `regex:`, `ext:`, `size:`, `dm:`, `|`, `!` …), with match case, whole word
  and regular expression buttons, 100 at a time, or the words inside text files (when
  Settings > Search reads them). The app carries fsd, and Settings > Search installs it as a
  service, shows its index, and changes what it indexes. Everything file lists (.efu) added
  there are searched too, and what a search of the computer finds can be saved as one.
- **Scripts**: Lua 5.4 scripts run on the files picked (right-click, Run script). They can read
  and change files only through the app, so what they replace or delete is backed up.
  [docs/scripting.md](docs/scripting.md) is the guide.
- **Duplicates**: files with the same contents across folders, on any devices. For one folder
  on the computer, fsd's index gives the files of a shared size, so the folder isn't walked.
- **Sync** a folder to the other pane: copy missing, update or mirror, with a list of what will
  happen first. Pairs can be saved.
- **Sidebar**: favourites, workspaces, disks (with eject), devices, servers, sync pairs, backups
  and history, as trees. Sections can be moved and hidden.
- **Connections**: SFTP, SMB, NFS, WebDAV, FTP and FTPS, S3 (AWS, R2, B2, MinIO), and
  Everything (voidtools) over HTTP, and fsd on another computer (its REST API). Everything and
  fsd are read-only, and the filter box searches their index. Passwords, keys and tokens stay
  in the system keychain.
- **Terminal** in a pane, on this computer, an adb phone or an SFTP server.
- **Editor view**: a folder tree beside text files in tabs.
- **Books**: list every EPUB under a folder; check them, change their info, or make smaller
  copies. Read them a chapter at a time as text (⌘F finds in the whole book), or edit them: info, cover,
  table of contents, find and replace, the chapter's XHTML, and moving text between chapters.
  Unedited parts keep their exact bytes.

Press ? for the keyboard shortcuts. ⇧⌘P opens the command palette (`>` for actions only, `:` to find
files with fsd, in its search syntax).

## Connecting a phone

- **adb**: turn on USB debugging and install adb (`brew install --cask android-platform-tools`).
  Fast. Paths look like `/sdcard/Download`; an SD card shows under the phone.
- **MTP**: the phone's "File transfer" mode. Paths start with the storage name
  (`/Internal storage/Download`). macOS and Linux use libmtp, which the macOS app bundles;
  Windows uses its own MTP support.

Phones connect when plugged in (Settings can turn that off). Only one program can use MTP at a
time: quit Android File Transfer, OpenMTP and the like, or run `scripts/free-mtp.sh` to see and
stop what holds the phone.

## Safety

Every write or delete, on a phone or the computer:

1. refuses if the file changed since it was opened,
2. backs up the old version (Backups in the sidebar),
3. writes the new version and checks it.

On the computer, Delete moves items to the Trash (or backs them up where the disk has none), and
Delete permanently (⌥⌘⌫) keeps nothing, after asking. Previews read only what they show.

## Platforms

The text above is written for macOS. On Windows, Ctrl replaces ⌘ and drives show under `/`
(`/C:/Users/...`). On Linux, disks are mounted under `/media`, `/run/media` or `/mnt`, and MTP
needs libmtp's udev rules. CI builds Windows and Linux, but they've seen little real use.

## Build and run

Requirements: Rust, and adb and/or libmtp. GPUI needs Xcode's command-line tools with the Metal
toolchain on macOS (see [docs/gpui.md](docs/gpui.md)), and Vulkan and its development packages
on Linux.

```sh
cd crates/ferry-ui && cargo run --release   # run it
scripts/build-ferry.sh [--debug] [--zip]      # build and bundle it
scripts\build-ferry.ps1 [-Debug] [-Zip]       # the same on Windows, from PowerShell
cargo test -p ferry-core                      # backend tests (root)
cd crates/ferry-ui && cargo test            # the app's tests
```

`scripts/build-ferry.sh` bundles the app into `crates/ferry-ui/target/<profile>/bundle/`:
`Ferry.app` on macOS, a `Ferry` folder elsewhere. It fetches what's missing in `libs/` (not
committed) and builds fsd, so a plain `cargo run` doesn't need them, but PDFs and some video
won't work without them:

- **libmtp**: the macOS bundle carries Homebrew's libmtp and libusb (`brew install libmtp`).
- **PDFium**: `scripts/fetch-libs.sh` (`fetch-libs.ps1` on Windows) downloads it into `libs/pdfium`. Without it there is no
  PDF preview.
- **ffmpeg**: the same script downloads an LGPL build into `libs/ffmpeg`, which the
  Windows and Linux bundles carry. Without it (and on macOS, where there's no such build:
  `brew install ffmpeg`) the app uses an ffmpeg on the PATH, and without either, MKV, AVI, WMV,
  WMA and the like don't play.
- **fsd**: searches through fsd are the `fsd` cargo feature, on by default in `ferry-ui`. The
  bundle step builds fsd from `crates/fs-daemon` into `libs/fsd` (when missing or older than its
  crates) and carries it as `ferry-fsd`; a plain `cargo run` looks for it in `libs/fsd/bin`.

Tests against a real phone use scratch files only and clean up after themselves:

```sh
cargo run -p ferry-core --example smoke      [-- adb|mtp]
cargo run -p ferry-core --example epub_smoke [-- adb|mtp]
```

How long listing a big folder on the computer takes, the work behind the `list` command
(reading it, sorting it, the JSON for the web view). It makes a scratch folder of 100,000 items
and deletes it afterwards; `--files N`, `--runs N`, or `--dir PATH` to list one of yours, which
is only read:

```sh
cargo run --release -p ferry-core --example list_bench
```

On an M1 Pro (APFS, warm cache), medians of 5 runs over three tries: 0.53–0.63 s in all, of
which 0.46–0.55 s reading the folder (a metadata call per item), 20–32 ms sorting and 29–48 ms
JSON; peak memory 49 MB. Sorting took 179 ms while it lowercased both names at every comparison.
Reading the folder with macOS's `getattrlistbulk` (many items' details a call) since: 195 ms in
all, 157 ms of it reading, where a metadata call per item took 309 ms on the same day.

How long the slower jobs on the computer take, beside the system's own tools: copying 5,000
small files and 4 of 64 MB (verified too, and with `cp -R` or robocopy), finding duplicates
among them, and thumbnails and previews of 12-megapixel JPEGs, one and several at a time. All
in a scratch folder, deleted afterwards; with HOME set to another, so the thumbnails don't go in
your caches:

```sh
HOME=$(mktemp -d) cargo run --release -p ferry-core --example ops_bench
```

On the same M1 Pro: copying 1.16 s (`cp -R` 1.75 s), verified 1.35 s; duplicates among
10,008 files 0.37 s, where md5 one file at a time took 1.49 s; a thumbnail 64 ms (59 ms of it
decoding the JPEG), 41 a second 3 at once and 65 a second 7 at once.

## Layout

- `crates/ferry-ui`: the app, drawn with GPUI. It has its own workspace, `Cargo.lock` and
  `target/` (GPUI's pinned versions would move the fs crates' lock): build and run it in its
  folder. [docs/gpui.md](docs/gpui.md) says what's done, what isn't, and how to work on it.
- `crates/ferry-core/src/`: the backend. It knows nothing of the UI.
  - `device.rs`: the `Device` every read and write goes through; `local.rs`: the computer.
  - `devices/`: adb, MTP (`wpd.rs` on Windows), iPhones and the USB list.
  - `servers/`: SFTP, SMB and NFS, WebDAV, FTP, S3, Everything, another computer's fsd, and
    the keychain.
  - `books/`: EPUB reading, editing and batch work.
  - `preview/`: ZIPs (and RAR, 7z and tar through `packed.rs`, feature `archive`), PDFs, media,
    thumbnails, colouring, subtitles, streaming and ffmpeg.
  - `db/`: the Databases view's drivers and sessions; `transfer.rs`: copying, moving, comparing
    and syncing; `files.rs`: finding by name, removing whole folders, copies for other apps.
  - `fsd.rs` (feature `fsd`): searching with fsd; `state.rs`: what's connected and open
    (`AppState`); `platform.rs`: what differs between operating systems.
- `crates/`: the workspace's other crates (`ferry-ui` is outside it). `ferry-core` is the backend
  (above); `ferry-db-protocol` is what the database extensions speak, and `ferry-db-mysql` and
  `ferry-db-redis` are two of them (MySQL and MariaDB; Redis and Valkey). `ferry-ext-archive`
  reads RAR, 7z and tar archives and makes them ZIPs (ferry-core's `archive` feature). The `fs-*` crates are the fs project, with its history: fsd (the indexing
  daemon, `fs-daemon`), the `fs` command line (`fs-cli`), the wire format and client
  (`fs-protocol`), and the sftpd extension. `cargo fs-build`, `fs-test` and
  `fs-clippy` build, test and lint them alone. Ferry uses only `fs-protocol`, to talk to
  fsd. [crates/README.md](crates/README.md) and [crates/CLAUDE.md](crates/CLAUDE.md) say
  more. fs's docs are in [docs/fs/](docs/fs/) and its scripts (build, install, run,
  benchmarks) in `scripts/fs/`.

## EPUB editor limits

- Find matches within a paragraph, not across paragraphs, line breaks or pictures.
- Moving part of a chapter between chapters in different folders is refused when its styles
  name files (`url()`).

## Licence

Either of [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option. The libraries the app bundles keep their own licences: see [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
