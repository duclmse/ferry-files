# AGENTS.md

Instructions for AI coding agents working in this repo. `README.md` explains
what the app does and how the code is laid out.

## Ground rules

- Don't invent facts, APIs or library behaviour. When you're unsure, say so.
- Explain trade-offs when you choose an approach.
- Only claim to have run, built or tested what you actually ran. Say what wasn't
  tested.

## What to read

This file has the rules for every change. The rest is by subject: before you
change something, read the file for it, and leave the others:

| Changing                                                                       | Read first                                              |
| ------------------------------------------------------------------------------ | ------------------------------------------------------- |
| the app's window (`crates/ferry-ui`)                                           | `docs/gpui.md`                                          |
| fsd, `fs` and their crates (`crates/fs-*`, `crates/ext/fs-ext-sftpd`)          | `docs/agents/fs.md`                                     |
| what's in which crate, a dependency, or what Ferry and fsd share               | `docs/agents/crates.md`                                 |
| the build scripts, cargo features, the bundle, `vendor/`                       | `docs/agents/building.md`                               |
| PDFs, EPUB books (`preview/pdf`, `books`)                                      | `docs/agents/documents.md`                              |
| ZIP, RAR, 7z, tar and ISO (`inside`, `preview/archive`, `transfer`)            | `docs/agents/archives.md`                               |
| pictures, videos, sounds, ffmpeg (`files/convert`, `preview/media`)            | `docs/agents/media.md`                                  |
| Find and Replace in folder (`find_in`, `walk.rs`), fsd's code index            | `docs/agents/search.md`                                 |
| phones, Nearby computers, git, tags                                            | `docs/agents/files.md`, and `docs/nearby.md` for Nearby |
| Lua and JavaScript scripts, request scripts, Format                            | `docs/agents/scripts.md`                                |
| databases and their drivers (`crates/db`, `db`)                                | `docs/databases.md`                                     |
| a test that needs a device, a server or your files; a new reader's fuzz target | `docs/agents/testing.md`                                |

A new rule goes in the file for its subject; it goes here only when every
change needs it.

## Build and test

```sh
cargo test -p ferry-core                      # the backend; one part of it: cargo test -p ferry-core find_in
cargo test -p ferry-core --features fsd,archive   # with its fsd client, RAR, 7z, tar and ISO, as the app has it
cargo test -p ferry-ui && cargo clippy -p ferry-ui --all-targets   # the app: a plain cargo build or test at the root leaves it out
cargo fs-test && cargo fs-clippy -- -D warnings   # the fs crates
scripts/ferry.sh run                          # the app with an fsd, building what's stale
scripts/ferry.sh build --debug                # the app bundle
```

The other crates' tests are `cargo test -p NAME`. Features off in ferry-core and
on in ferry-ui (`fsd`, `archive`, `libav`, `grpc`, `bun`) have to build both ways.
`ferry.sh clean` takes long to build again: run it only when asked. Change
`scripts/ferry.sh` and `scripts/ferry.ps1` together.

Rust code is formatted with rustfmt (`rustfmt.toml`): run `cargo fmt --all`
at the root. `scripts/fmt-stdin.sh` runs it on one file
(`scripts/fmt-stdin.sh < f.rs`); the pre-commit hook in `.githooks/` uses it on
the staged Rust files. Turn the hook on once per clone with
`git config core.hooksPath .githooks`.

Keep builds free of warnings. If an `rtk` hook filters command output, use
`rtk proxy cargo …` to see the raw compiler output.

Before quitting a running copy of the app, check that it isn't the user's own
session.

## Where code goes

- `crates/ferry-core` is the backend, and never depends on GPUI. Put new logic
  there and only the view in `crates/ferry-ui`.
- Logic that needs nothing of the computer it runs on goes in
  `crates/ferry-logic`, which must build for `wasm32-unknown-unknown`.
- Ferry talks to fsd only through `crates/fs-protocol`. A change to its
  `ipc_protocol.rs` bumps `PROTOCOL_VERSION`.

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
- **Slow device or zip work** runs off the UI thread, so the window stays
  responsive.
- **A path can be inside an archive** (`/a/b.zip!/docs/c.txt`). Code that opens
  one of the computer's files by its native path must check `inside::is_inside`
  first.
- **Files and answers from elsewhere are hostile.** A size or count read from
  one is checked before room is made for it, and added with `checked_add`.
- **Platforms**: OS differences go in `crates/ferry-core/src/platform.rs`, not
  scattered `cfg`s. The computer's paths are app paths everywhere ("/C:/Users"
  on Windows); convert with `platform::native`/`app_path` only where the file
  system is touched. UI text names the computer with `platform::COMPUTER` and
  writes shortcuts as on the Mac (`pane::keys`, `keys::shown` in ferry-ui).
- **UI text** is plain, short and specific: say what happened and what to do
  next. Light and dark mode both work. The GPUI rules (icon buttons with
  tooltips, asking twice before destroying) are in `docs/gpui.md`.
- `target/` and `libs/` are build outputs and aren't committed.
