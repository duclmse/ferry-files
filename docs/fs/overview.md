# fs overview

fs is a file-search daemon with voidtools Everything's query syntax. Ferry uses
it for searches; it also runs on its own.

## Crates

| Crate          | Builds         | What it is                                                                 |
| -------------- | -------------- | -------------------------------------------------------------------------- |
| `fs-common`    |                | Logger setup, base error types, the extension protocol                     |
| `fs-protocol`  |                | IPC wire format and client; code fsd and Ferry share (`efu`, `attrib`)     |
| `fs-daemon`    | `fsd`          | The daemon: crawler, watchers, stores, query engine, APIs, archive service |
| `fs-cli`       | `fs`           | Command line and TUI client, over IPC                                      |
| `fs-ext-sftpd` | `fs-ext-sftpd` | Extension: an SFTP server confined to one folder                           |

Ferry's `ferry-core` depends only on `fs-protocol` (feature `fsd`); fsd depends
on no Ferry crate.

## Design

- **Stores.** The memory store keeps packed entries with parent pointers and a
  shared name buffer, saved as `index.fsid`. Tantivy holds file contents for
  content search. See [memory-layout.md](reference/memory-layout.md) and
  [index-fsid-format.md](reference/index-fsid-format.md).
- **Queries.** Everything's syntax, parsed by a hand-written recursive-descent
  parser (`query/parser`) and run by `query/evaluator`. `fuzzy:` (nucleo) and
  `dupe:` are fs's own additions. See
  [query-language.md](reference/query-language.md).
- **Keeping up.** Live watchers (a disk's own change log: the USN journal,
  FSEvents, fanotify; else ReadDirectoryChangesW or inotify per folder), with
  catch-up after a restart; the NTFS file table crawl for whole drives on
  Windows.
- **APIs.** IPC (Unix socket or named pipe), HTTP (axum) and gRPC (tonic), each
  a cargo feature (`ipc`, `http`, `grpc`) and a switch under `[api]`.
- **Services.** `fsd install-service` sets up a Windows Service, systemd unit or
  launchd job, which also runs the extensions.

## Archive service

Off unless `archive_service.enabled = true`. It serves ZIPs as a read-only file
system over HTTP:

- `.zidx`: a little-endian node table and string pool built once per ZIP, for
  listing a folder or finding a file without reading the ZIP's directory again.
- `.dzx`: checkpoints every 64 KB of a deflated file, so an HTTP `Range` request
  starts at the nearest one instead of inflating from the start.
- Routes `/archive/:id/dir`, `/file`, `/index`, `/search`; the id is the first
  24 hex digits of the BLAKE3 of the ZIP's path, so it stays the same across
  restarts.
- A scheduler (per-archive semaphores, per-client token buckets, deficit round
  robin) so no client or archive takes all the CPU, each step switched in
  config.
- Inflate with AVX2 copies when built with `target-feature=+avx2`, scalar
  otherwise.

Formats: [archive-formats.md](reference/archive-formats.md). Paths inside a ZIP
(`a.zip!/x`) in the index:
[zip-inner-streaming.md](reference/zip-inner-streaming.md).
