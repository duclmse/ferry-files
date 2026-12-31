<p align="center">
  <img alt="Ferry's icon" src="crates/ferry-ui/assets/icon.png" width="128">
</p>

<h1 align="center">Ferry</h1>

<p align="center">
  <b>One window for every file: computer, phones and servers.</b><br>
  A fast desktop file manager for macOS, Windows and Linux,<br>
  written in Rust and drawn with <a href="https://gpui.rs">GPUI</a>.
</p>

<table align="center">
  <tr>
    <td align="center" width="33%"><h3>2.4×</h3>faster copying of 10,000 small files<br><sub>1.2 s, <code>cp -R</code>: 2.9 s</sub></td>
    <td align="center" width="33%"><h3>3.9 s</h3>to index 456,895 files and folders<br><sub>79 MB of memory after</sub></td>
    <td align="center" width="33%"><h3>1.3 ms</h3>to search 1.44 million names<br><sub>a word with no match; Everything 1.4: 95 ms</sub></td>
  </tr>
</table>

<p align="center">
  <a href="#browse">Browse</a> ·
  <a href="#transfer">Transfer</a> ·
  <a href="#search">Search</a> ·
  <a href="#more">More</a> ·
  <a href="#benchmarks">Benchmarks</a> ·
  <a href="#build-and-run">Build and run</a>
</p>

<table>
  <tr>
    <td width="33%" valign="top">
      <b>Everything in one place</b><br>
      Disks, Android phones, iPhones, SFTP, SMB, S3 and more, in tabs of
      several panes. Archives open as folders. Files move between any two of them.
    </td>
    <td width="33%" valign="top">
      <b>Finds files as you type</b><br>
      Ferry carries its own search daemon, fsd, which speaks Everything's syntax
      and can search the words inside text files.
    </td>
    <td width="33%" valign="top">
      <b>Careful with your files</b><br>
      Replaced files are backed up first, copies never replace a file, and
      actions can be undone.
    </td>
  </tr>
</table>

## Browse

- **Tabs of panes** (⌘T, ⌘W, ⇧⌘T reopens a closed one): each tab holds panes
  side by side or one over the other. A pane is a file browser, a terminal, a text
  file in the editor, a document (a PDF, picture, video…), two files compared, or
  a database. ⌘D splits to the right, ⇧⌘D down, and the split button's menu has
  both, with every kind of pane; right-click New tab to choose what it starts
  with. The button at the start of a pane's status bar changes what it is, unless
  it has unsaved changes or something is still running in it. No pane is split to
  100 px or less. ⌘\\ goes between one pane and two, ⌥⌘ and an arrow
  moves between them, and ⇧⌘Return fills the tab with one. Drag a pane by the
  dots at the start of its address bar to another pane's side, or to the tabs to
  make it one; drag a tab onto a pane to put it there. The × at the bar's end
  closes the pane. The panes and their sizes are remembered; a terminal comes
  back as a new shell in its folder.
- **Files** as a list, thumbnails or columns. The list can show a folder tree
  (an open folder with only a folder in it is on its row) and group by name,
  kind, date or size.
- **Four layouts** (Settings > General): each pane a card (Tiles), no gaps
  (Studio), tabs in a list on the left (Rail) or under the pane (Dock). On a
  Mac the tabs are in the window's title bar, unless you turn that off.
- **Get around**: type a path (⌘L; `~`, `$HOME` and `%USERPROFILE%` are filled
  in), or a command after `>` (`> code .`) to run it in the folder's terminal.
  Type a name's first letters to pick it, show hidden files (⌘.), and sort by a
  column, then by a second with Shift+click.
  Folders on the computer list again as soon as they change.
- **In place of Finder or File Explorer**: Settings > General has other programs
  open folders, and show files, in Ferry. The Dock, the desktop and the dialogs
  that open and save files stay the system's.
- **Everywhere in one sidebar**: favourites, workspaces, disks (with eject),
  cloud folders (those in `~/Library/CloudStorage` on a Mac, OneDrive on
  Windows), phones, servers, sync pairs, tags, backups and history. Sections
  move and hide.
- **Tags**: Finder's own on a Mac, and the ones KDE's file manager keeps on
  Linux. Set them from the menu, see and sort by them in the list, and on a Mac
  click one in the sidebar to find everything that has it, and choose there which
  are listed.
- **Phones**: Android over adb (USB or Wi-Fi) or MTP, iPhones and iPads over
  USB. They connect when plugged in.
- **Servers**: SFTP, SMB, NFS, WebDAV, FTP and FTPS, S3 (AWS, R2, B2, MinIO),
  Everything (voidtools) over HTTP, and fsd on another computer. Passwords, keys
  and tokens stay in the system keychain, or, for the connections you choose, in
  a file of Ferry's, encrypted so it only opens on this computer.
- **Archives open as folders**: ZIP, APK, JAR, RAR, 7z, tar, gzip and ISO disc
  images, read without unpacking. A locked one asks for its password, kept until
  Ferry quits. Files in a ZIP can be edited, renamed, deleted and made, pasted
  or dragged in, moved out, and Add from an archive… adds the files you check in
  another archive; the ZIP is backed up first. Dragging into or out of a ZIP
  copies; hold ⌘ (Shift on Windows and Linux) to move. Ferry asks before it
  changes a signed archive (an APK, IPA, JAR…), as that breaks its signature.
  Convert to ZIP makes a ZIP of the others (a RAR or ZIP that unpacks itself, a
  `.exe`, opens with Open as archive in its menu, without being run), and Archive makes a ZIP, tar,
  tar.gz, tar.bz2 or tar.zst of a folder or of everything picked.
- **Preview** beside the files: pictures (zoom, turn, flip, full screen), video
  and audio streamed from any device (subtitles, pop-out window), text and code
  in colour, hex, PDFs (search, selectable text, links, a contents list you can
  edit, and pages you can move, turn, delete and extract), fonts and EPUBs. A
  locked PDF asks for its password, kept until Ferry quits.
- **Convert pictures** from the menu, one or many: to JPEG, PNG or lossless
  WebP, smaller if you like, with their colours kept and their details (when and
  where they were taken) kept or left out. The originals stay.
- **Convert videos and sounds** from the menu too: a video to MP4 without
  converting its picture (quick, nothing lost) or to H.264 where the computer has
  an encoder for it, smaller if you like; its sound alone, or a sound file, to M4A,
  Apple Lossless, FLAC or WAV, and MP3 where ffmpeg can make it (not on the Mac).
- **PDFs** from the menu: Reduce file size… rewrites one with its pages looking
  the same, Remove password… (on a locked one) makes one that opens without it,
  and Merge puts those picked into one.

## Transfer

- **Copy and move** by menu, F5/F6, ⌘C/⌘X/⌘V (shared with Finder and File
  Explorer) or drag and drop, between any two places: computer, disk, phone or
  server. Copies merge folders, never replace a file, show progress and can be
  cancelled. Permissions, tags and dates go along. A file over 4 GB isn't copied
  to a FAT32 disk.
- **Paste a picture or text** (⌘V), such as a screenshot, as a new file in any
  folder.
- **Drag out** the computer's own files to another app (a browser's upload, File
  Explorer, Finder) on Windows, macOS and Wayland: they're offered to copy,
  never to move. A phone's or server's files stay in the window.
- **Moves are careful**: a move to another disk reads each copy back before
  deleting the original; a move to another device backs the original up first.
- **Sync** a folder to the other pane: copy what's missing, update what differs,
  or mirror, from the bars under the two panes' paths, which say what will
  happen first. Pairs can be saved.
- **Duplicates**: files with the same contents across folders, on any devices,
  in groups to pick the extra copies from.
- **Rename many** (F2 with several picked): find and replace, regular
  expressions, numbering, dates and case, previewed first.
- **Nearby computers**: send files to Ferry on another computer of the same
  network. The two are paired once by comparing six digits, and each offer is
  asked about ([docs/nearby.md](docs/nearby.md)).
- **Import photos** from a phone's DCIM into folders by the date each was taken.
- **Undo** takes an action back, and **Redo** does it again, after checking
  nothing changed since.

## Search

- **Filter the open folder** (⌘F) as you type: by name, pattern or regular
  expression, match case, whole word, kind, size and date. Replace with (⌘R)
  renames what it shows.
- **Find in folder** (⌥⌘F, Ctrl+Alt+F on Windows and Linux): the words inside the
  files of the project (the git root, else the folder), in a dialog over the window, with match case, whole
  word, a regular expression (⌥⌘C, ⌥⌘W and ⌥⌘R, as in the Editor) and names to look in
  or leave out. Lines come grouped
  by file as they're found, and one opens with its match selected; unsaved tabs
  are searched as on screen. It needs no index, and can use one (**Code folders**,
  below). What git ignores, what `.ignore` and `.rgignore` files name (as ripgrep reads
  them: in any folder, and before git's own), build
  folders (`node_modules`, `target`), binary files and files over 2 MB are left out, and it stops at 10,000 lines. On this computer
  only; in the Editor on a Mac, where ⌥⌘F is find and replace, it's in the command
  palette. **Include documents** (off until asked, as it's slower) looks in the words of
  PDF, EPUB, Word and Excel files too, says the page, chapter, paragraph or row, and opens
  one in the preview at its match. A locked or damaged one is counted as not readable.
- **Replace in folder**: the ⇄ button in Find in folder. Each line shows as it is and as
  it will be, files and lines can be unticked, and `$1` works with a regular
  expression. Preserve case (⌥⌘P) puts in Bar for Foo and BAR for FOO. Only the matches change, each file is backed up, and one changed since the
  search is left and named. A file with changes not saved is changed in its tab instead.
  Documents (PDF, EPUB, Word, Excel) are never changed. ⌘Z takes it all back.
- **Code folders**: fsd can index the code in folders you pick, so Find in folder
  reads only the files that can match, and finds what it would without. Pick one
  in a folder's menu (**Index code in this folder**), in Settings > Search, or when
  Ferry offers it as a git project opens in the Editor (once for each project, and
  never if you say so). A search says **Indexed** or **Reading files**.
- **Find anything on the computer** (⌘⇧F) from the index of fsd, the search
  daemon in this repo ([docs/fs](docs/fs/README.md)). It speaks Everything's
  syntax (`ext:`, `size:`, `dm:`, `regex:`, `case:`, `|`, `!` …), adds `fuzzy:`,
  and can search the words inside text files. Results come 100 at a time.
- **Index on your terms**: Ferry carries fsd. Settings > Search installs it as a
  service, shows the index and changes what it covers. Everything file lists
  (.efu) are searched too, results can be saved as one, and one can be converted
  to an index (.fsid).
- **Search servers**: on an Everything or fsd server, the filter box searches
  the server's index under the folder or across all its drives.
- **Quick open** (⌘O): a file of the folder, or of the folders in it, found by
  letters of its name or path, the words in any order, up to 500,000 files
  (20,000 on a phone or server). What git ignores is found too; `.git`,
  `node_modules`, `target` and other build folders aren't gone into.
- **Command palette** (⇧⌘P): places, what's saved and files to find; `>` for
  commands, `@` for places, `#` for workspaces, database connections and sync
  pairs, `:` for files only with fsd, `/` or `~` for a folder by its path, `!`
  to run a script on what's selected, and `?` for the words that find files
  (`ext:`, `size:`…). With nothing typed it lists these; Tab and ⇧Tab move
  through the choices.

## More

- **Editor**: any text file, whatever its name, on any device in tabs, with a
  folder tree, find and replace, and a timeline of earlier saves. Files in
  UTF-16 or an older encoding (Latin-1, Cyrillic, Shift_JIS, GBK…) are saved in
  their own, which the status bar can change. In a git repository, the lines
  added, edited or removed since the last commit are marked beside their numbers
  as you type, F7 and ⇧F7 go from change to change, and the status bar can say
  who last changed the caret's line (Settings > General, off at first). Format
  (⌥⌘L) lays out JSON, XML, CSS and SQL, and other languages with their own
  formatter when it's installed (rustfmt, gofmt, oxfmt, prettier, clang-format, ruff…)
  or a command of yours (Settings > Formatters); Minify (⌥⌘M) makes JSON, XML,
  CSS, JavaScript and SQL small.
- **Databases** in a pane beside the files: SQLite and file indexes (`.fsid`, `.efu`), and
  PostgreSQL, MySQL, Redis and Parquet files through driver extensions; browse, run SQL and,
  when allowed, change data ([docs/databases.md](docs/databases.md)).
- **Requests**: in a `.http`, `.bru`, `.har` or `.curl` file, or a Postman,
  OpenCollection or OpenAPI file, ⌘↵ sends the requests selected and shows their
  answers under the text or beside it, and the ▶ in the gutter sends the one
  beside it ([docs/requests.md](docs/requests.md)).
- **Terminal** on this computer, an adb phone or an SFTP server, in a pane under
  the files it was opened from.
- **Books**: read, check and edit EPUBs; the editor changes only what you edit
  and keeps every other byte.
- **Scripts**: Lua 5.4 on the files picked, books (EPUB), databases and searches
  included, writing only through the app
  ([docs/scripting.md](docs/scripting.md); every function in
  [docs/scripting-api.md](docs/scripting-api.md)).

Press ? for every keyboard shortcut. The main window works with a screen reader,
and ⌘F6 (Ctrl+F6) goes to its buttons: Tab goes on, Space presses, Esc returns to
the files.

## Benchmarks

| Work                                         |      Ferry |    Compared with |
| -------------------------------------------- | ---------: | ---------------: |
| Copy 10,000 files of 4 KB                    | **1.21 s** | `cp -R`: 2.92 s  |
| Copy 5,000 small files and 4 of 64 MB        | **0.78 s** | `cp -R`: 1.59 s  |
| Index `/System/Library`, 456,746 entries     |  **3.3 s** |                - |
| Search 1.44M entries for a word not there    | **1.3 ms** | Everything: 95 ms |

The first three are from an M1 Pro (the copies with some background work), the last from
GitHub's Windows runner. Every result, the computers and how to run them again:

- **[docs/benchmarks.md](docs/benchmarks.md)**: copying, listing, duplicates and
  thumbnails, and
  [beside rustyfiles on one Mac](docs/benchmarks.md#beside-rustyfiles-on-one-mac)
- **[docs/fs/BENCHMARKS.md](docs/fs/BENCHMARKS.md)**: fsd's indexing, searches and
  memory

Why it's built this way, and what each choice costs:
[docs/technical-choices.md](docs/technical-choices.md).

## Your files are safe

Every write and delete, on any device, refuses if the file changed since it was
opened, backs the old version up (Backups in the sidebar), and writes under a
temporary name before swapping it in. Delete moves items to the Trash; Delete
permanently (⌥⌘⌫) asks first. Previews only read.

## Connecting a phone

- **adb**: turn on USB debugging and install adb
  (`brew install --cask android-platform-tools`). Fastest. Paths look like
  `/sdcard/Download`; an SD card shows under the phone. Wireless debugging
  (Android 11+) pairs over Wi-Fi.
- **MTP**: the phone's "File transfer" mode. Paths start with the storage name
  (`/Internal storage/Download`). Only one program can use MTP at a time: quit
  Android File Transfer, OpenMTP and the like, or run `scripts/free-mtp.sh`.
- **iPhone**: needs Apple's usbmuxd (built into macOS; Apple Devices or iTunes
  on Windows; `usbmuxd` on Linux). It shows the media area and apps' shared
  files.

## Platforms

Shortcuts are written as on the Mac; on Windows and Linux Ctrl replaces ⌘.
Windows drives show as `/C:/Users/...`. On Linux, disks are found under
`/media`, `/run/media` and `/mnt`, and MTP needs libmtp's udev rules. CI builds
Windows and Linux, but macOS has seen the most use.

## Build and run

Needs Rust, plus Xcode's command-line tools with the Metal toolchain on macOS
([docs/gpui.md](docs/gpui.md)), or Vulkan and its development packages on Linux.

```sh
scripts/ferry.sh run [--release] [--web]     # run it, with an fsd (and fsd's web page)
scripts/ferry.sh run --clean                 # first delete the old debug builds of ferry-core and ferry-ui
scripts/ferry.sh build [--debug] [--zip]     # build the bundle
scripts\ferry.ps1 build [-Debug] [-Zip]      # the same on Windows (ferry.ps1 run, too)
scripts/ferry.sh build db                    # the database drivers, into Ferry's drivers folder
cargo test -p ferry-core                      # backend tests
cargo test -p ferry-ui                        # the app's tests
```

The bundle goes in `target/<profile>/bundle/` (`Ferry.app` on macOS, a `Ferry`
folder elsewhere). The build script fetches into `libs/` what a plain
`cargo run` goes without:

- **fsd**, built from `crates/fs-daemon` and carried as `ferry-fsd`. Without it
  there's no search of the computer.
- **PDFium** (`scripts/ferry.sh libs`, `ferry.ps1` on Windows). Without it
  there's no PDF preview.
- **ffmpeg**, an LGPL build. Without it, or one on the PATH, MKV, AVI, WMV and
  the like don't play.
- **libmtp and libusb** from Homebrew, in the macOS bundle.

More commands, and the rules for changing the code, are in
[AGENTS.md](AGENTS.md) and [docs/agents](docs/agents).

## Layout

| Crate                                                                                                                                                                                                                                      | What it is                                                                                                      |
| ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | --------------------------------------------------------------------------------------------------------------- |
| [`ferry-ui`](crates/ferry-ui/README.md)                                                                                                                                                                                                    | The app's window (GPUI)                                                                                         |
| [`ferry-core`](crates/ferry-core/README.md)                                                                                                                                                                                                | Everything else: devices, transfers, previews, search, databases                                                |
| [`ferry-logic`](crates/ferry-logic/README.md)                                                                                                                                                                                              | Logic that needs nothing of the computer, and its WebAssembly for fsd's web page ([web/NOTES.md](web/NOTES.md)) |
| [`ferry-zip`](crates/ferry-zip/README.md)                                                                                                                                                                                                  | Zip files, read and written by Ferry and fsd                                                                    |
| [`ferry-text`](crates/ferry-text/src/lib.rs)                                                                                                                                                                                               | Text files' encodings, for Ferry and fsd                                                                        |
| [`ferry-request`](crates/ferry-request/README.md)                                                                                                                                                                                          | Request files (`.http`, Postman, Bruno, curl and the like), read and written                                    |
| [`ferry-ext-archive`](crates/ext/ferry-ext-archive/README.md)                                                                                                                                                                              | RAR, 7z, tar and ISO reading                                                                                    |
| [`ferry-db-protocol`](crates/db/ferry-db-protocol/README.md), [`ferry-db-postgres`](crates/db/ferry-db-postgres/README.md), [`ferry-db-mysql`](crates/db/ferry-db-mysql/README.md), [`ferry-db-redis`](crates/db/ferry-db-redis/README.md), [`ferry-db-parquet`](crates/db/ferry-db-parquet/README.md) | Database driver protocol and drivers                                                                            |
| [`fs-daemon`](crates/fs-daemon/README.md)                                                                                                                                                                                                  | fsd, the search daemon                                                                                          |
| [`fs-cli`](crates/fs-cli/README.md), [`fs-protocol`](crates/fs-protocol/README.md), [`fs-common`](crates/fs-common/README.md), [`fs-ext-sftpd`](crates/ext/fs-ext-sftpd/README.md)                                                         | fsd's client, wire format, shared code and SFTP extension                                                       |

[crates/README.md](crates/README.md) has the full list, and a diagram of which
crate uses which.

## Licence

Either [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
Bundled libraries keep their own licences: see
[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
