# Crates

Each crate has a README saying what it is and how to build and
test it. `db/` holds the database drivers and their protocol, `ext/` the
extensions.

| Crate                                                | Builds                   | What it is                                                                  |
| ---------------------------------------------------- | ------------------------ | --------------------------------------------------------------------------- |
| [ferry-ui](ferry-ui/README.md)                       | `Ferry`                  | The app (GPUI); a plain `cargo build` leaves it out (`-p ferry-ui`)         |
| [ferry-core](ferry-core/README.md)                   |                          | The app's backend: devices, transfers, previews, search, scripts, databases |
| [ferry-logic](ferry-logic/README.md)                 | `logic.wasm` (`web`)     | Logic that needs nothing of the computer, shared with fsd's web page        |
| [ferry-zip](ferry-zip/README.md)                     |                          | Zip files, read (locked ones too) and written, for Ferry and fsd            |
| [ferry-text](ferry-text/src/lib.rs)                  |                          | Text files' encodings, for Ferry and fsd                                    |
| [ferry-request](ferry-request/README.md)             |                          | Request files (.http, Postman, Bruno, curl and the like), read and written  |
| [ferry-ext-archive](ext/ferry-ext-archive/README.md) |                          | RAR, 7z, tar and ISO reading                                                |
| [ferry-db-protocol](db/ferry-db-protocol/README.md)  | `ferry-db-csv` (example) | Database drivers' types, protocol and SDK                                   |
| [ferry-db-postgres](db/ferry-db-postgres/README.md)  | `ferry-db-postgres`      | Driver extension: PostgreSQL                                                |
| [ferry-db-mysql](db/ferry-db-mysql/README.md)        | `ferry-db-mysql`         | Driver extension: MySQL and MariaDB                                         |
| [ferry-db-redis](db/ferry-db-redis/README.md)        | `ferry-db-redis`         | Driver extension: Redis and Valkey                                          |
| [fs-daemon](fs-daemon/README.md)                     | `fsd`                    | The file-search daemon                                                      |
| [fs-cli](fs-cli/README.md)                           | `fs`                     | fsd's command line and TUI, over IPC                                        |
| [fs-protocol](fs-protocol/README.md)                 |                          | fsd's IPC wire format and client; the only fs crate Ferry uses              |
| [fs-common](fs-common/README.md)                     |                          | Logger, error types, the extension protocol                                 |
| [fs-ext-sftpd](ext/fs-ext-sftpd/README.md)           | `fs-ext-sftpd`           | fsd extension: an SFTP server over one folder                               |

## Which crate uses which

An arrow goes from a crate to one it's built with; a dotted one is there only
with the cargo feature named on it.

```mermaid
flowchart TD
  subgraph ferry [Ferry]
    ui["ferry-ui<br/>(Ferry)"]
    core[ferry-core]
    logic["ferry-logic<br/>(logic.wasm, feature web)"]
    request[ferry-request]
    archive[ferry-ext-archive]
  end
  subgraph db [Database drivers]
    postgres["ferry-db-postgres"]
    mysql["ferry-db-mysql"]
    redis["ferry-db-redis"]
    dbprotocol[ferry-db-protocol]
  end
  subgraph fs [fs]
    daemon["fs-daemon<br/>(fsd)"]
    cli["fs-cli<br/>(fs)"]
    sftpd["fs-ext-sftpd"]
    common[fs-common]
    protocol[fs-protocol]
  end
  zip[ferry-zip]
  text[ferry-text]

  ui --> core
  ui --> protocol
  core --> logic
  core --> request
  core --> dbprotocol
  core --> protocol
  core --> zip
  core -. archive .-> archive
  logic -. "zip (on by default)" .-> zip
  logic --> text
  protocol --> text
  archive --> zip
  postgres --> dbprotocol
  mysql --> dbprotocol
  redis --> dbprotocol
  daemon --> common
  daemon --> protocol
  daemon --> zip
  cli --> protocol
  sftpd --> common
  common --> protocol
```

`archive` is on in ferry-ui and off in ferry-core. ferry-ui's tests use
ferry-zip too.

Some programs work together without being built with each other, so the diagram
doesn't show it: Ferry talks to fsd over IPC or gRPC and to the database drivers
over their protocol, fsd runs fs-ext-sftpd, and fsd serves `logic.wasm`.

The `ai` and `cuda` features of ferry-core, fs-protocol and fs-daemon add candle,
from [vendor](../vendor/README.md). Its candle-core still brings in the `zip`
crate, which none of the crates here use.

Rules for changes: the root [AGENTS.md](../AGENTS.md) for Ferry's crates,
[docs/agents/fs.md](../docs/agents/fs.md) and [docs/fs](../docs/fs/README.md) for the fs crates.
