# fs-cli

`fs`, the command line and terminal UI for [fsd](../fs-daemon/README.md). It
talks to a running fsd over IPC (a Unix socket or named pipe) and depends only
on [fs-protocol](../fs-protocol/README.md).

```sh
fs search "*.rs size:>1kb"           # Everything's syntax; --json, or --efu FILE for a file list
fs search report --ext pdf --modified today   # flags for the common filters
fs tui                               # search as you type
fs info | stats | memory | logs -f   # what the daemon is doing
fs watch list | add PATH | remove PATH [--forget]
fs config get [KEY] | set KEY VALUE | unset KEY | reload
fs reindex | tidy | events
fs ext sftpd status                  # a command for an extension
```

`fs --help` and `fs <command> --help` list every option. It finds the daemon's
IPC path in fsd's config (`--config FILE`, or the default). `~` and environment
variables in a query's paths are filled in here, as fsd may run under another
account.

The query language: [docs/fs/reference/query-language.md](../../docs/fs/reference/query-language.md).
Using fs and fsd: [docs/fs/USAGE.md](../../docs/fs/USAGE.md).
