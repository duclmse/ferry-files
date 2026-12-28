# fs documentation

Start with the [overview](overview.md). These docs describe how fs works now;
the [reference](reference/) docs are the contracts the code follows.

## Features

CI (`.github/workflows/fs.yml`) builds, lints and tests the workspace on Windows
Server 2025, Ubuntu and macOS on every push. On Windows it also runs the
benchmark with and without the file table crawl and installs, starts, searches
through and stops the Windows Service. On Ubuntu and macOS it does the same with
a systemd system unit and a LaunchDaemon, searched over IPC by an unprivileged
user.

| Area                                                       | State                                                                                                                                                         |
| ---------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `fsd` daemon, `fs` client, query engine                    | Everything-compatible syntax incl. `dupe:<property>`; `*.ext` answered from the extension index, sorted or not                                                |
| Store                                                      | In memory, kept as `index.fsid`                                                                                                                               |
| Archive service (`.zidx`, `.dzx`, scheduler, SIMD inflate) | Done; formats in [archive-formats.md](reference/archive-formats.md)                                                                                           |
| Restart catch-up                                           | FSEvents (macOS), USN journal (Windows), timestamp scan (Linux, Windows fallback)                                                                             |
| NTFS file table crawl (`indexer.use_mft`)                  | `auto` (default) uses it for whole-drive roots, the walk elsewhere; slower than the walk for a small root                                                     |
| Crawling disks at once (`indexer.disks_at_once`)           | Windows: roots on different physical disks crawl at the same time, one disk's roots in turn; elsewhere every root in turn                                     |
| Services                                                   | Windows Service, systemd unit, launchd job (`install-service`, `--user` or `--system`); runs the extensions. User units and LaunchAgents are not tested in CI |
| `sftpd` extension                                          | Public-key SFTP server confined to one folder                                                                                                                 |

[BENCHMARKS.md](BENCHMARKS.md) has the measured crawl times, memory and query
latencies.

### Testing on Windows

From an elevated PowerShell at the repo root (needs Rust and MSVC):

```powershell
cargo fs-build --release
cargo fs-test
# Crawl, query load and restart catch-up; add -UseMft for the file table crawl.
.\scripts\bench.ps1 windows -TargetDir C:\Windows\System32
.\scripts\bench.ps1 windows -TargetDir C:\Windows\System32 -UseMft
# Windows Service (FsDaemon, shown as Ferry Service): installs and starts it, then stops and removes it.
.\target\release\fsd.exe --config C:\path\config.toml install-service
.\target\release\fsd.exe uninstall-service
```

Each benchmark run prints a summary and exits 1 if a catch-up check fails.
Without elevation, catch-up uses the timestamp scan and the file table crawl
falls back to the walk.

## Guides

- [Usage guide](USAGE.md) - install, configure and run every component: `fsd`,
  `fs` and the TUI, watch paths, queries, REST/gRPC/IPC, archives, file lists,
  stores, extensions, scripts
- [Development guide](DEVELOPMENT.md) - toolchain, build, run, test, lint,
  change checklists, benchmarks, helper scripts
- [Benchmarks](BENCHMARKS.md) - crawl, memory, query latency, `index.fsid` and
  binary sizes
- [Overview](overview.md) - the crates, the design, the archive service

## Reference

- [fs-daemon modules](reference/fs-daemon-modules.md) - startup and shutdown,
  and what each module does
- [Query Language](reference/query-language.md) - Everything-compatible syntax,
  AST, parser, evaluator, `fuzzy:`, archive modifiers, acceptance tests
- [Memory Layout](reference/memory-layout.md) - how the memory store keeps the
  index in memory: entries, links, filters, growth and compaction
- [index.fsid Format](reference/index-fsid-format.md) - the memory store's
  snapshot file
- [Archive Sidecar Formats](reference/archive-formats.md) - `.zidx` and `.dzx`
  layouts, and how ranges are read
- [ZIP Inner Streaming](reference/zip-inner-streaming.md) - `!/` virtual paths,
  `archive_path` column, `archive.rs`, crawler/query/API/TUI changes
