# ferry-core

Ferry's backend. Every place files live, everything that reads, moves and
searches them, and the app's state. It knows nothing of the UI: a UI wraps
these functions, runs the slow ones off its thread, and gets progress through
callbacks (`emit: impl Fn(Progress)` in `transfer`, `fsd::follow(changed)`).
Its async libraries run on its own runtime (`runtime`).

## Where things are

| Where                                                       | What                                                                                                                      |
| ----------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------- |
| `device.rs`, `local.rs`, `inside.rs`                        | `Device`, which every read and write goes through; the computer; paths inside archives (`a.zip!/x`)                       |
| `devices/`                                                  | adb (USB and Wi-Fi), MTP (libmtp, or `wpd.rs` on Windows), iPhones (usbmuxd and AFC), USB serials, finding and connecting |
| `servers/`                                                  | SFTP, SMB, NFS, WebDAV, FTP, S3, Everything, another computer's fsd, the keychain                                         |
| `transfer.rs`                                               | Copying, moving, comparing and syncing, with progress and cancel                                                          |
| `dupes.rs`, `rename.rs`, `import.rs`, `undo.rs`, `files.rs` | Duplicates, renaming many, importing photos, undo, finding by name                                                        |
| `fsd.rs`, `fsd_query.rs`, `fsd_service.rs`                  | Searching the computer with fsd, and installing it as a service (feature `fsd`)                                           |
| `preview/`                                                  | Archives, PDFs (PDFium), pictures, media and ffmpeg, text colouring, subtitles, thumbnails                                |
| `books/`                                                    | EPUB reading, editing by byte ranges, and batch work                                                                      |
| `db.rs`, `db/`                                              | Database drivers and sessions ([docs/databases.md](../../docs/databases.md))                                              |
| `scripts.rs`, `scripts/`                                    | Lua scripts ([docs/scripting.md](../../docs/scripting.md))                                                                |
| `safety.rs`, `local_history.rs`                             | Backups, and the editor's earlier saves                                                                                   |
| `terminal.rs`                                               | Shells in a pseudo-terminal, local, over adb or ssh                                                                       |
| `state.rs`, `settings.rs`, `platform.rs`                    | What's connected and open; settings; what differs between operating systems                                               |

## Features

| Feature        | Adds                                                                                                |
| -------------- | --------------------------------------------------------------------------------------------------- |
| `fsd`          | Searching the computer through fsd, and folders that list again when fsd sees them change           |
| `archive`      | RAR, 7z, tar and ISO, through [ferry-ext-archive](../ext/ferry-ext-archive/README.md) (needs a C++ compiler) |
| `libav`        | ffmpeg's libraries loaded in the app, in place of running the ffmpeg program                        |
| `test-support` | `db::testdb`, a sample SQLite database for other crates' tests                                      |

All are off here and on in ferry-ui. Both ways must build without warnings.

## Tests

```sh
cargo test -p ferry-core
cargo test -p ferry-core --features fsd
cargo test -p ferry-core --features archive
cargo test -p ferry-core --features libav     # needs libs/ffmpeg
cargo run -p ferry-core --example smoke [-- adb|mtp]   # a connected phone, scratch files only
```

The rules every change follows (writes through `Device`, platform code in
`platform.rs`) are in the root [AGENTS.md](../../AGENTS.md), which says where each
subject's own are (EPUB splicing: [documents.md](../../docs/agents/documents.md)).
