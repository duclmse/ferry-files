# Crates

Each crate but ferry-wasm has a README saying what it is and how to build and
test it. `db/` holds the database drivers and their protocol, `ext/` the
extensions.

| Crate                                                | Builds                   | What it is                                                                  |
| ---------------------------------------------------- | ------------------------ | --------------------------------------------------------------------------- |
| [ferry-ui](ferry-ui/README.md)                       | `Ferry`                  | The app (GPUI), outside the workspace with its own `Cargo.lock`             |
| [ferry-core](ferry-core/README.md)                   |                          | The app's backend: devices, transfers, previews, search, scripts, databases |
| [ferry-logic](ferry-logic/README.md)                 |                          | Logic that needs nothing of the computer, shared with fsd's web page        |
| ferry-wasm                                           | `logic.wasm`             | ferry-logic for fsd's web page ([web/NOTES.md](../web/NOTES.md))            |
| [ferry-request](ferry-request/README.md)             |                          | Request files (.http, Postman, Bruno, curl and the like), read and written  |
| [ferry-ext-archive](ext/ferry-ext-archive/README.md) |                          | RAR, 7z and tar reading                                                     |
| [ferry-db-protocol](db/ferry-db-protocol/README.md)  | `ferry-db-csv` (example) | Database drivers' types, protocol and SDK                                   |
| [ferry-db-postgres](db/ferry-db-postgres/README.md)  | `ferry-db-postgres`      | Driver extension: PostgreSQL                                                |
| [ferry-db-mysql](db/ferry-db-mysql/README.md)        | `ferry-db-mysql`         | Driver extension: MySQL and MariaDB                                         |
| [ferry-db-redis](db/ferry-db-redis/README.md)        | `ferry-db-redis`         | Driver extension: Redis and Valkey                                          |
| [fs-daemon](fs-daemon/README.md)                     | `fsd`                    | The file-search daemon                                                      |
| [fs-cli](fs-cli/README.md)                           | `fs`                     | fsd's command line and TUI, over IPC                                        |
| [fs-protocol](fs-protocol/README.md)                 |                          | fsd's IPC wire format and client; the only fs crate Ferry uses              |
| [fs-common](fs-common/README.md)                     |                          | Logger, error types, the extension protocol                                 |
| [fs-ext-sftpd](ext/fs-ext-sftpd/README.md)           | `fs-ext-sftpd`           | fsd extension: an SFTP server over one folder                               |

Rules for changes: the root [AGENTS.md](../AGENTS.md) for Ferry's crates,
[CLAUDE.md](CLAUDE.md) and [docs/fs](../docs/fs/README.md) for the fs crates.
