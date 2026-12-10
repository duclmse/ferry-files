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
cargo test -p ferry-core --features fsd       # and its fsd client
cargo test -p ferry-core --features fsd fsd::tests::with_a_real_fsd -- --ignored   # Ferry against the workspace's fsd, on a scratch folder
cargo test -p ferry-db-protocol -p ferry-db-mysql -p ferry-db-redis   # the database drivers
cargo test -p ferry-ext-archive               # RAR, 7z and tar
cargo test -p ferry-core --features archive   # and ferry-core reading them as it reads a ZIP
cargo test -p ferry-core --features libav     # ffmpeg's libraries in the app, against the ffmpeg program (needs libs/ffmpeg)
FERRY_TEST_MYSQL=127.0.0.1:3306 FERRY_TEST_MYSQL_PASSWORD=… cargo test -p ferry-db-mysql -- --ignored   # against a server
FERRY_TEST_REDIS=127.0.0.1:6379 cargo test -p ferry-db-redis -- --ignored
cd crates/ferry-ui && cargo test && cargo clippy --all-targets   # the app, in its own folder
scripts/build-ferry.sh --debug                # the app bundle (--rebuild-fsd to rebuild fsd)
```

`with_a_real_fsd` builds fsd itself (`target/ferry-fsd`), so it's left out of
the usual tests. CI runs the ferry-core tests, ferry-ui's tests and
`scripts/build-ferry.sh --debug`.

fsd searches are the `fsd` cargo feature of ferry-core. It's on by default in
`crates/ferry-ui` (`cargo build --no-default-features` there leaves it off); in
ferry-core it's off, so add `--features fsd` to build and test it. RAR, 7z and
tar archives are ferry-core's `archive` feature the same way (on in ferry-ui,
off in ferry-core), and so is `libav`, ffmpeg's libraries in the app. Keep both
ways building without warnings.

`scripts/build-ferry.sh` bundles fsd as `ferry-fsd`: it builds it from
`crates/fs-daemon` into `libs/fsd` only when missing or older than its crates
(`FERRY_FSD=path` bundles another; `--rebuild-fsd` forces a build;
it has `ipc` and fsd's HTTP server, `http`, and `--fsd-features LIST` names
the others instead of `http` (`http,grpc` adds the gRPC server, `none` leaves
`ipc` alone), rebuilding when the features differ; `fsd --version` names the commit it
was built from, "-dirty" when fsd's crates had changes: `build/version.rs`,
which `fs` and `fs-ext-sftpd` use too; `BUILD_COMMIT` sets the commit), then
puts it in `Ferry.app/Contents/MacOS` on macOS or beside the program in the
`Ferry/` folder elsewhere. The bundle is kept between builds: only a file that
changed is copied into it (another size or time; on macOS, a source newer than
its signed copy, and the app is signed again only then), and what it no longer
gets is removed. `scripts/build-ferry.ps1` does the same for Windows from
PowerShell (with its own copies of the PDFium and ffmpeg fetches): change the
two scripts together. A debug build of ferry-core looks for fsd in
`libs/fsd/bin`. Plain `cargo build` needs no fsd. Settings > Search
(`fsd_service.rs`) installs it with fsd's own `install-service`, and only ever
changes the service it installed: the one started with Ferry's config in
`platform::fsd_dir()`.

The backend is `crates/ferry-core`, used by the app in `crates/ferry-ui` (see
`docs/gpui.md` for how that is laid out and how to add a feature). It must not
depend on GPUI: no UI handles, events or UI threads. A UI's action wraps a
ferry-core function, runs it off the UI thread and passes progress on;
ferry-core takes callbacks for that (`emit: impl Fn(Progress)` in `transfer`,
`fsd::follow(changed)`). Put new logic in ferry-core and only the view in
`ferry-ui`. ferry-core's async libraries run on its own runtime
(`ferry_core::runtime`). Its `test-support` feature gives other crates' tests
its sample database (`db::testdb`).

Ferry talks to fsd with the `fs-protocol` crate's client
(`crates/ferry-core/src/fsd.rs`, feature `fsd`), and depends on no other fs
crate; fsd doesn't depend on ferry-core either. Code both need goes in
`fs-protocol`, as the `.efu` file lists (`fs_protocol::efu`) and the attribute
bits (`fs_protocol::attrib`) already do. The fs crates (`crates/fs-*`) follow
`crates/CLAUDE.md`. `crates/ferry-ui` is outside the workspace (`exclude` in the
root `Cargo.toml`), with its own `Cargo.lock`: build, test, lint and format it
in its folder (`docs/gpui.md`), and don't add it back to the workspace, as
GPUI's pinned versions would change the fs crates' lock. A change to fs's
`ipc_protocol.rs` bumps its `PROTOCOL_VERSION` and must keep ferry-core's
`--features fsd` tests passing and ferry-ui building in the same change. An fsd
installed separately can speak another version, so `fsd.rs` keeps its plain
message for that ("update the older one").

Rust code is formatted with rustfmt (`rustfmt.toml`): run `cargo fmt` in the
root and in `crates/ferry-ui`. `scripts/fmt-stdin.sh` runs it on one file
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

- **User data comes first.** Every write to the phone goes through
  `Device::write` and `Device::remove`, which check the version and make a
  backup. Never bypass them. The only deletes without a backup are the
  computer's Trash (`Device::trash`) and Delete permanently
  (`Device::remove_forever`), which the user picks by name and confirms, and the
  original of a move on one device that can't move in one step (another disk):
  its copy is read back first, and `Device::remove_moved` deletes the original
  only when the copy is there whole. A move between devices backs the original
  up, and a failed copy keeps it. Delete
  permanently works on the computer and on phones (never a whole storage);
  servers never get it. Tests and experiments must work on scratch copies (as
  `epub_smoke` does), never on the user's real files, and must clean up
  afterwards.
- **EPUB edits splice the original text.** `crates/ferry-core/src/books/epub.rs`
  edits by byte ranges from `books/xml.rs` tokens, so untouched markup keeps its
  exact bytes. Don't re-serialize whole documents with a DOM library. Validate
  edited XHTML/OPF with `xml::check` before storing it, and write error messages
  in plain language that name the line.
- **Slow device or zip work** runs off the UI thread, so the window stays
  responsive.
- **Archives open as folders.** `/a/b.zip!/docs/c.txt` is a file in an
  archive: `Device` lists, stats and reads such paths through
  `crates/ferry-core/src/inside.rs` (streamed from the archive, a compressed
  file unpacked into this run's scratch folder) and refuses changes there.
  Code that opens one of the computer's files by its native path must check
  `inside::is_inside` first (the pane's `on_disk`), or it looks for a file that
  isn't on the disk.
- **libmtp** is loaded at runtime with libloading, using hand-written struct
  layouts for libmtp 1.1.x on 64-bit macOS and Linux. Check the libmtp headers
  before changing them. On Windows, `devices/wpd.rs` is compiled as the `mtp`
  module instead and must keep the same API (`detect`, `Detected`, `Mtp::open`,
  `stop_copies`, `MTP_HINT`).
- **PDFium** is loaded at runtime (`preview/pdfium.rs`, `pdfium-render` with the
  `pdfium_8125` bindings), from the bundle or `libs/pdfium`
  (`scripts/fetch-libs.sh`, `.ps1` on Windows). Keep the scripts' version and
  the cargo feature in step. It is the only PDF reader in the app (lopdf is a
  dev-dependency, for building test PDFs), so the rest of the app must not
  require it: without it there is no PDF preview. The last two PDFs opened stay
  open (`pdfium::doc`), so a page doesn't parse the file again. Searching,
  marking and selecting text read the same PDFium text, so the matches listed
  are the ones marked and the text selected is the text searched. Page links go
  to their page, and only http, https and mailto addresses are opened
  (`pdfium::openable`).
- **RAR, 7z and tar** (`preview/packed.rs`, feature `archive`) are read with
  `crates/ferry-ext-archive`, which compiles RARLAB's UnRAR C++ source (a C++
  compiler is needed) and whose licence the build scripts put in the bundle.
  `zipped`, `pdfium::zipped_reader` and the scripts' `ferry.zip`/`ferry.unzip`
  pass an archive to `packed` by its name, so the preview, the column view and
  scripts read one as a ZIP. Another device's is read where it is, a range at a
  time (`DeviceReader`), and a plain tar's or stored RAR file is read in place
  (`packed::span`, as a ZIP's stored file). Only a RAR's compressed file needs
  the archive copied to the scratch folder first, as UnRAR reads only files on
  the computer. Convert to ZIP writes the ZIP through `Device::write_from`,
  never over a file there. A locked ZIP, RAR or 7z asks for its password in a
  dialog (`password_ask.rs` in ferry-ui); it's kept for the run only, never
  saved (`preview::password`), and given to the readers by `password::with`,
  which `ferry_ext_archive::with_password` passes on. UnRAR's licence allows
  reading RAR, never making it.
- **ffmpeg** (`preview/ffmpeg.rs`) plays and decodes what the app can't itself.
  It's an LGPL build in `libs/ffmpeg` (`scripts/fetch-libs.sh` or `.ps1`: BtbN's
  for Linux and Windows, its libraries built from source for macOS, carried in
  `Contents/Frameworks`), else one on the PATH; never link it in or bundle a GPL
  build. A phone's or server's file reaches ffmpeg through a small server on
  127.0.0.1 (`ffmpeg/serve.rs`): each file gets a random token, and the bytes
  are read with `Device::read_range`. With ferry-core's `libav` feature (on in
  ferry-ui), the player's probe, frames, sound and seek-bar pictures, subtitles
  inside a video and HEIF photos (`thumbs::heif_still`: tiles put together and
  turned upright as ffmpeg's tool does) are decoded in the app by ffmpeg's
  libraries (`ffmpeg/libav.rs`), loaded at runtime with libloading and
  hand-written bindings, and read a phone's file through `serve`'s pieces
  without HTTP. The bindings are for ffmpeg 9 (libavformat 63, libavcodec 63,
  libavutil 61, libswscale 10, libswresample 7) and ffmpeg 8 (62, 62, 60, 9, 6),
  whose offsets and functions are the same, and libraries of other versions
  aren't used: adding another ffmpeg means checking every offset, constant and
  function again with `ffmpeg/libav_offsets.c`. A file stays open between uses
  (the probe, a start after a seek, the next seek-bar picture) for up to 5 s,
  and the player lets go of it as it closes (`decode::let_go`): a file held open
  can't be deleted on Windows. Without the libraries, the ffmpeg program runs as
  before. `ffmpeg::available()` says whether either is there.
- **Platforms**: OS differences go in `crates/ferry-core/src/platform.rs`, not
  scattered `cfg`s. The computer's paths are app paths everywhere ("/C:/Users"
  on Windows); convert with `platform::native`/`app_path` only where the file
  system is touched. UI text names the computer with `platform::COMPUTER` and
  writes shortcuts as on the Mac (`pane::keys`, `keys::shown` in ferry-ui).
- **Scripts** (`crates/ferry-core/src/scripts.rs`) get only the `ferry` table
  and Lua's string, table, math, utf8 and coroutine libraries. Don't give them
  `io`, `os`, `package` or `debug`: their writes must go through `Device`, like
  everything else.
- **The EPUB editor is Rust only.** Don't bring back a JavaScript editor.
- **UI text** is plain, short and specific: say what happened and what to do
  next. Light and dark mode both work. The GPUI rules (icon buttons with
  tooltips, asking twice before destroying) are in `docs/gpui.md`.
- `target/` (also `crates/ferry-ui/target/`) and `libs/` are build outputs and
  aren't committed.
