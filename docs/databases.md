# Databases

Databases open in a pane beside the files: a SQLite file from the list, or a connection (SQLite,
PostgreSQL, the driver extensions that are on, optionally through an SSH
server). Browse tables a page at a time, run SQL, see a table's structure and a
diagram of its foreign keys, export, and, when a connection allows it, change
data. A database's tree (tables, views, columns, SQL scripts) is in the
Developer view's sidebar under its connection. MySQL, Redis and file index
drivers are in the repo.

The backend is `crates/ferry-core/src/db.rs` and `db/`; the view is
`crates/ferry-ui/src/db.rs` and `db/`.

## Drivers and sessions

Every database is a `Driver`, and what it opens is a `Session` (`db.rs`), so the
view never asks which kind it's talking to. A session gives:

- `tree`: the next level of schemas, tables, views, indexes and columns, read as
  it's opened.
- `structure`, `count`: a table's columns, keys, indexes and `CREATE`; its exact
  row count on request.
- `open`, `fetch`, `close_cursor`: SQL as typed, or a table browse (sort, a
  `WHERE` filter), read a page at a time. A cell is cut to 4 KB in a page;
  `cell` reads it whole.
- `apply`: staged grid edits in one transaction (`dry_run` shows the SQL first).
- `export`: CSV, JSON or SQL `INSERT`s, written through `Device` to any place
  Ferry can write.
- `cancel`, usable while a query runs.

SQLite and file indexes are built in; the servers' drivers and Parquet's are
extensions (below).

`Caps` says what a driver can do (schemas, transactions, cancel, edits, keyset
paging); the view hides the rest. Each column carries its database type name.

| Driver                                                                       | Notes                                                                                                                                                                                                                                                                                                   |
| ---------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| SQLite (`db/sqlite.rs`, rusqlite)                                            | One thread per session owns the connection. Tables page by key (rowid or primary key), else by `OFFSET`. Typed SQL's unfinished results are let go after 10 minutes, as they hold a read transaction.                                                                                                   |
| PostgreSQL (`crates/db/ferry-db-postgres`)                                   | Typed SQL streams through a portal; cancel uses the server's cancel token. TLS `auto` verifies the certificate, except on this computer, where TLS is used when the server offers it.                                                                                                                   |
| MySQL, MariaDB (`crates/db/ferry-db-mysql`)                                  | Two connections: one keeps typed SQL's state (`USE`, variables, transactions), one browses and edits. Cancel is `KILL QUERY` from a third.                                                                                                                                                              |
| Redis, Valkey (`crates/db/ferry-db-redis`)                                   | Each numbered database is a schema with one `keys` table; the filter is a SCAN pattern; the query box runs one redis-cli command. Edits are made under WATCH in one MULTI.                                                                                                                              |
| Parquet (`crates/db/ferry-db-parquet`)                                       | The file as one table through a SQLite virtual table, so it takes SQLite's SQL. A query decodes only the columns it reads, and passes over the row groups whose statistics rule its condition out. `rowid` is the row's place in the file. `parquet_columns`, `parquet_row_groups` and `parquet_metadata` say how the file is made. An authorizer refuses all but reading. Built on arrow-rs' `parquet`, not DuckDB or DataFusion, for a small driver. |
| File indexes (`ferry-ui/src/db/fsid.rs`, [file-indexes.md](file-indexes.md)) | Unpacks fsd's `index.fsid` or an Everything `.efu` list once into a temporary file, and SQLite reads the ranges a query needs of it as a virtual table (`files`), so it takes SQLite's SQL; what's in a folder is found by walking down to it. An authorizer refuses all but reading; a list opened for changes also takes them to its rows, written through `Device::write`. |
| This computer's index (`ferry-ui/src/db/fsid/live.rs`)                       | The running fsd's own index as the same tables, `files` read through fsd's IPC a page at a time as each query runs, with the conditions fsd can check passed on as an fsd search. Read-only.                                                                                                            |
| Delimited text (`ferry-ui/src/db/fsid/delimited.rs`)                         | A `.csv`, `.tsv`, `.tab` or `.psv` as one table named after the file, read from the file a line at a time at each query, so a file of any size is never held whole. Opened from the preview's Open in Databases, or a connection of this kind. Read-only.                                               |

A server can be reached through one of the SFTP connections: `db/tunnel.rs` runs
the computer's `ssh -L` for the session's life. The driver connects to the
tunnel's end, and is told the server's own name beside it (`ssh_host`,
`ssh_port`), which Postgres checks the certificate against.

The connection form (`ferry-ui/src/db/connect.rs`) is made from what the drivers
say of themselves (`DriverInfo`): the types in its list are the drivers that are
on, and each type's fields are its driver's, a field with choices shown as a
list. The SSH server is asked for only when the driver has a host and a port.

Connections are saved with the app's settings; each one's form says where its
password goes, the keychain or Ferry's own file (encrypted,
`servers/secrets.rs`). A new connection starts with the place last picked. Only
a password in that file is given back to the form, for its eye button.

## Safety

User data comes first, here as everywhere in Ferry.

- **Read-only by default.** A connection changes nothing until "Allow changes"
  is turned on, and the driver enforces it: SQLite opens with
  `SQLITE_OPEN_READ_ONLY`; Postgres sets its session read-only and runs in a
  `READ ONLY` transaction; MySQL sets `SESSION TRANSACTION READ ONLY` and
  accepts only reading statements; Redis allows only its list of reading
  commands.
- **Grid edits are staged** and saved in one transaction, showing the SQL first.
  An error rolls the whole save back and names the row.
- **Destructive SQL asks twice.** `DROP`, `TRUNCATE`, `DELETE` or `UPDATE`
  without `WHERE`, and `ALTER … DROP` need a second confirmation
  (ferry-db-protocol's `guard.rs`: a word-level heuristic, a warning, not a
  security boundary).
- **SQLite files are backed up.** SQLite changes a file in place, so it can't go
  through `Device::write`:
  - On the computer, the file is copied with SQLite's online backup API (whole
    even with WAL) into Ferry's backups before the session first changes it
    (`Device::backup_with`). Before each later change its size and time are
    checked against what Ferry's last change left; if another program changed
    it, the change is refused once.
  - Restoring one (`safety::restore`) first removes `-wal`, `-shm` and
    `-journal` beside it, backed up too, or SQLite would replay them into the
    restored file.
  - A database on a phone or server is copied to the computer and opened
    read-only.
- **An `.efu` list is written whole** through `Device::write`, backed up and
  refused if another program changed it
  ([file-indexes.md](file-indexes.md#changing-a-list)). Indexes, delimited text
  and files in archives stay read-only (`Driver::read_only`, `db::connect`).
- **Postgres, MySQL and Redis have no backup.** The confirmation says so.

## Driver extensions

A driver extension is an executable named `ferry-db-<name>` in Ferry's drivers
folder (`platform::db_ext_dir`, shown in Settings > Databases). Nothing on
`PATH` is used.

- **Trust:** none runs until it's turned on by name in Settings > Databases, and
  one whose file changed since is off again. It runs with the user's rights, so
  on Unix a file or folder not the user's, or writable by others, is refused
  (`db/ext.rs`).
- **Protocol** (`crates/db/ferry-db-protocol`, version 2): Ferry starts
  `<exe> serve` and speaks protobuf with it, the messages in
  `proto/driver.proto` (built with a bundled protoc, so a driver in another
  language can be made from the same file). Each side first writes one line,
  `ferry-db 2`, and when the versions differ nothing more is sent and Ferry says
  which side to update; a driver of version 1, which spoke JSON lines, and Ferry
  of version 1 still get that message. Then Ferry writes calls on stdin and the
  driver one reply for each on stdout, each message framed by its length (a
  varint), in whatever order the calls finish. Cells travel typed: integers as
  varints, NULL as an empty cell, a whole value's bytes as they are, not in
  base64. Stdout carries only the protocol; the driver's messages go to stderr,
  which Ferry logs. Stdin closing means shut down. The password is sent over
  stdin, never on the command line or in the environment.
- **SDK:** implement the crate's `Driver` and `Session` and call `serve`;
  Ferry's side is `Client`. The PostgreSQL, MySQL, Redis and Parquet drivers are
  written this way, depend on no other Ferry crate than `ferry-db-protocol`, and aren't
  bundled: build one, put it in the drivers folder, turn it on.

Tests:
`cargo test -p ferry-db-protocol -p ferry-db-mysql -p ferry-db-postgres -p ferry-db-redis -p ferry-db-parquet`;
the server tests do nothing unless `FERRY_TEST_PG`, `FERRY_TEST_MYSQL` or
`FERRY_TEST_REDIS` names a server, and the app's test on a real index unless
`FERRY_TEST_FSID` names it (see `docs/agents/testing.md`).

## SQL scripts

Each connection can have a folder of `.sql` files (two connections may share
one), shown in its tree (`db/script.rs`, `ferry-ui/src/db/scripts.rs`). The
files are read and written with the file commands, so every save and delete goes
through `Device`, version checked and backed up.

- A query tab opened from a file saves back to it (⌘S); a save over a file
  changed since it was read is refused, and the tab offers Reload or Save as….
- A script open on two connections gets a tab for each; a save reloads the
  others that have no unsaved changes.
- Ctrl+Enter (⌘Enter too on a Mac; `db::RunSql`, changed in Settings > Keyboard)
  runs the part selected, or the script's one statement. Of several, it marks the
  one the cursor is in (`editor/choose.rs`; `db::script::statements` finds them)
  and asks: ↵ or ⌘↵ again runs it, ↑ and ↓ mark another, Esc, typing or moving
  the cursor gives it up. On MySQL, which takes several at once, ⌘A marks all.
  Run (the button) does the same. The ▶ in the gutter beside a statement runs
  that one alone (`editor/runs.rs`), and asks before one that destroys, as Run
  does. The rows it gives are under the script; their top edge is dragged.
- Format (⌥⌘L, Ctrl+Alt+L off a Mac) lays out the selection or all the SQL with
  `sqlformat`, as one undoable edit. Minify (⌥⌘M) takes out the comments and the white space it
  doesn't need (`db::script::minify`); comments databases act on (`/*! … */`,
  `/*+ … */`) stay.
- The UI says "SQL scripts", as "scripts" means the Lua scripts.

## Elsewhere

- **A database file in the file browser** (`.sqlite`, `.sqlite3`, `.db`, or a
  file starting with `SQLite format 3\0`) opens in a pane beside the
  list, or under the databases already there, as a connection kept for the
  session unless kept in the list. Drag its grip to the tabs for a tab of its
  own, or make it fill the tab (⇧⌘↩, Ctrl+Shift+Enter).
- **A Parquet file** (`.parquet`) opens the same way at its rows, only to be read,
  when the `ferry-db-parquet` driver is on; a notice says how to turn it on when
  it isn't.
- **Diagram:** a schema's tables as boxes, with a line for each foreign key
  (`db::diagram`, at most 150 tables).
- **Command palette,** after `#`: "Connect to …" for each saved connection.
- **Scripts:** `ferry.db(path)` opens an SQLite file read-only (`scripts/db.rs`,
  [scripting.md](scripting.md)).
