# fs-daemon (`fsd`)

A cross-platform file-search daemon with Everything's query syntax: it crawls
its watch paths, follows changes, indexes names (and, if asked, contents and the
files inside ZIPs), and answers searches over IPC, HTTP and gRPC.

```sh
cargo build --release -p fs-daemon -p fs-cli         # target/release/fsd and fs
fsd --config config.toml validate-config
fsd --config config.toml daemon                      # in the foreground; Ctrl+C stops it cleanly
fs --config config.toml search "*.rs size:>1kb"
```

- Settings: [config.toml](config.toml) documents every one (Linux paths);
  `scripts/fs/config.windows.toml` and `config.macos.toml` are the same for
  those systems.
- Using it (services, APIs, tokens, ZIPs, file lists, extensions, tuning,
  troubleshooting): [docs/fs/USAGE.md](../../docs/fs/USAGE.md).
- How it's built:
  [docs/fs/reference/fs-daemon-modules.md](../../docs/fs/reference/fs-daemon-modules.md).
- Building, testing and benchmarking:
  [docs/fs/DEVELOPMENT.md](../../docs/fs/DEVELOPMENT.md).
