# CLAUDE.md - fs

These rules cover the fs crates, `crates/fs-*` and `crates/ext/fs-ext-sftpd`.
`crates/db/*`, `crates/ext/ferry-ext-archive`, `crates/ferry-core`,
`crates/ferry-logic`, `crates/ferry-zip` (which fsd reads zips with too) and
`crates/ferry-ui` are Ferry's and follow the root `AGENTS.md`.

## Build commands

The fs crates are members of Ferry's workspace (the repo root's `Cargo.toml`,
one `Cargo.lock`, one `target/` at the root). A plain `cargo build`
takes in Ferry's backend and database drivers too, and `--workspace` also its UI
(`crates/ferry-ui`), which needs GPUI's build tools. The root
`.cargo/config.toml` has aliases for the fs crates alone (`fs-build`,
`fs-check`, `fs-test`, `fs-clippy`, `fs-doc`).

```sh
# All fs crates
cargo fs-build
cargo fs-build --release

# Single crate
cargo build -p fs-daemon          # binary: fsd
cargo build -p fs-cli             # binary: fs
cargo build -p fs-ext-sftpd       # binary: fs-ext-sftpd

# Check only (fast)
cargo fs-check

# Lint (must pass clean)
cargo fs-clippy -- -D warnings
cargo clippy -p fs-daemon --all-targets --no-default-features -- -D warnings

# Docs
cargo fs-doc
```

All crates build on Windows, Linux and macOS. `fsd install-service` registers
with the Windows SCM (`windows-service`), systemd or launchd (`service.rs`). The
systemd and launchd code compiles on every OS, so a Windows check covers it.
sftpd is an executable extension that `fsd` discovers under `extensions_dir` and
configures from `[extensions.<name>]`.

## Test commands

```sh
# All fs tests
cargo fs-test

# Single crate
cargo test -p fs-daemon
cargo test -p fs-cli
cargo test -p fs-protocol
cargo test -p fs-ext-sftpd
cargo test -p fs-common

# Single module
cargo test -p fs-daemon query::parser
cargo test -p fs-daemon store::memory_store

# With output (for debugging failing tests)
cargo test -p fs-daemon -- --nocapture

# Benchmarks (criterion)
cargo bench -p fs-daemon
```

## Project structure

`fs-common` (logger, errors, serving the extension protocol), `fs-protocol`
(IPC wire format and client, and the extension protocol's messages), `fs-cli`
(`fs` and its TUI), `fs-daemon` (`fsd`) and `fs-ext-sftpd`. What each of fsd's modules does:
[docs/fs/reference/fs-daemon-modules.md](../docs/fs/reference/fs-daemon-modules.md).
sftpd's `jail.rs` maps client paths and refuses escapes (`..`, symlinks);
`exec.rs` runs only `sha256sum` and `rm -f`, no shell.

## Key conventions

**No `unwrap()` in production paths.** Use `?` and return `Result`. `unwrap()`
is only acceptable in tests and `const` contexts.

**No `println!`.** Use `tracing::{info, warn, error, debug, trace}` everywhere.

**No comments that describe what the code does.** Only comment WHY - hidden
constraints, workarounds, non-obvious invariants.

**CPU-bound work goes in `spawn_blocking`.** Rayon walks, archive conversion,
nucleo fuzzy scoring must not block the Tokio runtime.

**No mocks for the store.** Tests use a real `MemoryStore`
(`FileStore::empty()`, or one on a `tempfile::TempDir`).

**Tantivy commits are batched.** Never call `commit()` in a loop; it flushes to
disk. The commit loop in `daemon.rs` runs every `commit_interval_secs`. Its
`IndexWriter` holds a lock file: one writer per index directory, which the
daemon's `fs.lock` or mutex ensures.

## Dependency notes

- No watcher crate: `watcher/live/` has its own backends, a disk's change log
  (`usn.rs`, `fsevents.rs`, `fanotify.rs`) and folder by folder where there is
  none (`rdcw.rs`, `inotify.rs`), all on the OS's API (`windows`,
  `objc2-core-services`, `libc`). Debounce is `watcher.debounce_ms`, 200 ms.
- `tantivy` - full-text index. Schema is defined once in `tantivy_store.rs`; do
  not add fields without migrating existing indices.
- `nucleo` - SIMD fuzzy matcher (used for `fuzzy:` queries). Called from rayon
  threads via `spawn_blocking`.
- `russh` / `russh-sftp` - pure-Rust SSH and SFTP: sftpd's server. Public-key
  auth only; no password auth.
- sftpd's `exec.rs` parses shell-style quoting for `sha256sum` and `rm -f`; a
  client quoting paths for it must quote the same way.
- Extension crates must not depend on each other.
- `windows-service` - Windows SCM integration. Only compiled on Windows
  (`#[cfg(target_os = "windows")]`).
- `rusqlite` (bundled SQLite, the workspace's) - gRPC only: the picture hashes
  fsd made for clients, in `data_dir/picture_hashes.sqlite`
  (`api/files/hash_store.rs`), and the AI model's vectors beside them. A cache
  on disk with a 2 MB page cache; never load its rows into memory.
- `candle` (through `fs-protocol/ai`) - feature `ai`, off by default: DINOv2
  vectors for gRPC's PictureHashes (`api/files/embedding.rs`), the model file
  put in `data_dir/models` by hand. `cuda` adds NVIDIA GPUs (not built on a
  Mac).
- `tonic` / `prost` - gRPC. Uses a bundled `protoc`; stubs regenerate during
  `cargo build` via `build.rs`.
- fs-daemon's APIs are cargo features, all on by default: `http` (axum, also the
  archive routes and `/fs/*`), `grpc` (tonic, protoc) and `ipc`. Code for one
  goes behind `#[cfg(feature = "...")]`; the indexer, stores and
  `ArchiveRegistry` must build with none. CI lints each alone and none. `ai`
  (gRPC plus the AI model) and `cuda` are off by default.

## Gotchas

- Virtual ZIP paths use `!/` as separator (`archive.zip!/inner/file`). String
  operations that split paths must handle this separator - do not use
  `std::path::Path` on virtual paths.
- Inner ZIP entries carry `archive_path` (`None` for real files); searches
  that should leave them out filter on it (`Condition::IsArchiveEntry`).
- A system service (`daemon --service`: every Windows service, `--system` units
  elsewhere) opens its IPC socket or pipe to all local users, and `ipc_server`
  refuses requests that act as the daemon's account (`Open`; extension
  commands unless from an administrator). A new IPC request that does that must
  be refused too. Watch path changes are allowed from an administrator only
  (`client_peer`, `may_change_watch_paths`). Searches and notices leave out other users' home
  folders for anyone else (`api/privacy.rs`).
- fsd does not follow its config file. The APIs change it through `ConfigEditor`
  (`config_edit.rs`), which writes the file and swaps the shared config; a
  setting read only at startup goes in its `AT_STARTUP` list. Extensions get
  `HostMessage::Reload` when their section changes.
- `follow_watch_paths` in `daemon/watch_paths.rs` follows changed watch paths:
  it restarts the watcher and crawls only the added roots (`crawl_roots`). A
  removed root stops being watched; its rows stay unless it was removed with
  `forget` (`forget_roots`). No watch paths means no watcher. `process_events`
  drops events outside every watch path. A missing watch path is offline, not an
  error: the watcher follows only present ones, `crawl_roots` skips missing ones
  (a walk would sweep their rows away), and one that returns is caught up
  (`catch_up_roots`).
- `[[watch]]` tables (`config::RootConfig`) join `watch_paths` in `load`, so
  code that walks the roots sees them; look settings up with
  `Config::root_config` / `content_under` / `polled`. Polled roots get no
  watcher; `daemon::polls::Polls` scans them.
- An external disk inside a watch path keeps its entries while unplugged
  (`disks_kept.rs`, `[disks] keep_unplugged`): the crawl retags them, and
  `without_unplugged` and the sibling sweep pass over them, as ejecting a disk
  arrives as its folder's deletion. A new way of removing entries must ask
  `disks_kept::unplugged` too. Back, the disk is read again whole.
- Change-log positions are per watch path (`journal::root_key`).
- Extension executables must keep stdout for the protocol and log to stderr.
- `fsd` runs whatever is in `extensions_dir`. `extensions/trust.rs` and
  `ensure_unprotected` in `api/fs/common.rs` guard it; new file-mutating routes
  must call `ensure_unprotected`.
- fsd opens a web address someone else names only through `api/web/get.rs`, whose
  resolver refuses every address that isn't public (`web/address.rs`) and gives
  the connection the ones it checked. Never follow a redirect or use a proxy
  outside it.
- New `/fs/*` routes that change the filesystem belong in the token-protected
  `mutating` router in `api/fs.rs`.
- The client must stay thin: `fs-cli` depends only on `fs-protocol`, never on
  `fs-daemon` or an extension crate. New client features go through IPC. Ferry
  (`crates/ferry-core`, feature `fsd`, used by `crates/ferry-ui`) is a client
  too and follows the same rule.
- A change to the wire format in `ipc_protocol.rs` (a variant added, moved or
  changed, a field added) bumps `PROTOCOL_VERSION`, and Ferry must build in the
  same change: `cargo test -p ferry-core --features fsd`, with `crates/ferry-ui`
  still building. A client meeting an fsd of another version gets
  `VersionMismatch` (magic and version are read before the message), so add
  variants at the end of an enum and keep `bytes_other_clients_rely_on` passing
  unless the version moves. fs-protocol's tokio stays at `net` and `io-util`:
  Ferry links it.
- A directory rename, move-in or move-out arrives as one watcher event for the
  directory alone. `process_event` walks or removes the subtree; keep that when
  changing event handling. FSEvents may report a deletion as a modification of a
  vanished path.
- fanotify and FSEvents report a move's halves unpaired (a delete and a
  create), which the point above covers. fanotify names an event's folder by
  handle: its paths are resolved through `open_by_handle_at`, which needs
  CAP_DAC_READ_SEARCH, and a folder that is gone by then has its event dropped
  (its own delete names it from its parent).
- Without a change log, only `watcher.live_folders` are followed folder by
  folder; the rest of a watch path is checked every `watcher.scan_secs` by the
  timestamp scan (`Recovery::scan`). A disk with a change log ignores
  `live_folders`: the log costs the same whatever it covers.
- `watcher.elevate` (`watcher/elevate.rs`) runs in `main` before the daemon. On
  Windows it starts fsd again elevated with `--elevated`, which shares IPC as a
  service does (the person's unelevated programs talk to it); on Linux it gives
  the program fanotify's capabilities with pkexec and setcap, and fsd runs again
  as the same user, so its files stay the user's.
- Events naming a watch path itself are dropped (`without_excluded`): a root
  that vanishes is offline and keeps its entries.
- On Unix the IPC server won't start on a socket another fsd answers on (it logs
  and leaves it), and on shutdown removes the socket only if it is still the one
  it bound (same dev and inode). A second daemon needs its own `[api] ipc_path`.
- The API servers follow their `api.*` settings (`daemon/servers.rs`): a change
  stops the old server and starts one where the config says. The old one isn't
  awaited (the change may be a request it is still answering), except IPC's
  accept loop, which removes its socket as it ends. Long-lived streams
  (`/events`, gRPC and IPC subscriptions, IPC connections) end on their
  server's stop token, or a stopped server never finishes.
- Live watcher backends (`watcher.backend`, `watcher/live/`) must report lost
  changes (`Msg::Lost`) rather than drop them; recovery runs the timestamp scan
  (FSEvents marks on macOS).
- On macOS the stream doesn't follow the watch paths themselves when a folder
  under them is left out by its full path (`watcher/live/parts.rs`): it follows
  the folders around it, and reads what lies directly above it each second.
  FSEvents' own exclusion list is no substitute: it's applied after its buffer
  overflows. Keep `WatchRoot` off: it opens every folder followed, past the 256
  files launchd gives a service. Test watcher changes under `ulimit -Sn 256`.
- Watcher events are applied by one consumer in arrival order
  (`process_events`), in batches of `indexer.event_batch_size`; do not
  reintroduce concurrent per-event tasks, which reorder a path's events.
- Exclusions that apply to the index come from `ExclusionEngine::for_config` or
  `::shared(&cfg)`, which also keep fsd's own folders (`own_dirs`: data, logs,
  sidecars) out. `ExclusionEngine::new` has the patterns only.
- Walkers come from `indexer::walk_builder`, which keeps git ignore rules out of
  the crawl. What is left out goes in its `filter_entry`, never in the visitor
  alone: the walk opens a folder before the visitor sees it, and opening a
  private one has macOS ask the user. A serial walk is `indexer::PrunedWalk`.
- On macOS without Full Disk Access, fsd opens none of `exclusions::kept_out_for`:
  private folders, and disks no watch path is on and `[disks] allowed` doesn't
  name. `WatchList::add` puts a disk on that list, and is the one place meant to
  have macOS ask (`daemon/disks.rs` calls it for a disk first met, with
  `watch_new`); Ferry's Settings open Full Disk Access. The rows there stay (the
  crawl retags them), and the meta `left_out:<root>` has the root crawled once
  fsd is let in.
- A crawl removes the rows it didn't see, but not those in a folder it couldn't
  open (`crawler::unreadable`). A disk's own folder (`/`, `C:\`) ends in the
  separator its paths go on from: compare with `store::without_slash`.
- A folder changed on macOS is swept for siblings FSEvents lost
  (`crawler/sweeps.rs`): one slow to list rests for 20 times what its sweep took,
  a minute at most, and is swept after if it changed meanwhile. `sweep_owed` runs
  in the event consumer, not in a task.
- The store is the memory store (`store/memory_store`, saved as `index.fsid`);
  there is no other. Its buffers grow by an eighth (`state::growth`), not by
  doubling.
- Memory store scans (`scan_in_blocks` in `memory_store/search.rs`) run on
  the calling thread, with `scan_pool` workers joining only when idle; a scan
  handed to the pool with `install` waits behind other queries' blocks. A
  folder condition (`parent:`, `under:`, a `path:` prefix) reads that folder's
  entries alone (`scope`, `IndexState::subtree`).
- The memory store's name filters (`memory_store/name_filter.rs`) skip blocks
  during name scans. Anything that gives an entry a name, or revives a dead one,
  must call `NameFilters::changed` for it, as `upsert` does, or searches
  silently miss that entry.
- The file table crawl streams rows to the writer; do not collect a whole
  volume's rows before sending them.
- Entries from `[file_lists]` (`indexer/file_lists.rs`) carry no marker in the
  store; `data_dir/file_lists/` records which paths each list added. Code that
  removes rows outside a watch path must not assume the crawl owns them:
  `indexer/tidy.rs` keeps every path a list's record names, and reads the
  records under `file_lists::hold()`, which `sync` holds too.
- The code index (`code_index/`) may only narrow the files Ferry reads, never
  lose one: a question lists the folder as it is, and leaves a file out only when
  its size, times and inode are those indexed. Anything else is named to be read,
  or the folder gets a state other than `Ready`. Its walk must take in at least
  what Ferry's does (`ferry-core/src/walk.rs`); how text is read and cut is in
  `fs_protocol::code` and `ferry-text`, shared with Ferry, and a change to it
  bumps `code::RULES`.
- `fs_protocol::attrib` is the one definition of the attribute bitmask and its
  Windows mapping; the store's `ATTRIB_*` names re-export it.
