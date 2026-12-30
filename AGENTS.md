# AGENTS.md

Instructions for AI coding agents working in this repo. `README.md` explains
what the app does and how the code is laid out.

## Ground rules

- Don't invent facts, APIs or library behaviour. When you're unsure, say so.
- Explain trade-offs when you choose an approach.
- Only claim to have run, built or tested what you actually ran. Say what wasn't
  tested.

## Build and test

```sh
cargo test -p ferry-core                      # the backend
cargo test -p ferry-core quick::tests::time -- --ignored --nocapture   # quick open's time for a key, and with FERRY_TEST_FOLDER=/folder its listing of that folder (only read)
FERRY_TEST_TREE=/folder cargo test -p ferry-core --release find_in::tests::timing -- --ignored --nocapture   # Find in folder timed on a folder's files (only read)
FERRY_TEST_PDFS=/folder cargo test -p ferry-core pdf::outline -- --ignored --nocapture   # the contents editor on your own PDFs (only read)
FERRY_TEST_PDFS=/folder cargo test -p ferry-core pdf::shrink -- --ignored --nocapture   # what making them smaller saves, and that they look the same (only read)
FERRY_TEST_PDFS=/folder cargo test -p ferry-core pdf::unlock -- --ignored --nocapture   # taking passwords off, and that they look the same (only read)
FERRY_TEST_PDFS=/folder cargo test -p ferry-core pdf::pages -- --ignored --nocapture   # taking pages out and merging, and that they look and read the same (only read)
FERRY_TEST_PICTURES=/scratch/folder cargo test -p ferry-core --features libav convert -- --ignored --nocapture   # pictures converted (it writes the new ones into that folder)
FERRY_TEST_MEDIA=/scratch/folder cargo test -p ferry-core --features libav real_media -- --ignored --nocapture   # videos and sounds converted (it writes the new ones into that folder)
cargo test -p ferry-core nearby -- --ignored  # Nearby computers found over the real network
cargo test -p ferry-core --features fsd       # and its fsd client
cargo test -p ferry-core --features grpc      # and its client of another computer's fsd over gRPC
FERRY_FSD_GRPC=https://localhost:7701 FERRY_FSD_TOKEN=… FERRY_FSD_DIR=/scratch/folder cargo test -p ferry-core --features grpc -- --ignored reads_and_changes_a_live_fsd hashes_pictures_on_a_live_fsd settings_tries_a_live_fsd_over_grpc   # against a scratch fsd it may change, its picture hashes, and as Settings' Connect tries it
FERRY_FSD_GRPC=… FERRY_FSD_TOKEN=… FERRY_FSD_DIR=… cargo test -p ferry-core --features grpc -- --ignored a_live_fsd_downloads_from_the_web   # and files it downloads itself (web_downloads on in its config; FERRY_WEB_URL: another file than a small page)
FERRY_AI_MODEL=/path/dinov2-small.safetensors FERRY_FSD_GRPC=… FERRY_FSD_TOKEN=… FERRY_FSD_DIR=… cargo test -p ferry-core --features grpc,ai -- --ignored hashes_pictures_on_a_live_fsd   # and its AI vectors (fsd built with ai, the model in its data folder's models)
cargo test -p ferry-core --features fsd fsd::tests::with_a_real_fsd -- --ignored   # Ferry against the workspace's fsd, on a scratch folder
cargo test -p ferry-core --features fsd find_in::indexed -- --ignored   # Find in folder through a scratch fsd's code index, against reading
cargo test -p ferry-core --features bun api::   # and request scripts in JavaScript (needs Bun, and bwrap on Linux: without them the tests say "not checked" and pass, or fail with FERRY_TEST_BUN=1)
cargo test -p ferry-db-protocol -p ferry-db-mysql -p ferry-db-postgres -p ferry-db-redis   # the database drivers
cargo test -p ferry-zip                       # zip files, read and written
cargo test -p ferry-text                      # text files' encodings, shared with fsd
cargo test -p ferry-zip --features aes,fast   # and with AES-locked files, on zlib-rs, as Ferry and fsd have it
cargo test -p ferry-request                   # request files: .http, Postman, Bruno, curl and the like
cargo test -p ferry-ext-archive               # RAR, 7z, tar and ISO
cargo test -p ferry-core --features archive   # and ferry-core reading them as it reads a ZIP
FERRY_TEST_DISKS=/Volumes/A:/Volumes/B cargo test -p ferry-core moves_to_other_disks -- --ignored   # moves to disks of other kinds keep what a file carries (it makes and deletes a folder on each)
scripts/ferry.sh fuzz [TARGET...] [--secs N]  # damaged files thrown at the readers (fuzz/), a minute each
cargo test -p ferry-core --features libav     # ffmpeg's libraries in the app, against the ffmpeg program (needs libs/ffmpeg)
FERRY_AI_MODEL=/path/dinov2-small.safetensors cargo test -p ferry-core --features ai -- --ignored the_ai_model   # Find similar pictures' AI model, small or base (Settings > Media downloads them)
FERRY_AI_MODEL=/path/dinov2-small.safetensors cargo test -p fs-daemon --features ai -- --ignored the_ai_model   # and fsd making its vectors for gRPC (feature ai, off by default)
FERRY_TEST_MYSQL=127.0.0.1:3306 FERRY_TEST_MYSQL_PASSWORD=… cargo test -p ferry-db-mysql -- --ignored   # against a server
FERRY_TEST_REDIS=127.0.0.1:6379 cargo test -p ferry-db-redis -- --ignored
FERRY_TEST_PG="host=localhost user=postgres" cargo test -p ferry-db-postgres   # makes and drops databases of its own
cargo test -p ferry-ui && cargo clippy -p ferry-ui --all-targets   # the app: a plain cargo build or test at the root leaves it out
FERRY_TEST_FSID=/path/to/index.fsid cargo test -p ferry-ui real_index -- --ignored   # an index fsd wrote (only read)
scripts/ferry.sh run [--web]                  # the app with an fsd (and its web page), building what's stale
scripts/ferry.sh run --rebuild-fsd            # the app with a debug fsd built from here, on its own index and pipe, beside the installed service
scripts/ferry.sh run --clean                  # the app, after deleting ferry-core's and ferry-ui's debug builds
scripts/ferry.sh build --debug                # the app bundle (--rebuild-fsd to rebuild fsd)
scripts/ferry.sh build web                    # fsd's web page and its WebAssembly (web/NOTES.md)
scripts/ferry.sh run web                      # that page in the browser, with an fsd to serve it
scripts/ferry.sh libs                         # PDFium and ffmpeg into libs/ (libmtp too, on macOS)
scripts/ferry.sh build fs                     # fs alone, in a folder to install elsewhere
scripts/ferry.sh build ext [NAME...]          # fsd's extensions, into its extensions folder (--to DIR: another)
scripts/ferry.sh build db [NAME...]           # the database drivers, into Ferry's drivers folder (--to DIR: another)
scripts/ferry.sh install fs                   # what build fs made, with a config and a service
```

`with_a_real_fsd` builds fsd itself (`target/ferry-fsd`), so it's left out of
the usual tests. CI runs the ferry-core, ferry-request, ferry-zip, ferry-ext-archive and
ferry-logic tests, ferry-ui's tests and `scripts/ferry.sh build --debug`.

`fuzz/` is a workspace of its own, with a libFuzzer target for each kind of file
Ferry reads. It runs on the stable Rust (macOS and Linux); `fuzz.yml` runs it
weekly on a nightly one with the address sanitizer. A new reader gets a target
and an example in `fuzz/seeds`. A crash fixed gets its file, or one like it, as an
ordinary test. A size or count read from a file is checked before room is made
for it and added with `checked_add`: running out of memory ends the app, and a
panic can be caught but that can't.

`scripts/ferry.sh` is every build and run script in one
(`scripts/ferry.sh COMMAND --help`); `scripts/ferry.ps1` is the same on Windows,
with the same commands and `-Name` options: change the two together. A new crate
in `crates/ext/fs-ext-*` (with an `extension.toml`) or `crates/db/ferry-db-*`
(with a `src/main.rs`) is found by `build ext` or `build db` without a change
there. `ferry.sh clean` deletes this repo's build output (`target`, `libs`...),
which takes long to build again: run it only when asked. Scripts touch this repo
and where Ferry and fs are installed, never other projects or the computer's
shared caches. `fmt-stdin.sh`, `free-mtp.sh` and `copy-lua-scripts.py` stay on
their own.

fsd searches are the `fsd` cargo feature of ferry-core. It's on by default in
`crates/ferry-ui` (`cargo build -p ferry-ui --no-default-features` leaves it
off); in ferry-core it's off, so add `--features fsd` to build and test it. RAR, 7z,
tar and ISO archives are ferry-core's `archive` feature the same way (on in ferry-ui,
off in ferry-core), and so is `libav`, ffmpeg's libraries in the app, and
`grpc`, a Ferry server reached through fsd's gRPC API (`servers/fsd_grpc.rs`,
its client built from `crates/fs-protocol/proto/fs.proto` with a bundled
protoc), which also changes that computer's files; its REST connection
(`fsd_remote.rs`) only reads them. `grpc` also sends the editor's gRPC requests
(`api/grpc.rs`, their `.proto` compiled with protox). Keep both ways building without warnings.
`cuda` (off in both) runs the `ai` feature's model on an NVIDIA GPU on Windows
and Linux (`scripts/ferry.sh build --cuda`, `run --cuda`); it needs NVIDIA's
CUDA toolkit to build and can't be built on a Mac (CI doesn't build it). A
`cuda` build starts anywhere: candle comes from `vendor/` (`[patch.crates-io]`
in the root `Cargo.toml`, `vendor/README.md`), changed to link CUDA's runtime in
and load its other libraries when the model first runs, and `dino::device` uses the
CPU where NVIDIA's driver or one of those libraries is missing. Keep that patch
when moving to another candle. `vendor/accesskit_windows` is there so that a
window closed while a screen reader asks about it doesn't end the app.

`scripts/ferry.sh build` bundles the app with `ferry-rules` (ferry-ui's second
program, `src/bin/ferry-rules.rs`: the script rules as fsd's extension `rules`,
which Settings > Search installs; `scripts::service` is its side of fsd's
extension protocol, and the app asks an fsd of the whole computer's as an
administrator, `platform::run_as_admin`) and fsd as `ferry-fsd`:

- fsd is built from `crates/fs-daemon` into `libs/fsd` only when it's missing,
  older than its crates, or built with other features. `FERRY_FSD=path` bundles
  another; `--rebuild-fsd` forces a build.
- It has `ipc` and `http` (fsd's HTTP server). `--fsd-features LIST` names the
  others instead of `http`: `http,grpc` adds gRPC, `none` leaves `ipc` alone.
  Off a Mac with CUDA's toolkit (`nvcc` on the PATH), it has `cuda` too (gRPC's
  picture vectors on an NVIDIA GPU), as do `run`'s and `build fs`'s fsd;
  `FERRY_FSD_CUDA=0` leaves it out, `=1` asks for it.
- `fsd --version` names the commit it was built from, "-dirty" when fsd's crates
  had changes (`build/version.rs`, which `fs` and `fs-ext-sftpd` use too;
  `BUILD_COMMIT` sets it).
- It goes in `Ferry.app/Contents/MacOS` on macOS, beside the program in the
  `Ferry/` folder elsewhere. The bundle is kept between builds: only a changed
  file is copied in (on macOS, a source newer than its signed copy, and the app
  is signed again only then), and what it no longer gets is removed. PDFium and
  ffmpeg are hard links to `libs/` (copies on macOS, which signs them); the
  programs are copies, as one running from the bundle would block the next
  build.
- When the installed service runs the bundle's `ferry-fsd` and that changed, the
  build restarts it on the new one (on Windows through one administrator
  prompt). `ferry.sh build` on Git Bash runs `ferry.ps1 build`.
- `scripts/ferry.ps1 build` does the same on Windows, with its own copies of the
  PDFium and ffmpeg fetches: change the two scripts together.
- A debug build of ferry-core looks for fsd in `target/debug`, then
  `libs/fsd/bin`; plain `cargo build` needs none. Settings > Search
  (`fsd_service.rs`) installs it with fsd's own `install-service`, and only ever
  changes the service it installed: the one started with Ferry's config in
  `platform::fsd_dir()`.

The backend is `crates/ferry-core`, used by the app in `crates/ferry-ui` (see
`docs/gpui.md` for how that is laid out and how to add a feature). It must not
depend on GPUI: no UI handles, events or UI threads. A UI's action wraps a
ferry-core function, runs it off the UI thread and passes progress on;
ferry-core takes callbacks for that (`emit: impl Fn(Progress)` in `transfer`,
`fsd::follow(changed)`). Put new logic in ferry-core and only the view in
`ferry-ui`. SQLite is built in, and file indexes are the app's own driver
(`ferry-ui/src/db/fsid.rs`, the one kept there); database servers' drivers
(`crates/db`) are programs of their own, so ferry-core takes no server's client
library. Its `test-support` feature gives other crates' tests its sample
database (`db::testdb`).

Logic that needs nothing of the computer it runs on (no files, devices, threads,
clock or C libraries) goes in `crates/ferry-logic`: listed items and paths, find
and rename rules, fsd's query syntax and its completion, quick open's matching, EPUB books in memory,
diffs, Office documents, JSON, XML and CSS laid out or made small (`code`).
ferry-core re-exports each module under its old name (`ferry_core::fsd_query`,
`ferry_core::books::epub`) and keeps what touches devices (`rename::rename_all`,
`diff::apply`). ferry-logic must build for
`wasm32-unknown-unknown`, as fsd's web page runs it through its `web` feature
(`src/web.rs`, built only for the page, `web/NOTES.md`): the page's search
words, name order and completion, and its Word, EPUB, spreadsheet and CSV
previews. The page starts the module itself,
with no imports (fsd serves it as `/logic.wasm`, beside the page), so
ferry-logic takes no crate that decodes pictures or needs JavaScript glue
(wasm-bindgen): a picture's size comes from its header
(`office/picture_size.rs`). What reads zip files is behind its `zip` feature (on
by default).

Zip files are read and written by `crates/ferry-zip`, for Ferry, the page
(`ferry_logic::zip`) and fsd alike; don't add the zip crate back. It reads the
directory itself and unpacks an entry as it's read, with flate2 for deflate and
crc32fast for checksums alone, so nothing takes a whole zip or entry into
memory. `Pieces` is a file of which only the ranges fetched are known, and names
every range a read lacked, for the page to fetch together (`File::want` in
ferry-logic's `web` asks for the parts a reader will need before it reads them). It must
build for `wasm32-unknown-unknown` too. Files locked with ZipCrypto are read
always, and with WinZip's AES by its `aes` feature (on in ferry-core and fsd,
off for the page); it locks none. Its `fast` feature (on in ferry-core and fsd,
off for the page, which it would make bigger) has flate2 run on zlib-rs instead
of miniz_oxide, for every crate built with it: keep both passing the tests. The
scripts build fsd and the page again when it changes, and fsd's version counts
it.

How a text file is read (its encoding, and what counts as binary) is
`crates/ferry-text`, which ferry-logic re-exports as `encoding`; which files are
searched and the three-letter pieces fsd's code index files them under are
`fs_protocol::code`. Find in folder and the index share both: change them
together and bump `code::RULES`. The index only narrows what Ferry reads, never
loses a file (`crates/CLAUDE.md`).

Ferry talks to fsd with the `fs-protocol` crate's client
(`crates/ferry-core/src/fsd.rs`, feature `fsd`), and depends on no other fs
crate; fsd doesn't depend on ferry-core either, and shares only ferry-zip with
it. Code both need goes in
`fs-protocol`, as the `.efu` file lists (`fs_protocol::efu`), the attribute bits
(`fs_protocol::attrib`) and Find similar pictures' hash
(`fs_protocol::pictures`, its `pictures` feature: decoding, pHash, EXIF and the
RAW preview reader, re-exported as `ferry_core::raw`) already do. A hash fsd
makes for Ferry (gRPC `PictureHashes`) must equal Ferry's own, so both take it
from there; a change to it changes its `HOW`. The AI model's vectors too
(`pictures::ai` and `dino`, fs-protocol's `ai` feature, fsd's `ai`): a change to
how they're made changes `Model::how`. ferry-core depends on fs-protocol always,
for that; its `fsd` feature adds the IPC client. The fs crates (`crates/fs-*`,
`crates/ext/fs-ext-sftpd`) follow `crates/CLAUDE.md`. `crates/ferry-ui` is
a member of the workspace, with its `Cargo.lock` and `target/`, but not of
`default-members`, so a plain `cargo build` or `cargo test` at the root needs
nothing of GPUI's (`docs/gpui.md`); a new crate goes in both lists. GPUI pins
some versions, for every crate: after changing its version, look at what moved
in `Cargo.lock` for the fs crates. A change to fs's `ipc_protocol.rs` bumps its
`PROTOCOL_VERSION` and must keep ferry-core's `--features fsd` tests passing and
ferry-ui building in the same change. An fsd installed separately can speak
another version, so `fsd.rs` keeps its plain message for that ("update the older
one").

Rust code is formatted with rustfmt (`rustfmt.toml`): run `cargo fmt --all`
at the root. `scripts/fmt-stdin.sh` runs it on one file
(`scripts/fmt-stdin.sh < f.rs`); the pre-commit hook in `.githooks/` uses it on
the staged Rust files. Turn the hook on once per clone with
`git config core.hooksPath .githooks`.

Keep builds free of warnings. If an `rtk` hook filters command output, use
`rtk proxy cargo …` to see the raw compiler output.

Phone tests (`cargo run -p ferry-core --example smoke` and
`--example epub_smoke`) need a connected phone, and nothing else may be holding
MTP, this app included. Before quitting a running copy of the app, check that it
isn't the user's own session.

## Rules for changes

- **User data comes first.** Every write and delete on any device goes through
  `Device::write` and `Device::remove`, which check the version and make a
  backup. Never bypass them. The only deletes without a backup:
  - the computer's Trash (`Device::trash`);
  - Delete permanently (`Device::remove_forever`), on the computer and on phones
    (never a whole storage, never on servers), which the user picks by name and
    confirms;
  - the original of a move on one device that can't move in one step (another
    disk): `Device::remove_moved`, only after the copy read back the same.

  `Device::write` keeps what the old file carried (`platform/attributes.rs`: its
  mode, tags, comment and other extended attributes, Windows' streams), and a
  copy or move on the computer takes the original's along. A file that is wholly
  another one now goes in with `Device::write_whole`.

  A move between devices backs the original up; a failed copy keeps it. Tests
  and experiments work on scratch copies (as `epub_smoke` does), never on the
  user's real files, and clean up afterwards.

- **EPUB edits splice the original text.** `crates/ferry-core/src/books/epub.rs`
  edits by byte ranges from `books/xml.rs` tokens, so untouched markup keeps its
  exact bytes. Don't re-serialize whole documents with a DOM library. Validate
  edited XHTML/OPF with `xml::check` before storing it, and write error messages
  in plain language that name the line.
- **Slow device or zip work** runs off the UI thread, so the window stays
  responsive.
- **Archives open as folders.** `/a/b.zip!/docs/c.txt` is a file in an archive:
  `Device` lists, stats and reads such paths through
  `crates/ferry-core/src/inside.rs` (streamed from the archive, a compressed
  file unpacked into this run's scratch folder). A ZIP's files can be written,
  renamed, deleted and merged in (`inside/change.rs`, `inside/merge.rs`): each
  change writes the whole ZIP anew, the other entries copied as they are, and
  puts it in the old one's place with `Device::write_from`, which backs that up.
  Files copied or moved in, about or out (`inside/into.rs`, `transfer/zips.rs`)
  change the ZIP once for all of them, and originals go only after the copies read
  back right, with a backup. Every other archive is only read
  (`inside::can_change`, `inside::fixed`). Copying out of a ZIP keeps it open
  between files (`inside/held.rs`), and streams its big files (`transfer/unzip.rs`);
  a new file of 1 MB or less from it is written under its own name
  (`Device::write_copy`), never over one there, as a temporary name and a rename for
  each took about half as long again. A crash can leave one cut short, so resuming
  compares those with the ZIP's (`There` in `transfer.rs`). A UI action that changes a ZIP calls
  `ask::signed::first` before, which warns when `inside::signed` finds a
  signature. Code
  that opens one of the computer's files by its native path must check
  `inside::is_inside` first (the pane's `on_disk`), or it looks for a file that
  isn't on the disk.
- **libmtp** is loaded at runtime with libloading, using hand-written struct
  layouts for libmtp 1.1.x on 64-bit macOS and Linux. Check the libmtp headers
  before changing them. On Windows, `devices/wpd.rs` is compiled as the `mtp`
  module instead and must keep the same API (`detect`, `Detected`, `Mtp::open`,
  `stop_copies`, `MTP_HINT`). On macOS a phone is opened with libmtp's
  `NO_RELEASE_INTERFACE` flag (`ffi::close_safely`): without it, a phone that
  doesn't answer crashes the app inside libusb. Keep it.
- **PDFium** is loaded at runtime (`preview/pdf/pdfium.rs`), from the bundle or
  `libs/pdfium` (`scripts/ferry.sh libs`, `ferry.ps1` on Windows). Its bindings
  are written by hand in `preview/pdf/pdfium/ffi.rs`, for the version the scripts
  fetch (8125) and only the functions used; all `unsafe` PDFium code stays
  there, behind its one lock (`Doc::hold`). Moving to another version means
  running `preview/pdf/pdfium/pdfium_offsets.c` against its headers, comparing the
  functions' declarations, and comparing what the `pdf_dump` example writes
  before and after. It is the only PDF reader in the app (lopdf is a
  dev-dependency, for building test PDFs), so the rest of the app must not
  require it: without it there is no PDF preview. The last two PDFs opened stay
  open (`pdfium::doc`), so a page doesn't parse the file again. Searching,
  marking and selecting text read the same PDFium text, so the matches listed
  are the ones marked and the text selected is the text searched. Page links go
  to their page, and only http, https and mailto addresses are opened
  (`pdfium::openable`).
- **A PDF's contents list** is edited by `preview/pdf/outline.rs`, over the bytes
  `preview/pdf/file.rs` reads itself, as PDFium can't write an outline. Showing
  a PDF stays with PDFium. Saving adds an update
  after the file's own bytes, which stay as they are, and refuses encrypted,
  signed and damaged PDFs. The reader's side is `pdf/outline.rs` in ferry-ui;
  `preview/pdfs.rs` there keeps changes not saved while other files are shown.
- **A PDF is made smaller** by `preview/pdf/shrink.rs`, which writes a new file from
  what `pdf/file.rs` reads and must leave every page looking the same: check a
  change to it with its `real_pdfs` test, which compares pages drawn by PDFium.
  Reduce file size… in the pane's menu (`pane/shown.rs`) asks whether it goes
  beside the PDF or in its place.
- **A PDF's pages** are turned, moved, deleted, extracted and merged by
  `preview/pdf/pages.rs`, which writes a whole new file, so a page deleted is
  gone from it, and clears up the links, headings and form fields that named
  that page. It refuses encrypted and signed PDFs and XFA forms. The reader's
  side is `pdf/pages.rs` in ferry-ui: a draft, which isn't open at the same time
  as the contents'. `preview/pdf/write.rs` writes the file for it and for
  `shrink`; check a change with both their `real_pdfs` tests.
- **A locked PDF** opens with the password typed for it (`password::of`, by the
  path `password::place` gives, for one in an archive too). Remove password…
  (`preview/pdf/unlock.rs`) makes a file without it: PDFium decrypts it
  (`Held::write_unlocked`), so don't add cryptography of Ferry's own, and
  `write` writes it again, without what's no longer used. The other PDF
  tools still refuse an encrypted PDF. Check a change with its `real_pdfs` test.
- **fsd's code index only narrows** Find in folder (`find_in/indexed.rs`): the results
  must be those of reading the folder. `find_in/pieces.rs` asks only for what every
  match holds, and drops a whole `any_of` group rather than one alternative; the files
  answered are listed by Ferry's own walk (`walk::on_disk_of`), so its rules stay the
  only ones. Check a change to either with `find_in`'s tests, the ignored one too.
- **RAR, 7z, tar and ISO** (`preview/archive/packed.rs`, feature `archive`) are read with
  `crates/ext/ferry-ext-archive`, RAR with `rarchive` (in Rust; pinned, as it's
  young: fuzz it before moving to another version). Ferry only reads RAR.
  - `zipped`, `pdfium::zipped_reader` and scripts' `ferry.zip`/`ferry.unzip`
    pass an archive to `packed` by its name, so it's read as a ZIP is.
  - Another device's archive is read where it is, a range at a time
    (`DeviceReader`); a plain tar's or stored RAR file is read in place
    (`packed::span`). Only a RAR's compressed file needs the archive copied to
    the scratch folder, as `rarchive` reads only files on the computer.
  - A disc image's UDF is read with `libmkiso`, pinned as it's young; its ISO 9660
    with `iso/iso9660.rs`, as `libmkiso` refuses a whole disc for one odd record
    (libarchive's for an empty file, macOS's own).
  - Several files copied out of a RAR, 7z or compressed tar come from one go through it
    (`packed::each`, `transfer/packed.rs`), as `extract` starts again for each. Those that
    don't come are then copied one at a time, which says what's wrong with each.
  - Convert to ZIP writes through `Device::write_from`, never over a file.
  - A locked ZIP, RAR or 7z (or PDF) asks for its password in a dialog
    (`ask/password.rs` in ferry-ui), kept for the run only, never saved (`preview::password`);
    `password::with` gives it to the readers, and
    `ferry_ext_archive::with_password` passes it on.
- **Pictures** are converted by `files/convert.rs`: new files beside the old,
  through `Device`, their colour profile copied and their EXIF kept, or its place
  or all of it left out (`photo::Carried`). Never drop the profile silently. A
  HEIC's own details come from `preview/heif.rs`.
- **Videos and sounds** are converted by `files/convert/media.rs`, with ffmpeg's
  libraries alone (`ffmpeg/libav/make.rs`, feature `libav`): into the temporary
  folder, then beside the original with `Device::write_from`. Streams are copied
  where the new type takes them. H.264 comes from the computer's own encoder
  (`H264` there, the first that opens), as x264 is GPL. HDR is refused for it, and
  interlaced video stays interlaced: the libraries have no filters. Codec numbers
  can differ between ffmpeg's versions (HEVC's does): go by name.
- **Nearby computers** (`crates/ferry-core/src/nearby.rs`, `docs/nearby.md`) opens
  a port to the network, so everything read there is hostile: check a length
  before making room and a path before using it (`wire.rs`), save only through
  `Device`, and never over a file. Only a paired certificate may offer files, and
  each offer is asked about. Don't make the pairing digits without the commitment
  (`pair.rs`), and keep TLS sessions from resuming. A change to the messages gets
  another ALPN. Update the doc's table with what a change lets someone try.
- **git is only read** (`crates/ferry-core/src/git.rs`): status, a file as the
  last commit has it and blame, for folders someone else may have made. Run it
  only through `base` with `own_settings`' arguments, `--literal-pathspecs` for a
  path and `output_within`'s limits, with no textconv, external diff or filter,
  and never fetching from a partial clone's remote.
- **Replace in folder** (`crates/ferry-core/src/find_in/replace.rs`) writes a file
  only when its stamp is the one searched, it decodes to the same bytes again and every
  listed line reads as it did, and changes nothing but the matches' bytes. What the
  search didn't list is never changed. Each file gets a backup of its own
  (`Device::backup_anew`), which Undo puts back only over what was written. A file with
  changes not saved is changed in its tab, never on disk (`ferry-ui/src/app/replace.rs`).
  A document's lines (`find_in/documents.rs`, searched only when asked) are its words, not
  its bytes: Replace refuses them.
- **Tags** (`files/tags.rs`) are the file's own attributes, never a list of
  Ferry's. Setting one goes through `Device::set_tags`.
- **ffmpeg** (`preview/media/ffmpeg.rs`) plays and decodes what the app can't itself.
  - It's an LGPL build in `libs/ffmpeg` (`scripts/ferry.sh libs` or `ferry.ps1`:
    BtbN's for Linux and Windows, built from source for macOS and carried in
    `Contents/Frameworks`), else one on the PATH. Never link it in or bundle a
    GPL build. `ffmpeg::available()` says whether there is one.
  - A phone's or server's file reaches the ffmpeg program through a server on
    127.0.0.1 (`ffmpeg/serve.rs`): a random token per file, the bytes read with
    `Device::read_range`.
  - With the `libav` feature (on in ferry-ui), ffmpeg's libraries do the
    player's probe, frames, sound and seek-bar pictures, subtitles inside a
    video and HEIF photos (`thumbs::heif_still`) in the app (`ffmpeg/libav.rs`,
    loaded with libloading, hand-written bindings), reading a phone's file
    through `serve`'s pieces without HTTP. Without the libraries, the program
    runs instead.
  - The bindings cover ffmpeg 9 (libavformat 63, libavcodec 63, libavutil 61,
    libswscale 10, libswresample 7) and ffmpeg 8 (62, 62, 60, 9, 6), which share
    offsets and functions; other versions aren't used. Adding one means checking
    every offset, constant and function with `ffmpeg/libav_offsets.c`.
  - A file stays open between uses for up to 5 s, and the player lets go of it
    as it closes (`decode::let_go`): Windows can't delete a file held open.
- **Platforms**: OS differences go in `crates/ferry-core/src/platform.rs`, not
  scattered `cfg`s. The computer's paths are app paths everywhere ("/C:/Users"
  on Windows); convert with `platform::native`/`app_path` only where the file
  system is touched. UI text names the computer with `platform::COMPUTER` and
  writes shortcuts as on the Mac (`pane::keys`, `keys::shown` in ferry-ui).
- **Scripts** (`crates/ferry-core/src/scripts.rs`) get only the `ferry` table
  and Lua's string, table, math, utf8 and coroutine libraries. Don't give them
  `io`, `os`, `package` or `debug`: their writes must go through `Device`, like
  everything else.
- **Request scripts in Lua** (`api/lua.rs`) have the same limits, without
  `coroutine`. Their `require` is Ferry's own and takes only `.lua` text from the
  request file's folder (`api/imports.rs`): don't load Lua's `package` for it.
- **Request scripts in JavaScript** (`api/bun.rs`, feature `bun`, on in ferry-ui and
  off in ferry-core) run in the installed `bun`, which has no permissions of its
  own: start it only through `platform::confined`, and where that refuses, don't
  run them. Their requests are sent by Ferry (`send_for`), never by Bun, and the
  files they import are read by Ferry (`api/imports.rs`), from the request file's
  folder only. Ferry also watches the memory Bun holds (`platform::memory_of`).
  macOS's profile must not import `system.sb`: it lets a script read other programs'
  arguments and environment. Add only the rule something needs, and keep
  `a_script_learns_nothing_of_other_programs` passing.
- **Format** (`crates/ferry-core/src/code/tools.rs`) runs installed formatters
  only, never a program or settings that run code from the file's folder. The
  user's own commands (`code/own.rs`, Settings > Formatters) are run as typed,
  without a shell, on the text alone: they never write the file.
- **The EPUB editor is Rust only.** Don't bring back a JavaScript editor.
- **UI text** is plain, short and specific: say what happened and what to do
  next. Light and dark mode both work. The GPUI rules (icon buttons with
  tooltips, asking twice before destroying) are in `docs/gpui.md`.
- `target/` and `libs/` are build outputs and
  aren't committed.
