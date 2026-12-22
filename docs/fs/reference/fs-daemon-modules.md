# fs-daemon modules

A map of `crates/fs-daemon/src`, the daemon `fsd`. Each file's own doc comment
has the details; `crates/fs-daemon/config.toml` documents every setting, and
`crates/fs-protocol/proto/fs.proto` the gRPC service.

## Startup and shutdown (`daemon.rs`)

1. Load and validate the config; start logging (JSON, daily files in `log_dir`).
2. Refuse to run twice: a locked `fs.lock` on Unix (`fs.pid` beside it
   has the PID), a named mutex on Windows.
3. Open the stores (`store::FileStore::from_config`, the memory store, plus
   Tantivy) and the archive registry.
4. Start the background loops: extensions, the Tantivy commit loop, memory-store
   snapshots, file lists, stats counts, tidying (`daemon/upkeep.rs`).
5. Start the watcher, then the IPC, REST and gRPC servers that are both built in
   and switched on; tell systemd it's ready. The servers follow config
   changes from then on (`daemon/servers.rs`).
6. Crawl when the index is new; otherwise catch up on what changed while stopped
   (`watcher/journal`), root by root.
7. Apply watcher events until asked to stop (Ctrl+C, SIGTERM, `fsd stop`, the
   service manager).
8. Stopping: wait for a running crawl's writer, commit Tantivy, save the memory
   store's `index.fsid`, then stop the extensions.

## Modules

| Path                                              | What it does                                                                                                                                                                                      |
| ------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `main.rs`                                         | `fsd` subcommands: `daemon`, `stop`, `validate-config`, `generate-token`, `generate-cert`, `install-service`, `uninstall-service`, `service-status`, `zidx`                                                        |
| `config.rs`, `config_edit.rs`                     | The config, its defaults and checks; changes made through the APIs, written back to the file                                                                                                      |
| `daemon.rs`, `daemon/`                            | Lifecycle (above); crawl spawning, polled roots, the skip list, watch-path changes, disks connected (`daemon/disks.rs`), upkeep loops, the API servers                                                                                                            |
| `watch_list.rs`                                   | Adding and removing watch paths while running                                                                                                                                                     |
| `service.rs`, `stop.rs`                           | Running under the Windows SCM, systemd or launchd; a clean `fsd stop`                                                                                                                             |
| `watcher/`                                        | Live changes (`live/`: a disk's change log, USN, FSEvents or fanotify, else ReadDirectoryChangesW or inotify per folder), `elevate` (`watcher.elevate`), and catch-up after a restart (`journal`: USN replay, timestamp scan)                                             |
| `indexer/crawler`                                 | Full crawl (a parallel walk), applying events, sweeping what a crawl didn't see                                                                                                                   |
| `indexer/mft.rs`                                  | Windows: first crawl read from the NTFS file table                                                                                                                                                |
| `indexer/disks.rs`, `priority.rs`                 | Crawling roots on different disks at once; lower priority for rescans                                                                                                                             |
| `disk_book.rs`                                    | The disks met (`[disks] watch_new`) by path and volume identity; a watch path on one is present only while that disk is mounted there |
| `indexer/exclusions.rs`                           | Path patterns, hidden files, network content rules                                                                                                                                                |
| `indexer/content.rs`                              | Text extraction for content search, by extension limit                                                                                                                                            |
| `indexer/archive.rs`                              | ZIP inner entries as `a.zip!/x` paths ([zip-inner-streaming.md](zip-inner-streaming.md))                                                                                                          |
| `indexer/file_lists.rs`                           | Everything `.efu` file lists as searchable entries                                                                                                                                                |
| `indexer/tidy.rs`                                 | Removes what the config no longer covers, then compacts                                                                                                                                           |
| `store/memory_store`                              | Default store: packed entries, name filters, sort orders, `index.fsid` snapshots ([index-fsid-format.md](index-fsid-format.md))                                                                   |
| `store/tantivy_store.rs`                          | Full-text content index                                                                                                                                                                           |
| `query/`                                          | Everything's syntax: `parser/` (lexer, grammar, modifiers, predicates), `evaluator/` (plan, execute, post-filters), dates, sizes, globs, macros, `dupe:` ([query-language.md](query-language.md)) |
| `api/ipc_server.rs`                               | IPC: length-prefixed postcard frames (`fs_protocol::ipc_protocol`) over a Unix socket or named pipe                                                                                               |
| `api/rest.rs`                                     | HTTP: `/search`, `/stats`, `/metrics`, `/health`, `/file`, `/open`, `/events`, `/watch_paths`, `/reindex`, `/config`; `api.web_dir`'s pages, else fsd's own page (`web/index.html` and `web/logic.wasm`, built in)                                                        |
| `api/fs.rs`                                       | HTTP `/fs/*`: read, a zip's directory (`fs/zipfile.rs`), drives, write, copy, move, delete (or to the Trash), restore from the Trash (`fs/trash.rs`), mkdir (writes need the token)                                                      |
| `api/terminal.rs`                                 | HTTP `/terminal`: a shell for the web page, in a pseudo-terminal over a WebSocket, off unless `api.terminal` is set |
| `api/files.rs`, `files/`                          | What `/fs/*` and gRPC's file calls share: path checks, protected paths, listing, copying, drives, the Trash, renames that never replace; thumbnails (`thumbnail.rs`), and Find similar pictures' hashes for gRPC (`hashing.rs`) with those kept in `data_dir/picture_hashes.sqlite` (`hash_store.rs`), and with feature `ai` the AI model's vectors (`embedding.rs`: DINOv2 from `data_dir/models`, kept there too) |
| `api/grpc.rs`, `grpc_files.rs`                    | gRPC `FileSearch` service (tonic, with reflection); its file calls                                                                                                                                |
| `api/tls.rs`                                      | TLS for REST and gRPC (`api.tls_cert`, `api.tls_key`) and `fsd generate-cert`                                                                                                                   |
| `api/auth.rs`, `os_login.rs`, `privacy.rs`        | Bearer token or OS account sign-in; what a shared daemon shows each user                                                                                                                          |
| `api/open.rs`                                     | Opening a file (or one inside a ZIP, through a temporary copy) in its default app                                                                                                                 |
| `api/archive/`, `archive/`, `zidx/`, `scheduler/` | The archive service: registry and `/archive/*` routes, streaming inflate and `.dzx`, `.zidx`, request scheduling ([archive-formats.md](archive-formats.md))                                       |
| `extensions.rs`, `extensions/`                    | Finding, trusting and supervising extension executables                                                                                                                                           |
| `process_memory.rs`                               | The daemon's own memory use, for stats                                                                                                                                                            |
| `error.rs`                                        | `AppError`                                                                                                                                                                                        |
