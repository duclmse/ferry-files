# Plan: database browser

A second view next to the file browser, reached from the activity bar. You can
browse a database's schemas and tables, page through rows, run SQL and, when you
allow it, change data. SQLite and PostgreSQL are built in. Other databases come
as driver extensions. Sizes are rough: S is under a day, M a few days, L a week
or more.

## What the user sees

- **Activity bar.** The top group becomes a view switcher, as in VS Code:
  - Files (the file browser as it is now);
  - Databases (a new 16×16 `Icon::Database`, a cylinder). Clicking the view
    that's already on shows or hides the sidebar, which is what the Sidebar
    button does today. So that button turns into the Files button and the bar
    stays the same length. Commands, Backups, History and Settings stay where
    they are.
- **Sidebar in the Databases view:**
  - The connections, each with a lock badge when it is read-only.
  - Under an open connection, a tree that loads as you expand it: schemas, then
    tables, views and indexes, then columns. Postgres shows schemas. SQLite
    shows `main` plus any attached databases.
  - A + button adds a connection.
- **Main area:** tabs, like the text editor's.
  - **Table tab:** a grid of rows that only draws what's in view. Sort by
    clicking a column. A filter box takes a `WHERE` clause. Paging uses keyset
    when the table has a primary key (no `OFFSET`), and `LIMIT`/`OFFSET`
    otherwise. Cells are cut at 4 KB, and the full value opens in the preview on
    the right. Blobs show their size and open as a hex view or as a file whose
    type is sniffed (an image shows as the image).
  - **Query tab:** the SQL editor from the text editor (its editing box and its
    colours; the colours come from the backend's syntect,
    `preview/highlight.rs`, so check that syntect's default SQL syntax is good
    enough). Cmd+Enter runs the statement at the cursor, Shift+Cmd+Enter runs
    them all, and Esc cancels. Results show in the same grid below the editor,
    with one result tab per statement, rows affected, and the time taken. Each
    connection keeps its own query history.
  - **Structure tab:**
    - columns, types, defaults, keys and indexes;
    - the `CREATE` statement;
    - row count: Postgres's estimate from `pg_class.reltuples`, or an exact
      count only when you click it.
- **From the file browser:** a `.sqlite`, `.sqlite3` or `.db` file opens in the
  Databases view, either by Open as… (a new `PeekAs::Database` in
  `app/preview.rs`, beside Text, Hex, Image, Video and Zip) or by the preview
  noticing the `SQLite format 3\0` header. That adds a temporary connection,
  kept only for the session unless you pin it.
- **Export.** A result or a table can be saved as CSV, JSON or SQL `INSERT`
  statements. The file is written to any place Ferry can write (a phone or a
  server too) through `Device::write`.

## Backend (`src-tauri/src/db/`)

```
db.rs            Driver / Session traits, the value model, the session table, Tauri commands
db/sqlite.rs     rusqlite (the workspace's 0.42, bundled, plus `backup`; new to src-tauri)
db/postgres.rs   tokio-postgres + rustls
db/ext.rs        a Driver that talks to an extension executable (below)
db/guard.rs      read-only checks, the warning for statements that destroy data, SQLite backups
```

### The driver interface

Built-in and extension drivers use the same trait, so the commands and the UI
never ask which kind they're talking to.

```rust
pub trait Driver: Send + Sync {
    fn info(&self) -> DriverInfo;              // name, title, connection form fields, caps
    fn connect(&self, spec: &Spec, secret: Option<&str>) -> Result<Box<dyn Session>>;
}

pub trait Session: Send {
    fn tree(&mut self, at: &[String]) -> Result<Vec<Node>>;         // lazy, one level
    fn structure(&mut self, table: &TableRef) -> Result<Structure>;
    fn open(&mut self, q: Query) -> Result<Cursor>;                 // SQL or table browse
    fn fetch(&mut self, c: CursorId, rows: usize) -> Result<Page>;  // paging
    fn close_cursor(&mut self, c: CursorId);
    fn apply(&mut self, edits: &[Edit]) -> Result<Applied>;         // one transaction
    fn cancel_handle(&self) -> Box<dyn Fn() + Send + Sync>;         // usable while busy
}
```

- **`Caps`** lists what the UI may offer:
  - schemas;
  - transactions;
  - cancel;
  - row edits (they need a primary key or rowid);
  - explain;
  - keyset paging. The UI hides whatever the driver lacks.
- **The value model** is `Cell`, one of these:
  - Null, Bool, Int(i64), Float(f64), Decimal(String), Text(String), Bytes {
    len, head };
  - Json(String), Date/Time/Timestamp as ISO strings;
  - Other { type_name, text }. Each column carries its database type name. Text
    and bytes are cut to 4 KB in pages, and `db_cell` fetches the whole value.
    That keeps an IPC page small, about 500 rows by default.
- **Sessions** live in `AppState` keyed by id, as the open books do
  (`books: Mutex<HashMap<u32, Book>>` with `next_book`). Every SQLite call runs
  in `blocking()`.
  - SQLite: one thread per session owns the `Connection` and gets requests over
    a channel. A rusqlite `Statement` borrows its connection, so an open cursor
    has to stay on that thread.
  - Postgres runs on Tauri's tokio runtime (`tauri::async_runtime`). src-tauri's
    `tokio` has only `rt` and `io-util`; the `fsd` feature adds `net`, `time`
    and `sync`, so Postgres needs those three in the plain dependency, or a
    build without `fsd` breaks.
- **Cancel:**
  - SQLite: rusqlite's `Connection::get_interrupt_handle()`.
  - Postgres: `Client::cancel_token()` then `CancelToken::cancel_query(tls)`.
    Both work from another thread while a query runs.
- **Cursors:**
  - SQLite steps a prepared statement.
  - Postgres binds a portal inside a transaction (`Transaction::bind`, then
    `query_portal(&portal, n)`), so a `SELECT` of 50 million rows streams. It
    doesn't load everything.
  - A cursor that isn't read for 10 minutes is closed.

### Choosing the Postgres crate

|                     | tokio-postgres (+ tokio-postgres-rustls)                               | sqlx                                                                                                                                                           |
| ------------------- | ---------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Size                | small, no macros                                                       | large: macros, its own pool and runtime glue                                                                                                                   |
| Portals / streaming | yes, `query_portal`                                                    | `fetch` streams rows; no row-count control per portal                                                                                                          |
| Cancel              | `CancelToken`                                                          | none for a running query that I know of                                                                                                                        |
| TLS                 | rustls through a connector, so no OpenSSL (as ftp and ureq already do) | rustls feature                                                                                                                                                 |
| SQLite              | –                                                                      | its sqlite driver pins its own `libsqlite3-sys`; with rusqlite 0.42 that may not link (only one `links = "sqlite3"` crate per build). Check before choosing it |

Recommendation: tokio-postgres. Cancel and portals are the two things a browser
needs, and sqlx's single API for both databases doesn't help here, because the
`Driver` trait already is that API.

Connection fields:

- host, port, database, user;
- TLS: `require` by default for anything that isn't localhost, and `prefer` for
  localhost. libpq's own default is `prefer`, but a browser that sends passwords
  should not drop to plain text silently.
- an optional CA file.
- Later: an SSH tunnel through one of the SFTP connections, using the system's
  `ssh -L` with the same askpass as now (`secrets::ssh_asks`).

### Connections and passwords

- Connections are saved in localStorage (`util::storage()`), like the server
  connections (`app/servers.rs` `Conn`, saved by `save_conn`), as
  `DbConn { id, driver, title, fields, read_only, pinned, saved }`. `saved` says
  a password is in the keychain, as `Conn::saved` does.
- `fields` is a string map that the driver's `DriverInfo` describes: a label, a
  kind (text, number, file, choice, secret) and a default for each field. So an
  extension's form is built without new UI code.
- The password goes in the keychain through `secret_set`, under `db:<id>`. The
  backend reads it with `secrets::get`, and nothing sends it back to the
  frontend.

## Safety

User data comes first, as everywhere else in Ferry.

- **Read-only by default.** A new connection is read-only until you turn on
  "Allow changes" for it. The driver enforces this, so the UI isn't the only
  guard:
  - SQLite opens with `SQLITE_OPEN_READ_ONLY`;
  - Postgres runs `SET SESSION CHARACTERISTICS AS TRANSACTION READ ONLY` after
    connecting. A statement that tries to write then fails with Postgres's own
    error, which we put in plain words.
- **Grid edits are staged.** Changed cells, new rows and deleted rows are marked
  in the grid. Save shows the SQL it will run, then runs it in one transaction.
  Any error rolls the whole save back and names the row.
- **Typed SQL** on a connection that allows changes runs as typed. A statement
  that destroys data needs a second confirmation that names what it touches:
  - `DROP`, `TRUNCATE`;
  - `DELETE` or `UPDATE` without a `WHERE`;
  - `ALTER … DROP`. `guard.rs` finds these by tokenizing the leading keywords.
    That is a heuristic, a warning only, not a security boundary.
- **SQLite files get backups.** A database file can't go through
  `Device::write`, because SQLite changes the file in place, with journals and
  WAL files beside it. So:
  - **On the computer:** before the first change in a session, copy the database
    into Ferry's backup store with SQLite's online backup API (rusqlite's
    `backup` feature), so the copy is consistent even with WAL. Record it as a
    backup so the Backups panel can restore it. Before each save, check the
    file's size and modification time against the backup's, as `Device::write`
    checks versions. If they differ, stop and ask. `Device::backup` and
    `BackupNote::append` are private to `device.rs`, so this needs a new public
    function there that makes the copy and notes it (`place` "mac", `reason`
    "replaced"). Restoring from the Backups panel puts back the main file only;
    it must also remove a stale `-wal` and `-shm` beside it, or SQLite replays
    the old WAL over the restored file.
  - **On a phone or a server:** download a working copy and browse that. Save
    writes it back with `Device::write_from` (the file on disk, not read into
    memory), which checks the version and makes a backup, the same as any other
    file.
- **Postgres has no backup.** The confirmation says so.
- **Tests** use `:memory:` and `tempfile` databases (fs's rule, "no mocks for
  SQLite"). The Postgres tests need a server: they run only when `FERRY_TEST_PG`
  names one, against a throwaway database they create and drop.

## Extensions (other databases)

### Choosing how extensions run

|                                     | Executable over stdio (recommended) | Dynamic library                   | WASM (wasmtime)             | Lua script |
| ----------------------------------- | ----------------------------------- | --------------------------------- | --------------------------- | ---------- |
| Crash isolation                     | yes, its own process                | none: a crash takes Ferry down    | yes                         | yes        |
| Can use native client libs, sockets | yes                                 | yes                               | only through host functions | no sockets |
| Written in                          | any language                        | Rust/C, with an unstable Rust ABI | Rust etc.                   | Lua        |
| Cost to Ferry                       | small                               | small, but `unsafe`               | a large dependency          | –          |

Executables fit what is already there. fsd's extensions use the same JSON-lines
pattern (`fs-common/extension_stdio.rs`). Ferry's will be a separate protocol,
though, because Ferry depends on no fs crate except `fs-protocol`.

### The protocol (`crates/ferry-db-protocol`, a new workspace member)

The root `Cargo.toml` lists `members = ["src-tauri", "fs/crates/*"]` with
`default-members = ["."]`, so the crate needs adding to `members`, and src-tauri
takes it as a path dependency, as it does `fs-protocol`.

- Ferry starts `<exe> serve`. Each line on stdin is a `Request` with an id. Each
  line on stdout is a `Reply` with the same id, or `Event { id, page }` for rows
  that stream.
- Stdout is for the protocol only, so logs go to stderr, which Ferry forwards to
  its log. Stdin closing means shut down.
- The first exchange is `Hello { version }`, answered with
  `Info { name, title, fields, caps }`. `DB_PROTOCOL_VERSION` changes whenever
  the wire format does. When the versions don't match, Ferry says which side to
  update.
- The other requests follow the `Session` trait one to one: `Connect`, `Tree`,
  `Structure`, `Open`, `Fetch`, `CloseCursor`, `Apply`, `Cancel { id }`,
  `Close`.
  - `Cancel` arrives while another request is running, so an extension has to
    keep reading stdin while it works. The SDK does that for it.
- The password is sent in `Connect` over stdin. It is never put on the command
  line or in the environment, the same rule `ssh`'s askpass follows.
- The crate also carries a small SDK: implement `Driver` and `Session`, then
  call `ferry_db_protocol::serve(driver)`. So `db/ext.rs` (the client) and an
  extension (the server) share one set of types.
- An example driver goes in the repo as a test of the SDK, for example DuckDB or
  MySQL.

### Finding and trusting extensions

- **Where:** only executables named `ferry-db-*` in Ferry's extensions folder, a
  new `platform::db_ext_dir()` beside `scripts_dir()` (the app's data, so
  `ferry-files/db-drivers`). It also goes in `settings::app_folder`, so Settings
  can show and open it. Nothing on `PATH`.
- **When it runs:** none runs until you turn it on by name in Settings >
  Databases > Drivers. That page shows the file's path. It refuses a file that
  is writable by others or not owned by you, as fsd's `extensions/trust.rs`
  does.
- **What it may do:** a driver runs with your rights. The Settings page says so
  in plain words. That's the trade-off for letting drivers use native client
  libraries.

## Tauri commands

Each command goes in four places: the function with
`#[tauri::command(rename_all = "snake_case")]`, `generate_handler!` as
`db::name`, `build.rs`, and `capabilities/default.json`. Its types are mirrored
in `src/api.rs`.

- `db_drivers`: what's built in and turned on, with their forms and caps.
- `db_connect` / `db_disconnect`
- `db_tree`, `db_structure`
- `db_open` (SQL or a table browse with sort, filter and key) / `db_fetch` /
  `db_close`
- `db_cancel`
- `db_cell`: one whole value.
- `db_apply`: staged edits; returns what changed, or the row that failed.
- `db_export`: a cursor written as CSV, JSON or SQL to a path, through
  `Device::write`.
- `db_ext_list` / `db_ext_enable`

## Frontend

- **`Ctx`:**
  - `view: RwSignal<View>`, where `View` is `Files` or `Databases`. The activity
    bar sets it. `Browser` (`shell.rs`) shows `<Sidebar/>` and the panes, or
    `<DbSidebar/>` and `<DbMain/>`.
  - `Browser` already swaps its main area: with `ctx.editor` set, it shows the
    full-window `TextEditor` in place of the panes, and the panes unmount. Their
    state is in `Ctx` signals, so folders and tabs come back, but scroll
    positions don't. The Databases view can do the same at first; keeping the
    panes mounted and hidden is a separate change.
- **`Db`:** a `Copy` struct of signals, like `Ep`, holding the open sessions,
  the tabs, staged edits and history. Contexts are got when a component is
  created.
- **Files:**
  - `app/db.rs`: the view and `Db`;
  - `app/db/tree.rs`;
  - `app/db/grid.rs`: virtual rows; reuse the row virtualization in `rows.rs` if
    it fits;
  - `app/db/sql.rs`: the editor, run and cancel;
  - `app/db/conn.rs`: the connection form, built from `DriverInfo.fields`.
- **Buttons** are icons with `title` and `aria-label`: run, run all, cancel,
  save edits, discard, add row, delete row, export, refresh.
- **Styles** use the `base.css` tokens, in light and dark mode. The grid's NULL
  is shown in a muted colour, never as the text "NULL", so it can't be confused
  with the string.

## Phases

0. **Preparation (S–M).** Checks first, then groundwork that changes nothing the
   user sees. The checks' findings go into this plan, so the later phases start
   from facts.
   - **Checks:**
     - **SQL colours.** src-tauri's syntect has `default-syntaxes`, which
       includes Sublime's SQL syntax. Try it in the preview on SQLite and
       Postgres samples (a CTE, `RETURNING`, `$1` parameters, `$$`-quoted
       function bodies, `--` and `/* */` comments). Say whether it's good enough
       or a `.sublime-syntax` of our own is needed.
     - **rusqlite.** The workspace pins 0.42 with `bundled` (one
       `libsqlite3-sys`, because of `r2d2_sqlite`). Add it to src-tauri from the
       workspace with `backup` as well. Check that it builds on macOS, Linux and
       Windows (`cargo check --target x86_64-pc-windows-gnu`), with and without
       `--features fsd`, and note how much it adds to the bundle.
     - **tokio and TLS for Postgres.** src-tauri's `tokio` has `rt` and
       `io-util`; `fs-protocol` adds `net`. On a scratch branch (Postgres itself
       is phase 2), add `net`, `time` and `sync` to the plain dependency, and
       tokio-postgres with tokio-postgres-rustls. Check that a build without
       `fsd` still works, and that `cargo tree -d` shows one `rustls`, the one
       ureq and ftp already use.
     - **SQLite backups.** `Device::backup` and `BackupNote::append` are private
       to `device.rs`. Write the signature of the public function that copies a
       database with the backup API and notes it (`place` "mac", `reason`
       "replaced"), and how the Backups panel's restore removes a stale `-wal`
       and `-shm`.
     - **Open decisions 1 and 2.** Decide them, or say which phase needs the
       answer: phase 1's layout depends on 2 (a view or a pane kind), phase 3 on
       1 (in place or a working copy).
   - **Groundwork.** Builds stay free of warnings both ways, so add only what is
     used or tested:
     - a test helper that builds a `tempfile` SQLite database for phase 1's
       tests: a rowid table, a `WITHOUT ROWID` table, a blob, text over 4 KB,
       NULLs, and enough rows to page. Done: `db/testdb.rs`.
     - `Icon::Database` and `View { Files, Databases }` were meant to come here
       too. An unused enum variant warns (`dead_code`) in the UI's build, and
       nothing in the file browser would use either yet, so they come with
       phase 1.
   - Done when the plan holds the findings (below) and the groundwork is
     committed.
1. **The view and SQLite, read-only (L).**
   - `Icon::Database` (a 16×16 cylinder), `View` and `ctx.view`, the activity
     bar view switch, the Databases sidebar.
   - rusqlite moves from `[dev-dependencies]` to `[dependencies]`.
   - `Driver`/`Session`, `db/sqlite.rs`, tree, structure, the table grid with
     paging, the query tab with cancel.
   - Open `.sqlite` files from the file browser.
   - Tests: paging, keyset over a rowid table and a `WITHOUT ROWID` table,
     interrupt, cell truncation.
2. **PostgreSQL (M).** tokio-postgres with rustls, portals, cancel token,
   read-only sessions, the keychain. Tests behind `FERRY_TEST_PG`.
3. **Changing data (M).** Staged edits, the SQL preview, transactions, the
   warning for statements that destroy data, SQLite backups and the version
   check, export.
4. **Extensions (L).**
   - The `ferry-db-protocol` crate and SDK, `db/ext.rs`, Settings > Drivers, the
     trust checks.
   - One example driver.
   - The protocol's own tests: a round trip through a test driver, cancel
     arriving mid-query, a version mismatch.
5. **Later (M each):**
   - SSH tunnels;
   - `ferry.db` in Lua scripts (read-only queries, through `Session`, never raw
     connections);
   - a diagram of foreign keys;
   - a Databases section in the command palette.
6. **SQL scripts (M).** A folder of `.sql` files for each connection, shown in
   its tree and opened as query tabs that save back to the file. See "SQL
   scripts" below.

## Phase 0 findings

Checked on macOS (arm64) on 2026-11-30.

### SQL colours

syntect's default SQL grammar is good enough for phase 1, not for long:

- **Right:** keywords, including multi-word ones (`ORDER BY`, `INSERT INTO`,
  `PRIMARY KEY`, `IS NOT NULL`); `'…'` strings with `''` inside; `--` and
  `/* */` comments, also over several lines; `$$` bodies, coloured as SQL; `NULL`.
- **Wrong:**
  - `"quoted identifiers"` come out as strings, and in SQLite and Postgres they
    are names. That's the one that misleads.
  - Not keywords: `RETURNING`, `TRUNCATE`, `EXPLAIN`, `PRAGMA`, `IF EXISTS`,
    `WITHOUT ROWID`, `LANGUAGE`, `TRUE`; nor `DROP` after `ALTER TABLE t`.
  - `$1`: only the `1` is a number. `1.5e3`, `0x1F` and `-2` are coloured only
    in part, or not at all.
- **Fix (S):** our own `sql.sublime-syntax`, added to the defaults with
  `SyntaxSet::into_builder()`. Loading a grammar from text needs syntect's
  `yaml-load` feature, which src-tauri doesn't have; or the grammar is compiled
  to a dump in `build.rs`, with `yaml-load` only as a build dependency. Do it in
  phase 1, after the grid.

### rusqlite

- `rusqlite = { workspace = true, features = ["backup"] }` builds with and
  without `--features fsd`, with no new warnings. There is still one
  `libsqlite3-sys` (0.40, bundled), shared with fs. The root
  `.cargo/config.toml`'s `LIBSQLITE3_FLAGS` (`SQLITE_DEFAULT_MEMSTATUS=0`) now
  applies to Ferry's SQLite too; nothing in the browser needs memory statistics.
- Cargo warns about unused dependencies (`unused dependency rusqlite`), so it is
  a dev-dependency until phase 1 uses it.
- **Windows:** SQLite and rusqlite compile for `x86_64-pc-windows-gnu`. It was
  first checked with zig as the C compiler; now MinGW is installed
  (`brew install mingw-w64`, which cargo and cc-rs find on their own), and the
  whole `cargo check --target x86_64-pc-windows-gnu` passes with no warnings
  once `libs/pdfium/pdfium.dll` exists (tauri-build checks its resources; an
  empty file does for a check, removed afterwards). CI builds Windows for real.
- **Linux:** not checked here; CI builds it.
- **Size:** SQLite's compiled code is about 1.7 MB (`__TEXT`, release, arm64),
  next to a 21.2 MB `ferry-files` binary today, so at most about 8% more.
  `ferry-fsd` has its own copy already, since they are separate executables.

### tokio and TLS for Postgres

Tried and taken out again: tokio's `net`, `time` and `sync` in the plain
dependency, plus `tokio-postgres = "0.7"` (0.7.18) and
`tokio-postgres-rustls = "0.13"`.

- Builds without `fsd`.
- One `rustls` (0.23.46), the one ureq, suppaftp and idevice use, with `ring`;
  no `aws-lc-rs`.
- 20 new crates: `tokio-postgres`, `postgres-protocol`, `postgres-types`, `md-5`,
  `stringprep` and its Unicode tables, `whoami` (the default user name), and
  `x509-cert`, `der` and `spki` from tokio-postgres-rustls (channel binding).
  Two new duplicates: `fallible-iterator` 0.2 beside 0.3, and `const-oid` 0.9
  beside 0.10. Both are small.

### SQLite backups

The copy shares the naming and the index line with `Device::backup`, so that
splits in two: the private `backup` keeps reading through the transport, and a
new public function makes the copy with a closure, which keeps rusqlite out of
`device.rs`:

```rust
impl Device {
    /// Backs up the SQLite database at `path` before it's changed in place. `copy` writes a
    /// consistent copy to the path it's given (SQLite's online backup, so a database in WAL mode
    /// is copied whole). The copy is named and noted like any other backup ("mac", "replaced").
    /// Refused anywhere but on this computer.
    pub fn backup_with(&self, path: &str, copy: impl FnOnce(&Path) -> Result<()>) -> Result<PathBuf>;
}
```

Restoring is `safety::restore`, which puts the backup back with
`Device::write_from`. When the backup starts with `SQLite format 3\0`, it:

1. refuses while a database session has that file open;
2. removes `<path>-wal`, `<path>-shm` and `<path>-journal` where they exist,
   with `Device::remove`, so they are backed up too. A stale `-journal` is as
   bad as a stale WAL: SQLite rolls a hot journal back into the restored file.
3. Then it writes the main file.

The sidecar files go first: if the restore stops in between, the old database
is missing its WAL, which was backed up and can be put back. In the other
order, the restored file would sit next to the old WAL, and SQLite would replay
it into the file without a word.

### Decisions 1 and 2

Decided on 2026-11-30, as recommended:

- **2: a separate view**, as planned. A pane kind can come after phase 3.
- **1: in place on the computer**, with `backup_with` and the size and time
  check, as planned. A working copy doubles the disk used and the time taken on
  a large database. Phones and servers use a working copy either way.

## Phase 1 notes

Done: the backend (`db.rs`, `db/sqlite.rs`) with its tests, and the frontend
(`app/db.rs`, `app/db/grid.rs`, `app/db/query.rs`, `app/db/split.rs`,
`styles/db.css`).

- **rusqlite features:** `column_decltype` (a result's declared column types).
  `backup` comes with phase 3, which uses it.
- **Commands:** as listed above, plus `db_count` (a table's row count, asked for
  apart, since `count(*)` reads the whole table).
- **Cells:** only what SQLite gives: NULL, integer, float, text and bytes.
  Numbers travel as strings, so an i64 isn't rounded by JavaScript, and a float
  reads as SQLite writes it (`2.0`, not `2`).
- **One thread per session** owns the `Connection` (a `Statement` borrows it),
  and does the session's work in turn.
- **Tables page by key, with nothing held between pages.** Each page is its own
  query, `… WHERE (keys) > (last) ORDER BY keys LIMIT n`, by the rowid or a
  `WITHOUT ROWID` table's primary key. Sorted by a column, or a view: `OFFSET`.
- **Typed SQL is read from its statement, a page at a time.** A part-read
  statement keeps a read transaction open, which without WAL makes other
  programs wait to write, so results unread for two minutes are let go of with a
  plain message.
- **Cancel** is `sqlite3_interrupt`. SQLite keeps stopping new statements while
  any statement is part-read, so after Cancel the session lets go of part-read
  results too; the next query then runs as usual (tested).
- **Splitting SQL into statements** is the frontend's job: rusqlite's `Batch`
  doesn't give statement offsets, and the editor needs them anyway for
  Cmd+Enter (the statement at the cursor).
- **`db_pick`:** the + in the Databases sidebar picks an SQLite file on the
  computer with the system's open dialog.
- **Frontend files:** the tree is in `app/db.rs` (it's small), and the editor is
  `app/db/query.rs`, not `sql.rs`; `conn.rs` comes with phase 2's form.
- **A table's tab** shows Rows or Structure, switched in its bar; the tree's ⓘ
  button opens Structure straight away. Rows has a WHERE box (Enter applies it),
  sorting by a header (up, down, off), and Count rows, asked for apart.
- **The grid** draws only the rows in view (24px each), reads the next page
  when two screens from the end, and keeps its place when its tab is shown
  again. A picked cell's whole value shows below it, read with `db_cell` when
  the grid has only its start; pictures in blobs show as pictures. Arrows, Page
  Up/Down, Home/End move; Cmd+C copies the whole value. NULL shows as a muted ∅.
- **The query tab** runs the statement at the caret or those selected
  (Cmd+Enter), or all in turn (Shift+Cmd+Enter), stopping at the first error,
  with a result tab per statement. Esc or Stop cancels. Errors name the line in
  the editor, not in the statement.
- **Opening from the files:** double-clicking a `.sqlite`, `.sqlite3`, `.db` or
  `.db3` file, or the preview's "Open in Databases", adds it to the sidebar for
  the session (the pin keeps it) and switches to the view.
- **Left for later:** our own `sql.sublime-syntax` (see the Phase 0 findings);
  until then quoted identifiers are coloured as strings. Saved connections keep
  no open tabs across launches.

## Phase 2 notes

Done: `db/postgres.rs` with its tests (`db/postgres/tests.rs`), and the
connection dialog (`app/db/conn.rs`).

- **Crates:** tokio-postgres 0.7 (no default features but `runtime`),
  tokio-postgres-rustls 0.13, rustls 0.23 with `ring`, and `bytes`; tokio gains
  `net`, `time` and `sync`. Still one rustls, and no OpenSSL or aws-lc-rs.
- **A session is a task** on Tauri's async runtime, which owns the `Client` and
  does the session's work in turn; `Session`'s calls wait for it with
  `blocking_recv`, inside `blocking()` like SQLite's.
- **Read-only** three ways: the session's default is `READ ONLY`
  (`SET SESSION CHARACTERISTICS`), every request runs in `BEGIN READ ONLY` and is
  rolled back, and SQL that starts or ends a transaction (`BEGIN`, `COMMIT`,
  `ROLLBACK`, `END`, `ABORT`, savepoints, two-phase commit) is refused before
  it's sent, so the read-only one can't be left. Writes are then refused by the
  server (tested). This doesn't stop everything: `dblink` or a function that opens its own
  connection can still write. The real boundary is a role that may only read;
  the dialog says so.
- **Typed SQL is read from a portal**, a page at a time. The read-only
  transaction stays open while a portal is part-read, with a savepoint per
  request so an error doesn't end it. Portals unread for ten minutes are let go
  of (checked every 30 s), as a long transaction holds back vacuum.
- **Tables page by primary key, else by `ctid`**, else (a view, or a sort column)
  by `OFFSET`. Key values go back to the server as the bytes it sent, so any
  key type pages exactly.
- **Values** are decoded from the binary format by type: integers, numeric (in
  full), floats, text, bytea, bool, date/time/timestamp(tz)/interval (with BC
  dates and infinity), uuid, inet/cidr, json/jsonb, arrays and records; any
  other type shows as the server's text for it. Cut values are kept up to 64 MB
  for `db_cell`.
- **Cancel** is `CancelToken::cancel_query` over the same TLS settings.
- **TLS:** "auto" (the default) is "when offered" on this computer and
  "certificate checked" elsewhere; then "checked", "required, not checked",
  "when offered" and "off". "Checked" trusts the usual authorities plus the CA
  certificate file when one is given. A server with a self-signed certificate
  needs "required, not checked", and the error says so; the signatures of the
  handshake are still checked.
- **Passwords** are typed in the dialog and kept in the keychain
  (`secret_set`, id `db:<key>`). The frontend sends only that id
  (`db_connect`'s `secret`); the backend reads the password itself. Removing
  the connection clears it.
- **The dialog** is built from `db_drivers`' fields (text, number, secret,
  choice and file), so a driver needs no frontend code. It opens with the
  server button beside + in the sidebar, or a connection's edit button. Saving
  connects; a connection that fails is kept, to be fixed.
- **Tests:** the decoding and SQL-reading tests always run. The server tests
  need `FERRY_TEST_PG`, a connection string for a role that may create
  databases (`host=localhost port=5432 user=postgres`); each test makes its own
  database and drops it. With `FERRY_TEST_PG_CA` (a PEM file) the "checked"
  mode is tested against a server whose certificate that CA signed. Run on
  PostgreSQL 17 with TLS on.

## Phase 3 notes

Done: changing rows in the grid, the SQL shown before saving, the warning before
SQL that destroys data, SQLite's backups and version check, and exporting rows.

- **Allowing changes** is per connection (`allow_changes`, off by default), set
  in the connection dialog or with the lock in the sidebar, which reconnects.
  Only a database on this computer can allow changes: a copy read from a phone
  or a server stays read-only (the lock shows, but can't be clicked), because
  its changes would be lost with the copy. Reconnecting, closing a tab or
  removing the connection is refused while a table has changes not saved.
- **SQLite** opens the file `SQLITE_OPEN_READ_ONLY` unless changes are allowed.
  Before the session's first change the file is backed up with the online
  backup API, through `Device::backup_with` (so it's in the Backups panel, and
  restoring it refuses a database that's open and removes its `-wal`, `-shm`
  and `-journal` through `Device::remove`). After that, each change first checks
  the file's size and time against what Ferry's last change left; if another
  program changed it, the change is refused once and the next one backs up
  again.
- **Postgres** keeps reads in the read-only transaction. A statement that may
  write, and saved edits, run in a read-write transaction of their own,
  committed only if all of it works. There's no backup on a server; the
  warning says so. A `SELECT` that writes (`nextval`, a function that changes
  rows) counts as a read and fails on the read-only path. Edits are
  refused on a table without a primary key: `ctid` changes when a row is
  updated, so it can't tell rows apart safely.
- **Edits are staged** in the grid (`Staged` in `app/db/grid.rs`): changed
  cells, added rows and rows to delete, shown until saved or discarded. Sort,
  filter and Refresh are refused while there are any. Save asks `db_apply`
  for the SQL first (`dry_run`) and shows it; OK runs the same edits in one
  transaction. Rows are found by their key's values as read, so a row changed
  meanwhile by someone else is updated by key all the same; a row that's gone
  makes the save fail and nothing is kept. Views and tables without a key
  can't be edited. Bytes and values too long to show whole can't be typed.
- **The warning** (`db/guard.rs`) reads the words of each statement, outside
  strings and comments: `DROP`, `TRUNCATE`, `DELETE` or `UPDATE` without
  `WHERE` (also inside `WITH`, and `EXPLAIN ANALYZE`), and `ALTER TABLE … DROP`
  of a column or constraint. It's a heuristic to confirm, not a
  boundary; `db_open` refuses such SQL unless it was confirmed.
- **Export** writes every row (nothing cut) of a table, with its sort and
  filter, or of a query's statement, as CSV, JSON or SQL `INSERT`s, to a file
  picked in a save dialog, through `Device::write_from` (a file it replaces is
  backed up). Bytes are base64 in CSV and JSON and hex literals in SQL.
- **Still true:** an SQLite query's results that aren't read to the end hold a
  read transaction, which in a database without WAL keeps other programs from
  writing until they're let go of (`IDLE`).

## Phase 4 notes

Done: the `ferry-db-protocol` crate (types, wire format, client, SDK),
`db/ext.rs`, Settings > Databases, the trust checks, and the example driver
`ferry-db-csv`.

- **The crate** now holds the types the view and the drivers share (moved from
  `db.rs`, with `&'static str` made `String` so they can be read back) and
  `export.rs`, so a driver writes exports with the same `Writer`. `db.rs`
  keeps its own `Driver` and `Session` traits, which take Ferry's `Opts`
  (the backup); `ext.rs` adapts an extension to them.
- **The wire format** differs from the plan above in three ways. There are no
  `Event`s: rows come a page at a time from `Fetch`, as from the built-in
  drivers, so nothing streams. `Hello` is answered with `{version, info}` in
  one reply (no separate `Info`), sent even when the versions differ, so Ferry
  can say which side to update; a driver refuses every other request until a
  `hello` in its own version. `Cancel` has no id: one process serves one
  session, so it stops whatever is running, and is sent with id 0, unanswered.
  There's no `Close`: closing stdin ends the driver, and Ferry kills it if it
  hasn't ended a second later. `Count`, `Cell` and `Export` were added to match
  the `Session` trait.
- **The SDK** reads stdin on one thread and runs each request on its own, so
  `Cancel` reaches a running call. Its tests run a test driver over pipes: a
  round trip, cancel mid-query, both version mismatches, a driver that stops.
  The CSV driver is tested as its own process (`tests/csv_driver.rs`), and
  through `db/ext.rs` by an ignored test (`ext_runs_the_csv_driver`), which
  needs `cargo build -p ferry-db-protocol` first.
- **Names:** a driver is named after its file (`ferry-db-csv`), whatever it
  says, so it can't pass for a built-in. A field kind Ferry doesn't know is
  shown as text. The connection dialog lists drivers with a field other than a
  file, so a driver for database files only isn't offered anywhere yet.
- **Turning on** checks trust and asks the driver its form; then its name is
  kept with its file's size and time in `ferry-files/db-drivers.json` (beside
  the folder, not in it). A file that changed since counts as off, and Settings
  says so. The checks run again before each start.
- **Trust, on macOS and Linux:** the file and every folder above it must be
  yours or root's, not writable by group or others (a sticky folder such as
  `/tmp` is allowed above the drivers folder), not a link, and executable.
  **On Windows** only "a file, not a link" is checked: ACLs aren't read. The
  folder is in the user's AppData, which others can't write to unless changed.
- **Backups:** an extension's "file" fields are files on the computer. When
  changes are allowed, the first SQL run or edits saved copy them first, with
  `Device::backup_with` and a plain file copy. The driver may have the file open
  (an SQLite-style database with WAL), so the copy isn't guaranteed to match;
  a driver for a server has no backup, as with Postgres.
- **The example** is a CSV folder driver, not DuckDB or MySQL: it needs no
  native library or server, so it builds and tests everywhere. It only reads.

## Phase 5 notes

### SSH tunnels

Done: a server connection can go "Through SSH", through one of the SFTP
connections in Settings > Connections (`db/tunnel.rs`).

- **ssh:** the computer's `ssh -N -L 127.0.0.1:<port>:<host:port>`, made by
  `sftp::Address::forward` with the SFTP connection's options, key and
  askpass, so the password comes from the keychain as for SFTP. The forward
  runs on its own connection (`ControlMaster=no`, `ControlPath=none`): one
  shared with SFTP would keep the forward after this `ssh` ends. The tunnel
  lasts as long as the session; disconnecting kills `ssh`.
- **The port** is one nobody listened on a moment before. Another program could
  take it in between; then `ssh` stops (`ExitOnForwardFailure`) and that's
  said. Ready means the port can't be bound any more, so the database never
  sees an empty connection. `ssh` gets 20 seconds.
- **The host and port** are as the SSH server sees them. Postgres connects to
  the tunnel with `hostaddr`, keeping `host` for checking the certificate, so
  TLS checks the real name. An extension's "host" and "port" fields are
  replaced by the tunnel's end, so its TLS (if any) sees 127.0.0.1.
- **Errors:** an sshd that won't forward is named (`AllowTcpForwarding`); a
  tunnel that closes later turns the next error into "The SSH tunnel closed."
- **Tested:** the target and port checks, and `ssh` failing to reach a server.
  `a_tunnel_forwards` (ignored) needs an SSH server, `FERRY_TEST_SSH` and
  `FERRY_TEST_SSH_KEY`; it hasn't been run, nor has a Postgres reached through
  a tunnel.

### `ferry.db` in scripts

Done: `ferry.db(path)` opens an SQLite file on the script's device, with
`db:query(sql)` and `db:tables()` (`scripts/db.rs`, documented in
`docs/scripting.md`).

- **Read-only, through `Session`:** it's the SQLite driver's session, opened
  with no changes allowed (`db::open_read_only`), not a raw connection, so a
  write is refused by the same read-only connection as in the view. It isn't
  one of the view's sessions and isn't listed there.
- **Files only.** Server connections need the view's saved fields and
  passwords, which live in the frontend and the keychain under the view's ids;
  giving scripts those is left for later. A phone's or server's file is copied
  first (`files::local_copy`), as the view does.
- **Values:** integers and floats become Lua numbers, text and blobs whole
  strings (fetched with `Session::cell` when the page cut them), NULL
  `ferry.null`. Every row is read into memory; the script's memory limit is
  what stops a huge result.
- **Stop** cancels a running query (a thread watches the flag and calls
  `Session::cancel`), tested with an endless recursive query.

### Foreign key diagram

Done: the diagram button by a schema opens a tab with its tables as boxes of
columns and a line from each foreign key to the column it refers to
(`db_diagram` in `db.rs`, `app/db/diagram.rs`). Clicking a box opens the table.

- **Backend:** one call reads the schema's tables and each one's structure
  (the same `structure()` as the Structure tab). At most 150 tables; the rest
  are counted and the note says so.
- **Layout** is plain Rust, no library: a table stands one column right of the
  tables it refers to (longest path; a cycle stops growing after n rounds),
  tables with no keys either way come last in wrapped columns. Lines cross
  where the schema's keys cross; there's no crossing reduction. Boxes list 40
  columns, then "and N more".
- **Names:** Postgres gives the referred table as `regclass` text, so "name"
  or "schema.name", perhaps quoted; both are matched. Keys to another schema
  are listed in the note, not drawn. A key that names no columns goes to the
  primary key.
- Drawn as SVG with the theme's tokens, so it follows light and dark mode.
  No zoom or dragging yet.

### The command palette

Done: the palette (⌘K) has a Database group, in either view: "Connect to …"
for each connection that isn't open, "New query on …" for each connection
(it connects first), and "Show the tab …" for each open tab. The App group
gains "Show the databases" or "Show the files". Connecting and new queries
count as actions, so `>` keeps them.

- Tables aren't listed: the tree is read a branch at a time as it's opened,
  and the palette's choices are made at once, without waiting for a server.
  Listing them would mean caching each session's tables; left for later.
- A connection that can't connect says why in the sidebar, as when it's
  clicked there, so the palette opens the sidebar then.

### Managing connections

The sidebar's + and the gear beside it (or "Manage database connections" in
the palette) open a dialog listing every connection, laid out as Settings >
Connections (`app/db/manage.rs`): a filter, and + for a new connection, whose
form opens under it with a button for each driver (SQLite, PostgreSQL and the
extension drivers), so a file and a server are added the same way. Each row
shows the driver, where it is, whether it's open and why it couldn't connect,
and can be connected or disconnected, renamed in place, changed (servers and
files on the computer; the form opens under the row), copied (servers; a copy's
password is typed again), kept (one opened for the session only), moved up or
down (the sidebar's order), and removed, after asking. Removing or
disconnecting a connection whose tabs hold unsaved row changes is refused, as
in the sidebar. Escape closes the open form, then the dialog. The dialog lives
in the main area, so it opens with the sidebar hidden too.

## MySQL and Redis drivers

Extension drivers, each its own crate and executable: `crates/ferry-db-mysql`
(MySQL and MariaDB) and `crates/ferry-db-redis` (Redis and Valkey). They depend
only on `ferry-db-protocol`, not on ferry-core, and nothing bundles them yet:
build one and put it in the drivers folder, then turn it on in Settings >
Databases. Both have `host` and `port` fields, so "Through SSH" works for them.

- **MySQL** (`mysql` crate, pure Rust: rustls with ring, flate2's Rust zlib).
  - Two connections. The SQL one keeps its state between statements (`USE`,
    variables, transactions), and a query's rows are read from the server as
    they're paged through, on a thread of its own. Running another query lets
    the old results go: the rest is read off the connection, and after 2
    seconds the query is stopped with `KILL QUERY` (not at once, which could hit
    the connection's next query). The other connection browses the tree and
    tables, counts and saves edits; its UPDATEs count matched rows
    (`CLIENT_FOUND_ROWS`), so saving a value as it was still finds its row.
  - Tables page by primary key (`(k) > (?) ORDER BY k LIMIT ?`), else by
    offset; edits need a primary key, and run in one transaction.
  - Read-only: both connections run `SET SESSION TRANSACTION READ ONLY`, and the
    driver checks the server took it. Typed SQL must also be one statement
    starting with SELECT, SHOW, DESCRIBE, EXPLAIN, WITH, TABLE, VALUES, HELP or
    USE, with no `INTO OUTFILE`/`DUMPFILE` and no `/*! … */` comments.
  - Cancel runs `KILL QUERY` from a third connection, for whichever connection
    is busy. Exports use `Dialect::Mysql` (backtick names, backslashes doubled).
  - TLS choices as Postgres's; "auto" checks the certificate except on this
    computer. `prefer_socket` is off, so 127.0.0.1 through a tunnel isn't
    swapped for a local server's socket.
- **Redis** (`redis` crate, sync, rustls with ring; RESP3 when the server has
  it, else RESP2).
  - Each numbered database is a schema (`db0`…) with one table, `keys`: key,
    type, ttl (seconds), size and value. Strings show their first 4 KB
    (GETRANGE); collections show their first 10 items as JSON. A cell's whole
    value is read again by key.
  - The filter is a SCAN pattern. Keys can't be sorted: SCAN has no order.
  - The query box runs one command, typed as for redis-cli, on a connection of
    its own (SELECT and MULTI carry over). A list reply is rows of `#, value`,
    a map's `field, value`. SUBSCRIBE, MONITOR, QUIT and others that would
    leave the connection unreadable are refused.
  - Edits (strings only for values; ttl; renaming; adding a string; deleting)
    are checked under WATCH and made in one MULTI, so a key changed meanwhile
    saves nothing.
  - Read-only is the driver's own list of commands that only read: Redis has no
    read-only session. Cancel sends `CLIENT UNBLOCK … ERROR` for a blocked
    command, and stops a walk through the keys at its next SCAN.
- **Tested** through the protocol, as Ferry runs a driver (`tests/server.rs`,
  ignored without a server), against MySQL 8.4, MariaDB 11, Redis 7 and
  Redis 5 (RESP2) in Docker. Redis before 6 has no KEEPTTL, so values aren't
  typed there. Not tested: TLS, SSH tunnels, and the drivers in the app.

## SQL scripts

Each connection can have a folder of SQL scripts. Two connections can use the
same folder, for example a test and a live copy of one database. A query tab
today keeps its SQL only in memory (`QueryTab.text`), and closing it loses the
SQL. The UI says "SQL scripts", not "scripts", which already means the Lua
scripts (Run script…).

The file work is done by the file commands there are: `list`, `read_text`,
`write_text` (with `base_version`), `mkdir`, `rename` and `remove`, so every
write and delete goes through `Device`, checked and backed up. Two commands are
new (`src-tauri/src/db/script.rs`): `db_sql_dir`, which makes a connection's
folder in the app's data, and `db_format`, Format's layout (the `sqlformat`
crate). The frontend is `src/app/db/scripts.rs`.

Status: 1 to 4 and Format are built; 5 is not.

1. **A folder for each connection (S).**
   - `DbConn` gains `#[serde(default)] sql_dir: String`: the folder's app path
     on the computer, empty for none.
   - The connection form gets an "SQL scripts" field with Choose… (`db_pick`
     with `folder`) and a button that makes one (`db_sql_dir`):
     `<app data>/ferry-files/sql/<connection name>`.
   - Sharing needs nothing stored: connections with the same path list the same
     files. The form says "Shared with …" when another connection uses the
     folder.
   - A connection without a folder, such as one opened from the file browser,
     gets one made when it first needs one: a new script or folder in the
     sidebar, or Save as….
2. **The folder in the sidebar (M).**
   - Under each open connection, a "SQL scripts" branch after the schemas,
     listed a level at a time like `Branch`: folders, then `.sql` files.
   - It's listed even when the connection can't connect, since the files don't
     need the session. Opening a script connects first, as "New query on …"
     does.
   - The branch's buttons: new script, new folder, show in Files, refresh. A
     folder's: new script, rename, show in Files, delete; a script's: rename,
     show in Files, delete (backed up, through `remove`). Names are typed in the
     tree; a name with no extension gets `.sql`.
   - Renaming moves the open tabs with the file. Deleting closes them, and is
     refused while one has unsaved changes.
3. **Query tabs tied to a file (M).**
   - `QueryTab` gains `file: Option<ScriptFile>` with `path`, `version` and the
     saved text. The tab is titled `name.sql · connection`, with `•` while it
     has unsaved changes.
   - ⌘S saves with `write_text` and `base_version`. If the file changed since it
     was read, the save is refused and the tab shows Reload, which reads it
     again and drops the tab's changes; Save as… keeps them instead.
   - ⇧⌘S, or Save on a "Query n" tab, is Save as…: a name typed in the bar,
     saved in the connection's folder, and the tab is that script's from then.
   - Closing a tab with unsaved changes is refused, like a grid's unsaved row
     changes (`holds_changes`), and so are disconnecting and changing the
     connection.
   - Format (⇧⌥F) lays out the selection, or else all the SQL: a clause a line,
     keywords in capitals, four spaces. It's one edit, so Undo takes it back.
4. **One script open on two connections (S).**
   - It opens in one tab per connection. A tab is tied to one session, and so
     are its results' grids, so this is the smallest change.
   - When one tab saves, the others with the same file read it again if they
     have no unsaved changes. A tab that has them keeps its text and its old
     version, so its next save is refused and nothing is overwritten.
   - The alternative, one tab per file with a connection picker, would move
     result grids between sessions: much larger.
5. **Later (S each).**
   - Re-list the folder when fsd sees it change, as the file panes do.
   - "Open script … on …" in the command palette.
   - Folders on servers and phones. The commands already work on any device,
     but such a folder can be listed only while its device is connected, so
     the computer comes first.

## Open decisions

1 and 2 are decided (see "Decisions 1 and 2" above); what was weighed is kept
here.

1. **Editing a local SQLite file.** The plan edits it in place, after a backup
   made with the backup API. The other way is to always edit a working copy and
   save it back with `Device::write`. A working copy is simpler and matches
   every other write in Ferry, but it doubles the disk used and the time taken
   on a large database. It also hides the changes from other programs that have
   the file open until you save.
2. **A view or a pane kind.** The plan makes Databases a separate view. A
   database could instead open inside a pane, next to a file pane in a split.
   The Editor view shows this is possible: it is `ViewMode::Code`, and
   `PaneView` (`pane.rs`) puts `CodeView` in place of the file body. But a
   database isn't a folder, and a pane's `src`/`cwd`, tabs, history and filter
   all assume one, so it still touches `pane_state.rs` widely. It could come
   after phase 3.
3. **The extension trust model.** A driver runs with your rights once you turn
   it on. The safer alternative is WASM, but that costs a large dependency and
   rules out native client libraries.
