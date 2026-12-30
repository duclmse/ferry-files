# Using fs

How to install, configure and run every part of the workspace: the `fsd` daemon,
the `fs` client and its TUI, the APIs, archive indexing and the archive service,
Everything file lists, and the `sftpd` extension.

For a full description of each module, see [reference/](reference/). For
building and testing from source, see [DEVELOPMENT.md](DEVELOPMENT.md).

- [Using fs](#using-fs)
  - [1. The pieces](#1-the-pieces)
  - [2. Install and first start](#2-install-and-first-start)
  - [3. Configuration](#3-configuration)
  - [4. Watch paths](#4-watch-paths)
  - [5. The `fs` client](#5-the-fs-client)
  - [6. Searching](#6-searching)
  - [7. `fsd` commands](#7-fsd-commands)
  - [8. Running as a service](#8-running-as-a-service)
  - [9. APIs](#9-apis)
    - [9.1 Tokens](#91-tokens)
      - [Signing in with the computer's accounts](#signing-in-with-the-computers-accounts)
      - [A user of fsd's own](#a-user-of-fsds-own)
      - [Downloads](#downloads)
      - [TLS](#tls)
    - [9.2 REST](#92-rest)
    - [9.3 gRPC](#93-grpc)
    - [9.4 IPC](#94-ipc)
    - [9.5 Change notifications](#95-change-notifications)
  - [10. Files inside ZIPs, and the archive service](#10-files-inside-zips-and-the-archive-service)
  - [11. Everything file lists](#11-everything-file-lists)
  - [12. The index: restarts and catch-up](#12-the-index-restarts-and-catch-up)
  - [13. Extensions](#13-extensions)
    - [13.1 Loading](#131-loading)
    - [13.2 sftpd](#132-sftpd)
  - [14. Library crates](#14-library-crates)
  - [15. Scripts](#15-scripts)
  - [16. Troubleshooting](#16-troubleshooting)

## 1. The pieces

| Crate          | Binary         | What you use it for                                                                                                |
| -------------- | -------------- | ------------------------------------------------------------------------------------------------------------------ |
| `fs-daemon`    | `fsd`          | The daemon: crawls the watch paths, follows changes, answers searches over IPC, REST and gRPC, and runs extensions |
| `fs-cli`       | `fs`           | The command-line client and a terminal UI. It talks to `fsd` over IPC only                                         |
| `fs-protocol`  | –              | The IPC wire format and client, for programs that talk to `fsd`                                                    |
| `fs-ext-sftpd` | `fs-ext-sftpd` | Extension: serves one folder over SFTP, public-key login only                                                      |
| `fs-common`    | –              | Logging, error types and the extension protocol, shared by the others                                              |

One config file drives everything. `fsd` reads all of it, `fs` reads only
`api.ipc_path` from it, and each extension reads its own `[extensions.<name>]`
section.

## 2. Install and first start

**From a release build:**

```sh
# Windows (PowerShell)
scripts\ferry.ps1 build fs [-Zip]             # fsd, fs and the extensions, release mode, in a folder
                                              # (and zip): target\release\bundle\fs
scripts\ferry.ps1 install fs                  # copies them, writes a config that indexes every
                                              # drive of the PC's own
scripts\ferry.ps1 install fs -System -Service # for the whole computer, as a Windows service (admin)

# Linux / macOS
scripts/ferry.sh build fs [--zip]             # the same, in target/release/bundle/fs (and a tarball)
scripts/ferry.sh install fs                   # user install (~/.local/bin), config, user service
sudo scripts/ferry.sh install fs --system     # system-wide, with a system service
```

To install on another computer, copy the folder (or the zip) there and run the
`ferry.ps1 install fs` or `./ferry.sh install fs` in it. `-Uninstall` and
`--uninstall` remove the programs and keep the config and the index.

**Starting it by hand.** `scripts/fsd.ps1 start` and `scripts/fsd.sh start`
start fsd only if it isn't already running. If fsd is installed as a service and
stopped, they start the service. Otherwise they start `fsd daemon` in the
background and wait for it to answer over IPC.

They look for a config in this order:

1. `$FS_CONFIG`;
2. `./config.toml`;
3. the installed config;
4. `scripts/config.default.toml`.

The last one watches nothing until you add a watch path (see section 4).

```sh
fsd --config config.toml validate-config     # check it first
fsd --config config.toml daemon              # run in the foreground (Ctrl+C stops it)
fs  --config config.toml stats               # is it answering?
```

A first start crawls every watch path. Later starts catch up on what changed
while fsd was stopped (section 12).

## 3. Configuration

[`scripts/config.default.toml`](../../scripts/config.default.toml) lists every
field with its default and a line on what it does. `config.windows.toml`,
`config.macos.toml` and `crates/fs-daemon/config.toml` (Linux) are commented
examples for each platform.

| Section                      | Holds                                                                                           |
| ---------------------------- | ----------------------------------------------------------------------------------------------- |
| top level                    | `watch_paths`, `data_dir`, `log_dir`, `extensions_dir`                                          |
| `[[watch]]`                  | one watch path with its own mode, poll interval, content and exclusions (section 4)             |
| `[store]`                    | how often the index is saved while files change                                                 |
| `[exclusions]`               | path globs to skip, hidden files, content size cap, network content                             |
| `[code]`                     | the folders indexed for Ferry's Find in folder (section 4.1)                                    |
| `[content.extension_limits]` | which extensions get full-text indexing, and how many bytes                                     |
| `[archive_index]`            | indexing the files inside ZIPs                                                                  |
| `[api]`                      | REST, gRPC and IPC switches, ports, binds, CORS, token, IPC path                                |
| `[search]`                   | default and maximum limits, fuzzy settings, candidate caps                                      |
| `[indexer]`                  | crawl and content threads, commit interval, event batch, NTFS file table, disks crawled at once |
| `[watcher]`                  | live change backend, debounce, buffer                                                           |
| `[disks]`                    | disks added to the watch paths as they're connected                                             |
| `[file_lists]`               | Everything `.efu` lists to search                                                               |
| `[archive_service]`          | the `/archive` routes, `.zidx` / `.dzx` sidecars, scheduler                                     |
| `[macros]`                   | your own query shorthands                                                                       |
| `[extensions.<name>]`        | one per extension (section 13)                                                                  |

**Paths.** Relative paths are read from the folder fsd starts in. A service
installed with `install-service` starts in its config file's folder.

**Changing it while fsd runs.** fsd reads the file only at startup; an edit by
hand does nothing until fsd restarts or is told to apply it. Change the config
through fsd instead:

| How        | Show                    | Set a key                        | Remove a key            | Apply a hand edit       | Replace the file           |
| ---------- | ----------------------- | -------------------------------- | ----------------------- | ----------------------- | -------------------------- |
| `fs` (IPC) | `fs config [get [key]]` | `fs config set <key> <value>`    | `fs config unset <key>` | `fs config reload`      | `fs config replace <file>` |
| REST       | `GET /config[?key=]`    | `PATCH /config {"key", "value"}` | `DELETE /config?key=`   | `POST /config/reload`   | `PUT /config` (TOML body)  |
| gRPC       | `GetConfig`             | `ChangeConfig` `set`             | `ChangeConfig` `unset`  | `ChangeConfig` `reload` | `ChangeConfig` `replace`   |

- **Keys** are dotted: `search.default_limit`, `content.extension_limits."*"`. A
  value is TOML (`200`, `true`, `"text"`, `["zip"]`); other text is taken as a
  string, so `fs config set watcher.backend folders` works. `get` with a key the
  file doesn't set shows the default.
- **Checked first.** A change that doesn't parse or validate changes nothing.
  Otherwise fsd writes the file in place, keeping its comments, layout and
  permissions, and runs with the new config.
- **What applies when.** Most settings apply at once: an added watch path is
  crawled and then watched, a removed one is no longer watched. These apply when
  fsd restarts, and a change lists them under `restart` until they match what
  fsd started with again: `data_dir`, `log_dir`, `[archive_service]` and
  `[watcher]`. The API servers follow their own settings at once:
  `api.rest_enabled`, `grpc_enabled` and `ipc_enabled` turn one on or off, and a
  new port, bind, `ipc_path` or `rest_cors_origins` moves it. A port or path it
  can't listen on is listed under `problems`, and fsd runs on without that API
  until the next change. A change that turns off or moves the API it came
  through is still answered there; that API's open connections, `/events` and
  subscriptions then end. Turning every API off leaves fsd reachable only by
  restarting it.
- **Extensions.** An extension whose `[extensions.<name>]` changed is asked to
  reload (`reload` asks every one). sftpd takes new settings at restart.
- **Not through the API:** `extensions_dir`, which names the programs fsd runs,
  and `api.terminal`, which lets a browser run them. Change them in the file
  while fsd is stopped. `api.web_downloads` (section 9.3) is turned on only
  there too; it can be turned off through the API. `/fs/*` refuses to change the config file too.
- **Who may.** REST and gRPC need the token in every `api.auth_mode`, even to
  read: the config may hold passwords. A system service takes these over IPC
  only from an administrator, as with watch paths (section 4).

**Minimal config:**

```toml
watch_paths = ["C:/Projects", "D:/Data"]
data_dir    = "C:/ProgramData/fs"
log_dir     = "C:/ProgramData/fs/logs"

[exclusions]
path_patterns = ["**/.git/**", "**/node_modules/**", "**/target/**"]

[content.extension_limits]
rs  = 524288
md  = 131072
"*" = 32768
```

`path_patterns` and `exclude_hidden` (and a watch path's own `exclude`, section
4) are the only rules for what is left out: `.gitignore` and `.ignore` files are
not read. `**/target/**` leaves out what is in a `target` folder and keeps the
folder itself; `**/target` leaves out both. fsd refuses a config with a pattern
it can't read, and names the pattern.

## 4. Watch paths

Watch paths are the folders fsd indexes and keeps current. Leave them out, or
give an empty list, and fsd runs without indexing anything. You can add them
later in any of these ways:

| How         | List               | Add                                 | Remove                                       |
| ----------- | ------------------ | ----------------------------------- | -------------------------------------------- |
| Config file | edit `watch_paths` | edit, then `fs config reload`       | edit, then `fs config reload`                |
| `fs` (IPC)  | `fs watch`         | `fs watch add <dir>`                | `fs watch remove [--forget] <dir>`           |
| REST        | `GET /watch_paths` | `POST /watch_paths {"path": "..."}` | `DELETE /watch_paths?path=...[&forget=true]` |
| gRPC        | `ListWatchPaths`   | `AddWatchPath`                      | `RemoveWatchPath` (`forget`)                 |

- **Saved to the config.** A change through `fs`, REST or gRPC is also written
  to the config file, so it outlasts a restart. Only the `watch_paths` list is
  rewritten; comments and layout stay.
- **Offline paths.** A watch path that doesn't exist, such as an unplugged drive
  or an unmounted share, is `offline`. fsd still starts. The path's entries stay
  searchable, and nothing else is crawled because of it. fsd checks once a
  second; when the path is back, fsd catches up what changed from its own place
  in the change log, or crawls it alone if it can't. `validate-config` warns
  about such paths.
- **Disks as they're connected.** With `[disks] watch_new = true`, fsd adds each
  local disk to the watch paths the first time it's mounted, and crawls it: on
  macOS the volumes in `/Volumes` (not the system's, which the Finder hides,
  read-only disk images or network shares), on Linux devices mounted read-write
  under `/media`, `/run/media` and `/mnt`, on Windows fixed and removable drives
  but the system's. It looks every 3 seconds. A disk that holds a watch path or
  lies in one isn't added, but for one fsd stays out of on macOS without Full
  Disk Access (below): that goes in `[disks] allowed`, and macOS asks whether fsd
  may open it. If the answer is no, fsd doesn't ask about that disk again. Unplugged, it's an offline watch path like any other.
  `data_dir/disks_seen` lists the disks met, by where they mounted and by their
  volume's identity (the volume UUID on macOS, the filesystem UUID on Linux, the
  volume GUID on Windows), so:
  - a disk whose watch path you removed isn't added again;
  - a disk that comes back elsewhere (another drive letter, or
    `/Volumes/Photos 1` while another disk named Photos is mounted) has its
    watch path moved there: the old path's entries go and it's crawled where it
    is;
  - another disk mounted where an indexed one was isn't taken for it: that watch
    path stays offline with its entries, and the newcomer isn't indexed (the log
    says so) until you remove that watch path. Two disks can't share one watch
    path, so an indexed disk that comes back where another indexed disk was
    stays offline too, until it mounts elsewhere.

  A disk without an identity (a filesystem without a UUID) is known by where it
  mounts alone. Ferry turns it on for the fsd it installs, and Settings > Search
  has it as "Index other disks when they're connected".

- **Unplugged disks inside a watch path.** An external disk that isn't a watch
  path itself but lies in one (`/Volumes/Photos` with `/` watched) keeps its
  entries while it's unplugged, and a full crawl still removes those of other
  files that are gone. When the disk is back, fsd reads it again whole, so its
  entries are missing for as long as that takes. This covers the disks
  `watch_new` would see (not network shares or read-only disk images), once fsd
  has seen them mounted, looking every 3 seconds; `data_dir/disks_kept` lists
  them. If a disk comes back elsewhere under a watch path, its entries at the
  old place go. If another disk mounts where it was, that one's take their place.
  - `[disks] keep_unplugged = false` turns it off: a disk's entries then go when
    it's ejected or at the next full crawl. To drop those of a disk you no longer
    have, turn it off, run `fs reindex --full` and turn it on again.
  - It doesn't change disks that are watch paths themselves: those always keep
    their entries (`fs watch remove --forget` drops them).
  - On macOS without Full Disk Access, this covers only the disks fsd was let
    into (below).
  - On Windows it has no effect: a drive is never inside another watch path.

- **One disk on macOS without Full Disk Access.** fsd stays out of external disks
  inside a watch path then, as macOS would ask about each. Name the disk to let
  it in: `fs watch add /Volumes/Photos`, or Index this disk in the menu of a disk
  in Ferry's sidebar. macOS asks once whether fsd may open files on a removable
  volume. If the answer was no, turn it on in System Settings > Privacy &
  Security > Files & Folders. A disk inside a watch path goes in `[disks]
  allowed` rather than in the watch paths, and is crawled the first time it's
  mounted; `fs watch remove` takes it off again, with `--forget` its entries
  too. Any other disk becomes a watch path of its own.

- **Every disk.** `[disks] index_all = true` indexes the startup disk, and other
  disks as `watch_new` does unless the file says `watch_new = false`: on macOS `/Applications`, `/Library`, `/Users`,
  `/opt` and `/usr/local` (the system volume is sealed, `/private` is the
  system's own), on Linux the folders at the top of `/` but `proc`, `sys`,
  `dev`, `run`, `tmp`, `media`, `mnt`, `snap` and `lost+found`, on Windows the
  system drive. A disk that holds watch paths is added too, and takes them in.
  Which folders are followed live is `watcher.live_folders`' choice (below).
  Ferry turns it on for the fsd it installs.

- **The path.** To add one, it must be an existing folder. `fs watch add .`
  resolves `.` against your current folder; REST and gRPC need an absolute path.
- **fsd's own folders.** `data_dir`, `log_dir` and the archive sidecar folders
  are never indexed, even under a watch path, so watching `C:\` with data in
  `C:\ProgramData\fs` is fine.
- **Already covered.** Adding a folder that is already watched changes nothing,
  and adding one inside a watched folder is refused. Adding a parent of watch
  paths replaces them with it: REST and gRPC list them as `absorbed`.
- **Removing.** fsd stops watching the folder. Its entries stay in the index,
  unless you remove it with `forget`: then they leave the index too, with their
  full-text documents and archive sidecars. A removed folder inside another
  watch path keeps its entries, which that path still covers.
- **Who may change them.** REST and gRPC need the bearer token, whatever
  `api.auth_mode` is (section 9.1). Every local user can reach a system
  service's IPC endpoint, so it takes changes over IPC only from an
  administrator: on Windows, `fs` run from an elevated prompt; on Unix, root or
  a member of `api.admin_group`. Others can edit its config file, or use REST or
  gRPC with the token.
- **Settings per path.** A `[[watch]]` table gives one watch path settings of
  its own; its path joins `watch_paths`:

  ```toml
  [[watch]]
  path      = "//nas/media"
  mode      = "poll"            # "watch" (default) or "poll"
  poll_secs = 900               # poll: seconds between scans
  content   = false             # no full-text content under it
  exclude   = ["**/@eaDir/**"]  # globs skipped under it, on top of [exclusions]
  ```

  A polled path gets no live watcher: every `poll_secs` a timestamp scan finds
  what changed. Use it for network shares, whose change notifications are
  missing or unreliable. A scan lists every folder of the path (about 3 s for
  350k entries), so keep the interval in minutes. Removing the path removes its
  table.

  A table whose path is inside another watch path is not a watch path of its
  own: its `content` and `exclude` apply to that folder, and its `mode` is
  ignored. That is what happens to a watch path with settings when you add a
  parent of it: it keeps its settings.

  Turning content off (here, or in `[content.extension_limits]` or
  `[archive_index.inner_extension_limits]`) removes the text kept of those
  files, and turning it on reads them: at once for a change made while fsd runs,
  and at the next start for a config file edited meanwhile. An unplugged disk's
  text stays as it is until the disk is back. While fsd reads, a reindex you ask
  for is ignored, as during a crawl. Removed text leaves the files in
  `data_dir/tantivy` only as Tantivy merges them.

- **Progress.** `fs watch` lists each watch path with its state and the entries
  its crawl wrote:

  ```text
  C:\Users     ready     1,204,331 entries
  D:\Photos    crawling  48,210 entries
  ```

  The states are `pending` (added, not crawled yet), `crawling`, `ready` and
  `offline`. `GET /watch_paths` and `ListWatchPaths` return the same in `roots`,
  with the Unix times the crawl started and finished.

- **Inside the daemon.** fsd compares the watch paths with the config once a
  second. On a change it restarts the watcher and crawls only the added folders.

### 4.1 Code folders

A code folder has the three-letter pieces of its text files indexed, apart from
`content:` search, so that Ferry's Find in folder reads only the files that can
match. It must be inside a watch path, where its changes are seen.

Ferry adds and removes them too: a folder's menu, Settings > Search, or its
offer as a git project opens in the Editor. A folder outside every watch path is
made one first, after Ferry says so.

```sh
fs code                    # each folder, its state, files, size and index size
fs code add <dir>
fs code remove <dir>       # its part of the index goes; no file is touched
```

These change `[code] folders` in the config file, keeping its comments, and
apply at once. As with watch paths, a system service takes `add` and `remove`
from an administrator only. There's no REST or gRPC route.

- **What's indexed.** Regular text files of at most `max_file_bytes` (2 MB),
  hidden ones too. Left out, as Find in folder leaves them out: `.git`,
  `node_modules`, `target`, `.build`, `__pycache__`, `.venv`, what `.gitignore`,
  `.git/info/exclude`, `.ignore` and `.rgignore` name, and links. fsd's own exclusions apply too; a
  folder they keep out is named in answers, for Ferry to read itself.
- **It only narrows.** An answer lists the folder's files as they are then, by
  name and details. A file is left out only when the index holds what it has
  now, told by its size, times and (on Unix) inode, and that lacks a piece
  looked for. Anything else is named to be read: a new or changed file, one too
  big, unreadable or kept only in the cloud. A file is indexed once it has been
  unchanged for 3 seconds. A slow or stopped index costs speed, not results.
- **No answer.** The state is `reading` until the folder has been read once,
  `offline` while its disk is unplugged, `not indexed` outside every code folder
  (or, on a system service, for a folder holding another user's home),
  `too changed` with more than 20,000 files to be read, and `too large` with
  more than 500,000 files or a listing over 20 seconds. Read the folder instead.
- **On disk.** `data_dir/code`, readable by fsd's account only on Unix. Deleting
  it, or finding it damaged or from another version, has it made again.

## 5. The `fs` client

```text
fs [--config <file>] <command>       # --config defaults to ./config.toml
```

| Command                                                                      | Does                                                                                                                  |
| ---------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------- |
| `search [query] [flags]`                                                     | Search; prints one path per line                                                                                      |
| `stats`                                                                      | Files, folders, content and archive entries indexed, events applied, last crawl                                       |
| `reindex [--full]`                                                           | Crawls every watch path again                                                                                         |
| `open <path>`                                                                | Opens a file with its default app, through the daemon. For a file inside a ZIP, it extracts it to a temp folder first |
| `watch [list\|add <dir>\|remove [--forget] <dir>]`                           | Watch paths (section 4)                                                                                               |
| `code [list\|add\|remove]`                                                   | The code folders (section 4.1)                                                                                        |
| `config [get [key]\|set <key> <value>\|unset <key>\|reload\|replace <file>]` | The daemon's config (section 3)                                                                                       |
| `ext <name> <command>`                                                       | Sends a command to an extension, e.g. `fs ext sftpd status`                                                           |
| `events [--kinds root,applied]`                                              | Prints what changes in the daemon as it happens (section 9.5)                                                         |
| `tui`                                                                        | The terminal UI                                                                                                       |

**Search flags.** Each flag adds a condition to the query:

| Flag                                            | Adds                                                       |
| ----------------------------------------------- | ---------------------------------------------------------- |
| `-l, --limit <n>` (100), `--offset <n>`         | paging                                                     |
| `--json`                                        | JSON output instead of paths                               |
| `-e, --ext rs,toml`                             | `ext:`                                                     |
| `--path <folder>`                               | inside this folder (`under:`)                              |
| `--parent <dir>`                                | `parent:`                                                  |
| `--size <expr>`                                 | `size:` (`>1mb`, `<=500kb`, `large`)                       |
| `--modified <date>`, `--created <date>`         | `dm:`, `dc:`                                               |
| `--content <text>`                              | `content:`                                                 |
| `--fuzzy <text>`                                | `fuzzy:`                                                   |
| `--regex <re>`                                  | `regex:` on the full path                                  |
| `--files-only`, `--dirs-only`, `--archive-only` | `file:`, `folder:`, `archive:`                             |
| `--efu <file>`                                  | writes the results as an Everything file list (section 11) |

```sh
fs search "*.rs size:>1kb"
fs search "fuzzy:reprot dm:lastweek"
fs search --ext rs,toml --path C:/Projects --json
fs search "path:D:/Photos" --limit 1000000 --efu photos.efu
```

**TUI** (`fs tui`). Results update as you type. Its keys:

| Key               | Does                                                  |
| ----------------- | ----------------------------------------------------- |
| typing, Backspace | edit the query                                        |
| ↑ / ↓             | move through the results                              |
| Enter             | open the selected file, as `fs open` does             |
| Tab               | cycle the mode: exact, fuzzy, regex, content, archive |
| F5                | ask for a reindex                                     |
| Esc, Ctrl+C       | quit                                                  |

## 6. Searching

The syntax is voidtools Everything's, with a few additions. The complete
reference is [reference/query-language.md](reference/query-language.md).

| Write                                              | Means                                                            |
| -------------------------------------------------- | ---------------------------------------------------------------- |
| `report pdf`                                       | both terms (space is AND)                                        |
| `*.jpg\|*.png`                                     | either (`\|` is OR)                                              |
| `!node_modules`                                    | not                                                              |
| `<c:\|d:> *.mp3`                                   | grouping                                                         |
| `"program files"`                                  | a phrase with a space in it                                      |
| `*.log`, `src/*.rs`                                | wildcards; a term with `/` or `\` matches the full path          |
| `ext:jpg;png`                                      | extensions                                                       |
| `size:>10mb`, `size:1kb..500kb`, `size:large`      | sizes                                                            |
| `dm:today`, `dm:2024`, `dc:>=lastweek`             | dates modified and created (local time)                          |
| `parent:C:\Windows`                                | directly in that folder, not in its subfolders                   |
| `under:~/src`                                      | in that folder or any folder below it                            |
| `parent:~/Documents`, `%APPDATA%\Code\*.json`      | home folder and environment variables in paths (`fs`, Ferry)     |
| `path:src`, `case:Foo`, `wfn:`, `ww:`              | modifiers                                                        |
| `file:`, `folder:`                                 | files only, folders only                                         |
| `audio:`, `video:`, `pic:`, `doc:`, `zip:`, `exe:` | type macros                                                      |
| `source:`, `font:`                                 | type macros (addition)                                           |
| `dupe:`, `dupe:size`, `sizedupe: *.mp4`            | duplicates                                                       |
| `sort:size-desc`, `count:20`                       | result order and count                                           |
| `content:"fix this"`                               | full text, for extensions listed in `[content.extension_limits]` |
| `fuzzy:reprot`                                     | typo-tolerant name match (addition)                              |
| `archive:*.rs`, `noarchive:`                       | only files inside ZIPs, or only real files (addition)            |
| `archiveof:D:/a.zip`                               | every indexed entry of one archive (addition)                    |
| `work: readme`                                     | your own macro from `[macros]`                                   |

`content:`, `fuzzy:` and `dupe:` decide how the whole query runs, so they cannot
appear inside `|` or after `!`.

`content:` goes through the matching files best first until it has the page asked
for, checking the rest of the query on each, and looks at no more than
`search.max_filter_candidates` of them (200,000; 0: no limit). Where that limit
ends the search, matches further down are left out: IPC says so (`capped`, which
`fs` prints); REST and gRPC have no field for it.

## 7. `fsd` commands

```text
fsd [--config <file>] <command>      # --config defaults to ./config.toml
```

| Command                                 | Does                                                                                                                                                                                |
| --------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `daemon [--service]`                    | Runs the daemon in the foreground. The service manager passes `--service` for a system service                                                                                      |
| `stop [--wait <secs>]`                  | Stops the daemon that uses this config's data folder, cleanly: it saves its index first. Exit code 3 when none is running                                                           |
| `export-index <file>`                   | Copies the index to a file, to keep or use elsewhere. A running fsd saves it first.                                                                                                 |
| `import-index <file>`                   | Replaces the index with one `export-index` wrote; fsd must be stopped. The old one is kept as `index.fsid.before-import`                                                            |
| `validate-config`                       | Checks the config, including each extension's section, and prints every problem                                                                                                     |
| `generate-token`                        | Prints a new bearer token, and the digest to put in `api.auth_token_hash`                                                                                                           |
| `generate-cert [--name N]... [--dir D]` | Writes a self-signed `cert.pem` and `key.pem` (beside the config unless `--dir`) for `--name`s (default `localhost`), and prints the config lines and the fingerprint (section 9.1) |
| `install-service [--user\|--system]`    | Registers fsd with the service manager and starts it (section 8)                                                                                                                    |
| `uninstall-service [--user\|--system]`  | Stops and removes it                                                                                                                                                                |
| `zidx build <zip> [-o <out>]`           | Builds a `.zidx` index for a ZIP (section 10)                                                                                                                                       |
| `zidx ls <zidx> [path] [-d <depth>]`    | Lists a `.zidx` as a tree                                                                                                                                                           |
| `zidx stat <zidx> <path>`               | Shows one entry's metadata                                                                                                                                                          |

fsd logs JSON lines to `log_dir`, one file per day.

## 8. Running as a service

```sh
# Windows (administrator): the service FsDaemon, shown as Ferry Service, as LocalSystem, from boot
fsd --config C:/ProgramData/fs/config.toml install-service

# Linux: a systemd user unit, or a system unit from boot
fsd --config ~/.config/fs/config.toml install-service
sudo fsd --config /etc/fs/config.toml install-service --system

# macOS: a LaunchAgent, or a LaunchDaemon from boot
fsd --config ~/.config/fs/config.toml install-service
sudo fsd --config /etc/fs/config.toml install-service --system

fsd uninstall-service              # --system for a system service
```

The config is validated before the service is registered.

On Linux and macOS the service is called `fs.daemon` (`fs.daemon.service`,
`fs.daemon.plist`). Installing replaces one under an earlier name: `fsd` or
`fs.fsd` always, and `fs` or `com.fs.daemon`, which `ferry.sh install fs` made,
when it has the same config. Until then the other commands act on the old one.

**System and user services.** A system service (every Windows service, and
`--system` elsewhere) serves all local users. Any of them can search its index
over IPC, so watch only folders they may all see. It refuses requests that would
act with its own rights: `fs open`, and extension commands and watch-path
changes unless they come from an administrator (section 4). A user service
serves only its user.

On macOS, read the notes at the top of `config.macos.toml` (Full Disk Access)
first. `fs info` says whether the running fsd has it, and which folders it leaves
out without it; the IPC `Info` answer has both (`full_disk_access`, `kept_out`).
fsd never opens those folders (a disk you add yourself is the exception,
section 4), so macOS shows no prompt for them; what was
indexed there before stays. Started with access, it crawls the watch paths it had
left something out of.

Stopping the service is a clean stop: fsd applies pending changes, commits the
full-text index and saves `index.fsid`. A background fsd from `start.ps1` /
`start.sh` can only be killed, so it relies on the periodic snapshot instead
(`store.snapshot_interval_secs`).

## 9. APIs

Three APIs serve the same index:

| API  | Default address                         | Turned on by       |
| ---- | --------------------------------------- | ------------------ |
| IPC  | `\\.\pipe\fs` (Windows), `/tmp/fs.sock` | `api.ipc_enabled`  |
| REST | `127.0.0.1:7700`                        | `api.rest_enabled` |
| gRPC | `127.0.0.1:7701`                        | `api.grpc_enabled` |

Each also needs fsd built with its cargo feature (`ipc`, `http`, `grpc`; all on
by default). A build without one logs that at startup. Each can be turned on and
off while fsd runs (`fs config set api.grpc_enabled false`).

### 9.1 Tokens

```sh
fsd generate-token     # prints the token, and the digest for api.auth_token_hash
```

Send it as `Authorization: Bearer <token>` (gRPC: `authorization` metadata).

| `api.auth_mode`   | Needs the token                                                                                                           |
| ----------------- | ------------------------------------------------------------------------------------------------------------------------- |
| `"all"` (default) | Every REST route but `/health` and the pages, and every gRPC call                                                         |
| `"writes"`        | REST routes that change files (`/fs/write`, `copy`, `move`, `delete`, `mkdir`), and watch-path changes over REST and gRPC |

Without `api.auth_token_hash` (and without `api.os_login`, below), the routes
that need a token are refused (401 or 403, gRPC `UNAUTHENTICATED` or
`PERMISSION_DENIED`). Under `"all"` that is everything but `/health`: fsd
starts, says so in its log, and answers over IPC alone until one is set. Set
`auth_mode = "writes"` to let anyone who reaches the port search and read, as
fsd did before.

A wrong token is refused (401) even on a route that needs none.

Use `"all"` whenever REST or gRPC is bound to anything but loopback. IPC uses no
token; the socket or pipe is open only to its user (or to all users for a system
service).

#### Signing in with the computer's accounts

```toml
[api]
auth_mode = "all"
os_login  = true
# pam_service = "login"    # Linux and macOS: the PAM service in /etc/pam.d
# admin_group = "fsadmin"  # Unix: members may do what the token may
```

Clients then may also send a user name and password of this computer, as HTTP
Basic (`curl -u ann localhost:7700/search?q=x`; gRPC:
`authorization: Basic <base64 of user:password>` metadata). PAM checks them on
Linux and macOS, Windows itself on Windows (`DOMAIN\user`, `user@domain` or a
local `user`). The bearer token keeps working alongside.

- **Only from this computer, unless fsd uses TLS** (below). Without it, a
  password from any other address is refused (403) rather than read off the
  network.
- **Who may do what.** An administrator (root or a member of `api.admin_group`
  on Unix, a member of Administrators on Windows) or the account fsd runs as may
  do what the token may. Any other user may only search, read `/stats`,
  `/metrics` and `/watch_paths`, and follow `/events` (gRPC: `Search`,
  `SearchStream`, `GetStats`, `ListWatchPaths`, `Subscribe`); the rest is
  refused (403, `PERMISSION_DENIED`). Their searches and notices leave out other
  users' home folders, as IPC does for a system service (section 8).
- **Checking takes time.** PAM waits after a wrong password, and fsd checks at
  most 8 passwords at once (503, `UNAVAILABLE` beyond that). A right one is
  remembered for 5 minutes, so a changed password or a removed administrator
  right counts after that.
- **Linux:** PAM's `pam_unix` reads `/etc/shadow`, so fsd must run as root (a
  system service) to check other users' passwords. `login` may hold rules that
  need a terminal; if sign-ins fail, make an `/etc/pam.d/fsd` with only the
  `auth` and `account` lines you want and set `pam_service = "fsd"`.

#### A user of fsd's own

```toml
[api]
http_user          = "ferry"
http_password_hash = "$argon2id$v=19$m=19456,t=2,p=1$…"
```

A user name and password that only fsd knows, for a client that can't keep a
token: HTTP Basic (`curl -u ferry …`), gRPC's `authorization: Basic …` metadata,
or the web page's sign-in. It may do what the token may, and is taken from any
address as the token is, so use TLS (below) off a trusted network. The file
keeps the password's argon2 hash only; Ferry writes it from Settings > Search.
The two keys go together.

#### Downloads

```toml
[api]
downloads = false
```

REST and gRPC then search, list folders, describe files (`HEAD /fs/read`) and
show thumbnails, but refuse their contents: `GET /fs/read` of a file (403) and
`ReadFile` (`PERMISSION_DENIED`). The web page's previews read files the same
way, so they stop too. On by default.

#### TLS

```sh
fsd generate-cert --name nas.local --name 192.168.1.20   # cert.pem and key.pem beside the config
```

```toml
[api]
tls_cert = "/etc/fsd/cert.pem"
tls_key  = "/etc/fsd/key.pem"
```

With both set, REST answers over https only and gRPC over TLS only, on the same
ports; one without the other is a config error. A certificate of your own (PEM,
any CA) works the same. `generate-cert` never writes over a file, and prints the
certificate's SHA-256 fingerprint: a client that doesn't know the certificate's
signer (Ferry's "Trust this server's certificate") should show the same one.
Tokens and passwords then cross the network encrypted, and `api.os_login` takes
passwords from other computers. fsd warns at start when REST or gRPC is
reachable from the network without TLS.

### 9.2 REST

| Method and path                                           | Does                                                                                                                                                                                                                                                                                                                                                                                                                          |
| --------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `GET /search?q=&limit=&offset=`                           | Search: `{result: [...], total, took_ms, mode}`                                                                                                                                                                                                                                                                                                                                                                               |
| `GET /stats`                                              | Index statistics                                                                                                                                                                                                                                                                                                                                                                                                              |
| `POST /reindex` `{"full": bool}`                          | Asks for a crawl                                                                                                                                                                                                                                                                                                                                                                                                              |
| `GET /file?path=`                                         | One indexed entry's metadata                                                                                                                                                                                                                                                                                                                                                                                                  |
| `POST /open` `{"path": "..."}`                            | Opens a file on the daemon's machine; for a file inside a ZIP, extracts it first                                                                                                                                                                                                                                                                                                                                              |
| `GET /watch_paths`                                        | Watch paths, each with its crawl state and entry count                                                                                                                                                                                                                                                                                                                                                                        |
| `POST /watch_paths` `{"path": "..."}`                     | Adds a watch path (token)                                                                                                                                                                                                                                                                                                                                                                                                     |
| `DELETE /watch_paths?path=[&forget=true]`                 | Removes one (token); `forget` drops its entries too                                                                                                                                                                                                                                                                                                                                                                           |
| `GET /config[?key=]`                                      | The config file, or a key's value: `{text, from_file}` (token)                                                                                                                                                                                                                                                                                                                                                                |
| `PATCH /config` `{"key", "value"}`, `DELETE /config?key=` | Sets or removes a key (token)                                                                                                                                                                                                                                                                                                                                                                                                 |
| `PUT /config`, `POST /config/reload`                      | Replaces the file with the body, or applies it after a hand edit (token)                                                                                                                                                                                                                                                                                                                                                      |
| `GET /metrics`                                            | Archive scheduler metrics, Prometheus text                                                                                                                                                                                                                                                                                                                                                                                    |
| `GET /events?kinds=`                                      | What changes, as server-sent events (section 9.5)                                                                                                                                                                                                                                                                                                                                                                             |
| `POST /terminal` `{"rows", "cols", "dir"?}`               | A ticket for a shell, where `api.terminal` is on (token): `{ticket}`, good once, for 30 s                                                                                                                                                                                                                                                                                                                                     |
| `GET /terminal/ws?ticket=`                                | The shell, over a WebSocket: binary messages are what it prints and what is typed; `{"rows", "cols"}` as text resizes it, and it says `{"exit": code}` when it ends                                                                                                                                                                                                                                                           |
| `GET /health`                                             | `{"status": "ok", "sign_in": {…}}`, never needs a token. `sign_in` says how a client signs in                                                                                                                                                                                                                                                                                                                                 |
| `HEAD`, `GET /fs/read?path=`                              | A file's metadata, or its bytes. `Range:` gets 206 Partial Content; several ranges (up to 64, not overlapping) come as one `multipart/byteranges` answer. `If-Match:` with the `ETag` of an earlier answer gets 412 once the file has changed                                                                                                                                                                                 |
| `GET /fs/zip?path=`                                       | Any zip file's directory as JSON: `entries`, folders left out, each with `index`, `filename`, `compression` (its name), `method` (0 stored, 8 deflated, else null), `encrypted`, `compressedSize`, `uncompressedSize`, `offset` (its local header) and `crc`. fsd unpacks nothing: fetch an entry with `/fs/read` and unpack it. Its `ETag` is `/fs/read`'s, so a range asked `If-Match` it gets 412 once the zip has changed |
| `GET /fs/drives`                                          | Windows' drives (none elsewhere)                                                                                                                                                                                                                                                                                                                                                                                              |
| `GET /fs/volumes`                                         | The disks holding `/` and the watch paths (Windows' drives), each with `path` (its highest folder above them: `/`, `/Users`, `C:\`), `name`, `total_bytes` and `free_bytes`                                                                                                                                                                                                                                                   |
| `PUT /fs/write?path=`                                     | Writes the request body to a new file (token); `&replace=true` writes over one that's there                                                                                                                                                                                                                                                                                                                                   |
| `POST /fs/copy`, `POST /fs/move` `{"from", "to"}`         | Copies or moves a file or folder (token); `?replace=true` replaces what's at `to`                                                                                                                                                                                                                                                                                                                                             |
| `DELETE /fs/delete?path=`                                 | Deletes a file or folder (token); `&trash=true` moves it to the Trash of fsd's account instead, refused where there's none                                                                                                                                                                                                                                                                                                    |
| `POST /fs/restore?path=`                                  | Puts back the item last moved to the Trash from `path` (token). On macOS only items this fsd moved since it started; refused if something is at `path` now                                                                                                                                                                                                                                                                    |
| `POST /fs/mkdir?path=`                                    | Creates a folder with its parents (token)                                                                                                                                                                                                                                                                                                                                                                                     |
| `/archive/...`                                            | The archive service, when enabled (section 10)                                                                                                                                                                                                                                                                                                                                                                                |

**Rules for `/fs/*` and progress.**

- `/fs/*` paths must be absolute; `..` is refused. `/fs/read` takes a Windows
  drive without its slash (`G:`) as its root.
- Write, copy and move refuse a `to` that's taken with 409 Conflict before they
  start, unless `replace=true` is given: a client asks its user first. A move
  checks in the rename itself on Linux, macOS and Windows, so a file that
  arrives meanwhile isn't replaced either; a copy checks only before it starts.
  A rename that changes only the case of a name is no conflict.
- Copy, move and delete take `?stream=true` and then report progress as
  server-sent events:
  `{processed, total, current, done, error?, bytes_done, bytes_total}`.
  `processed` counts files; a file of 4 MB or more reports its bytes as it
  copies, about four times a second.

**Browsers.** A browser may read responses only from origins listed in
`api.rest_cors_origins`, which is empty by default. Don't use `["*"]`: in
`"writes"` mode, `/fs/read` and `/fs/zip` need no token.

**fsd's page.** Open `http://localhost:7700/` in a browser for a file browser on
fsd: search with the query language above, folders to open, previews of
pictures, video, sound, PDFs, text and zips, and bookmarks. Its filter button
narrows by kind, size and date at once, with or without words typed. With the
token (Settings in the page, kept in that browser) it also makes folders,
renames, copies and moves (to a folder picked by browsing, with progress), moves
to the Trash (with undo) or deletes for good, and uploads (drop files on a
folder's list). Settings shows the index's counts and can update it. It finds by
itself whether it talks to fsd or to voidtools Everything's HTTP server, whose
pages it came from. Its source is `web/` in the repo; `npm run build` there
writes `crates/fs-daemon/web/index.html`, and `npm run wasm` the `logic.wasm` it
fetches (fsd's `/logic.wasm`), which fsd builds in. Reading and searching need a
sign-in too unless `auth_mode` is `"writes"`.

**A terminal in the page.** Off by default. To turn it on, stop fsd, set it in
the config file and start fsd again:

```toml
[api]
terminal = true
```

The page's terminal button, or
Ctrl+`, then opens a shell in the folder shown: Windows PowerShell on Windows, `$SHELL`(else`/bin/sh`)
elsewhere. Hiding the panel keeps the shell; closing it, or the page, ends it.
At most 16 are open at once.

- **It runs as fsd's own account.** For a system service that is root or SYSTEM:
  whoever signs in with the token, or as an administrator, can then do anything
  on that computer. Turn it on only for an fsd whose token you guard as you
  would that account's password.
- **fsd has no TLS.** What is typed and printed crosses the network unencrypted.
  From another computer, go through an SSH tunnel or a TLS proxy (one that
  passes WebSockets on).
- A new token ends the shells opened on the old one, within about 10 s. Signing
  out in the page ends that page's shell.
- fsd's log says when a terminal opens and closes and for whom, not what is
  typed.

**Your own pages.** `api.web_dir` names a folder (an absolute path) that REST
serves at every path no API route takes: `index.html` at `/`, and the rest by
their paths in the folder, so `/js/app.js` is `<web_dir>/js/app.js`. A page
served this way has fsd's own origin, so its calls to the API need no CORS
setting.

- The pages need no token in any `auth_mode`: a browser loads a page before it
  can send one. The API calls a page makes need the token as anyone's do. Put
  nothing in the folder you wouldn't show everyone who can reach the port.
- `..` can't leave the folder, but links inside it are followed.
- A change of folder (`fs config set api.web_dir …`, or the file and a reload)
  applies at once. While the folder is missing, its paths answer 404.
- Set, it takes `/` from fsd's own page. To serve fsd's page from the folder,
  copy both `index.html` and `logic.wasm` there.
- Ferry sets it in Settings > Search > Web pages.

```toml
[api]
web_dir = "/opt/fsd/web"   # Windows: 'C:\fsd\web'
```

```sh
curl "localhost:7700/search?q=*.rs%20dm:today&limit=20"
curl -X POST -H "Authorization: Bearer $TOKEN" -H "Content-Type: application/json" \
     -d '{"path": "D:/Data"}' localhost:7700/watch_paths
```

### 9.3 gRPC

The service is `fs.FileSearch` in
[`crates/fs-protocol/proto/fs.proto`](../../crates/fs-protocol/proto/fs.proto),
with reflection, so `grpcurl` needs no proto file. fsd serves it and Ferry calls
it; each builds it from that file.

| Call                                                       | Does                                                                                       |
| ---------------------------------------------------------- | ------------------------------------------------------------------------------------------ |
| `Search`, `SearchStream`                                   | Search, as one response or a stream of results                                             |
| `GetStats`                                                 | Index statistics                                                                           |
| `Reindex`                                                  | Asks for a crawl                                                                           |
| `ListWatchPaths`, `AddWatchPath`, `RemoveWatchPath`        | Watch paths; add and remove need the token                                                 |
| `Subscribe`                                                | What changes, as a stream (section 9.5)                                                    |
| `GetConfig`, `ChangeConfig`                                | The config (section 3); both need the token                                                |
| `ListDrives`, `ListVolumes`, `ListDir`, `Stat`, `ReadFile` | Files, as `/fs/read`, `/fs/drives` and `/fs/volumes` read them; `ReadFile` streams a range |
| `WriteFile`, `MakeDir`, `MovePath`, `DeletePath`           | Changes, as `/fs/*`'s; they need the token                                                 |
| `Thumbnail`                                                | A picture made small and turned upright, as `/fs/thumb` makes it                           |
| `PictureHashes`                                            | Find similar pictures' hashes of up to 1024 pictures, streamed as each is made             |
| `StartDownload`, `WatchDownloads`, `CancelDownload`        | Files this computer downloads from web addresses itself (below); they need the token       |

The file calls check paths as `/fs/*` does: absolute, without `..`, never the
config file or the extensions folder (`PERMISSION_DENIED`). A limited user
(section 9.1) may not read files. `WriteFile` is a stream: the first message
names the file (and `replace`), every one may carry data; the file appears whole
when the stream ends, or not at all. A file or folder already at the destination
is `ALREADY_EXISTS` unless `replace` is set; a missing one `NOT_FOUND`.

`Thumbnail` and `PictureHashes` read files, so they need what `ReadFile` needs,
`api.downloads` included, and decode a few pictures at a time. `PictureHashes`
decodes a picture only when a client asks, never while indexing, and keeps what
it made in `data_dir/picture_hashes.sqlite`, used again while the file's size
and modified time (to the nanosecond) are the same; a picture modified in the
2 seconds before it was looked at isn't kept, as it may change again unseen.
Rows of files deleted or changed in watched folders are removed about 30 seconds
after fsd sees the change; on Linux and macOS a renamed picture keeps its hash,
found by its inode, size and modified time. Every row is looked at once a week,
for changes made where fsd doesn't watch. It's a cache, safe to delete while
fsd is stopped. `keep_picture_hashes = false` under `[api]` turns it off: each
picture is decoded every time it's asked for, and the file is left as it is.

**Downloads from web addresses.** With `web_downloads = true` under `[api]`, a
client that may change files can have this computer download a file into one of
its folders. It's off by default, and turned on only in the config file while
fsd is stopped, because it has fsd open addresses someone else names from inside
its own network. What keeps that in bounds:

- Only `http` and `https`, and only public addresses. This computer's own, the
  local network's and other reserved ones are refused, all with the same message,
  after each redirect too (5 at most, never from https to http). The connection
  is made to the addresses that were checked. Proxy settings are ignored. Over
  IPv6, other computers of the same provider or network with public addresses
  can't be told from the rest of the internet, so a firewall has to protect
  those.
- At most `web_download_max_gb` (50) a file. A download stops when less than 1 GB
  or 5% of the disk, whichever is more, would stay free.
- It never replaces a file: a name that's taken gets a number, `file (2).zip`.
  The file appears whole when it's done, or not at all, and is marked as
  downloaded on macOS and Windows. It belongs to the account fsd runs as.
- 3 at a time, with 100 waiting. fsd's log has the host and path of each address,
  never its query. Plain http can be changed on the way: give `sha256` to have
  the file checked.

A download goes on without the client that asked for it. `WatchDownloads` sends
them all as they are, then as they change; an account sees and stops only its
own, the token all of them. A restart of fsd ends the downloads going on and
deletes what came of them. `GetStats` says whether this client may use them
(`web_downloads`). In Ferry, it's "Download from a web address…" in the menu of a
folder on that computer.

Ferry reaches another computer's fsd this way when its connection (Settings >
Connections, type Ferry) has "Through its gRPC API" ticked: its files are
listed, read and changed there, Ferry keeping a backup on this computer of what
it changes or deletes. Without the tick, Ferry uses the REST API and only reads.
An address starting with `https://` connects with TLS; a self-signed certificate
is taken once "Trust this server's certificate" is ticked, and remembered by its
fingerprint.

```sh
grpcurl -plaintext 127.0.0.1:7701 list
grpcurl -plaintext -d '{"query": "*.rs", "limit": 50}' 127.0.0.1:7701 fs.FileSearch/Search
grpcurl -plaintext -H "authorization: Bearer $TOKEN" -d '{"path": "D:/Data"}' \
        127.0.0.1:7701 fs.FileSearch/AddWatchPath
# With TLS: -cacert instead of -plaintext (or -insecure)
grpcurl -cacert cert.pem -H "authorization: Bearer $TOKEN" -d '{"path": "/home/me"}' \
        nas.local:7701 fs.FileSearch/ListDir
```

### 9.4 IPC

`fs` and the TUI use IPC, and so can your own programs, through the
`fs-protocol` crate (section 14).

**Framing.** Each message is a little-endian `u32` length followed by a
postcard-encoded envelope: magic `ZFS1`, a protocol version and a request id.
fsd refuses any other protocol version, so a client and fsd must be built from
matching sources.

**Requests:** `Search`, `Stats`, `Reindex`, `Open`, `Extension`, `Roots`,
`WatchAdd`, `WatchRemove`, `Subscribe`, `ConfigGet`, `ConfigChange`,
`CheckFolder`, `CodeFiles`, `CodeFilesMore`, `CodeFolders`, `CodeAdd` and
`CodeRemove`. `CheckFolder {path}` compares that one folder (not the ones in it)
with the index and has what differs indexed at once; it's answered with
`FolderChecked {differences}`. Ferry asks for each folder it opens. A config
change is answered with `ConfigApplied {restart, reloaded, problems}`. Errors
come back as `Error {code, message}`.

`CodeFiles {folder, all_of, any_of, hidden}` asks the code index (section 4.1)
for the files that have every piece of `all_of` and, when `any_of` has lists,
every piece of one of them: `(foo|bar)baz` is `all_of: ["baz"]`,
`any_of: [["foo"], ["bar"]]`. Pieces are three characters, folded as
`fs_protocol::code::pieces` gives them. It's answered with `CodeFiles`: a page of
`files`, `unread` (read them whatever they hold) and `unread_folders` (walk
them), with `next` when there's more, fetched with `CodeFilesMore {from}` on the
same connection. `IpcClient::code_files` does both.

### 9.5 Change notifications

Instead of polling `/stats` or the watch paths, a client can subscribe: IPC
`Subscribe { kinds }` (then `IpcClient::next_notice`), REST `GET /events`
(server-sent events) or gRPC `Subscribe`. `fs events` prints them.

| Kind          | Sent when                          | Carries                                     |
| ------------- | ---------------------------------- | ------------------------------------------- |
| `watch_paths` | the watch paths change             | the new list                                |
| `root`        | a watch path's crawl moves on      | path, state, entries                        |
| `applied`     | a batch of file changes is applied | how many, and up to 32 folders they were in |
| `lagged`      | the subscriber fell behind         | how many notices it missed: refresh         |

`kinds` picks some (`?kinds=root,applied`); `lagged` always comes. Sending never
waits for a slow subscriber: one that falls more than 256 notices behind loses
the oldest and gets `lagged`.

## 10. Files inside ZIPs, and the archive service

**Inner files.** With `[archive_index] enabled = true` (the default), the files
inside each ZIP are indexed as virtual paths: `D:/a.zip!/docs/readme.md`.

- `archive:` and `noarchive:` scope a search to inner files or to real ones.
- `archiveof:D:/a.zip` lists one archive's entries.
- `fs open` and `POST /open` extract an inner file to a temp folder before
  opening it.
- `max_entries_per_archive` caps how many entries of one archive are listed.
- `max_nesting_depth` (at most 2) indexes ZIPs inside ZIPs.
- `passwords` are tried on encrypted entries (ZipCrypto or WinZip's AES), to
  index their text. Opening an inner file doesn't use them: a locked one can't
  be opened from fsd.
- `[archive_index.inner_extension_limits]` turns on full-text indexing for inner
  files, as `[content.extension_limits]` does for real ones.

**Archive service.** `[archive_service] enabled = true` adds the `/archive` REST
routes. They let a client browse and stream a ZIP's contents without extracting
it:

| Route                                       | Does                                                                                                |
| ------------------------------------------- | --------------------------------------------------------------------------------------------------- |
| `GET /archive`                              | The registered archives and their ids                                                               |
| `GET /archive/:id/index`                    | The raw `.zidx` index                                                                               |
| `GET /archive/:id/dir?node=`                | One folder's listing                                                                                |
| `GET /archive/:id/file?node=`               | An entry's bytes; `Range:` gets 206 for stored entries, and for deflated ones with a `.dzx` sidecar |
| `GET /archive/:id/search?q=&limit=&offset=` | Search within one archive                                                                           |

**The sidecar files:**

- `.zidx` is a compact binary index of an archive's tree, kept in `zidx_dir`.
- `.dzx` holds random-access points into a large deflated entry, so a range
  request need not inflate from the start. It is built for entries of at least
  `dzx_min_entry_bytes`, and kept in `dzx_dir`.

`fsd zidx build|ls|stat` makes and inspects `.zidx` files by hand.
`[archive_service.scheduler]` limits concurrent inflates per archive and,
optionally, rate-limits clients and queues them fairly.

## 11. Everything file lists

An `.efu` file is the CSV file list voidtools Everything exports. List them and
their entries are searchable next to crawled files:

```toml
[file_lists]
paths     = ["D:/catalogues/backup-disk.efu", "D:/catalogues/laptop.efu"]
poll_secs = 30
```

**When a list changes.**

- A list is read again when its size or modification time changes, or the
  exclusions do. Rows it no longer has are removed.
- A list taken out of the config takes its entries with it.
- A list that can't be read, for example on a drive that isn't mounted, keeps
  its entries.

**What its entries are.**

- Rows under a watch path are left out, since the crawl knows those files.
- Rows the `[exclusions]` patterns (or `exclude_hidden`) match are left out, as
  in a crawl. A list made on Windows matches the same patterns on macOS and
  Linux: `**/node_modules/**` leaves out `D:\p\node_modules\x.js` there too.
- Listed files aren't on this machine. Opening them fails like any missing file,
  and they have no content index.

`fs search <query> --limit <n> --efu out.efu` writes one. Everything can open it
(File > Open File List) or include it in its own index.

## 12. The index: restarts and catch-up

**The index** is kept in memory and saved as `data_dir/index.fsid` (~19 B per
entry), every `store.snapshot_interval_secs` after many changes, hourly after a
few, and on a clean stop. Full text is in a Tantivy index under `data_dir`.
Measured numbers are in [BENCHMARKS.md](BENCHMARKS.md).

**Restarts.** fsd stores a position in the OS change log and replays it on the
next start:

- the USN journal on Windows (administrator rights);
- FSEvents history on macOS;
- a timestamp scan on Linux, and on Windows without the journal.

Each watch path keeps its own place in the log. Only the paths that need it are
crawled: paths added while fsd was stopped, paths on a different volume than
before, and paths whose history can't be trusted. A first start crawls
everything.

**Live changes** (`[watcher]`). fsd follows each disk through its own change
log where it can, which sees every change on the disk for one reader whatever
it holds: the NTFS USN journal on Windows (administrator rights), FSEvents on
macOS, fanotify on Linux (5.9 or later, CAP_SYS_ADMIN and CAP_DAC_READ_SEARCH).
Other disks (network shares, FAT and exFAT, or no rights) are followed folder
by folder: ReadDirectoryChangesW on Windows, inotify on Linux, one watch per
folder. `backend = "folders"` follows every disk that way; `"native"` is the
default (`"usn"`, `"auto"` and `"notify"`, from older versions, mean it).
Whenever a backend loses changes, a timestamp scan finds them.

On macOS, a burst of changes (a build, a big unpack) can make FSEvents drop events,
and fsd then has to look for them, sometimes over the whole watch path. A
folder left out by its full path, as `/private/var/folders/**`, can't cause that:
fsd follows the folders around it instead. A pattern such as `**/target/**` leaves
the files out of the index, but a burst there still counts. Changes to files
directly in a folder above such a left-out one show within about a second,
and after a heavy burst macOS can deliver the last changes many seconds late.

| Key            | Default | Meaning                                                                                                                                                                                                                  |
| -------------- | ------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `live_folders` | `[]`    | Folders followed as they change on a disk without a change log; the rest of its watch paths is checked every `scan_secs`. Empty: all of them are followed live                                                              |
| `scan_secs`    | `900`   | How often, in seconds, the watch paths not followed live are checked for changes (at least 60)                                                                                                                           |
| `elevate`      | `false` | Started by hand rather than as a service, ask for the rights a change log needs: a UAC prompt on Windows (fsd starts again as administrator), on Linux pkexec giving the fsd program fanotify's two capabilities (`setcap`); a new build asks again |
| `debounce_ms`  | `200`   | How long a path's changes gather before they're applied                                                                                                                                                                  |

**Large drives.** On Windows, `indexer.use_mft = "auto"` crawls a whole-drive
root from the NTFS file table, given administrator rights: 33 s against 650 s
for all of `C:\` (1.43M entries). With roots on several physical disks,
`indexer.disks_at_once = true` (the default) crawls each disk on its own thread,
one disk's roots in turn, so a crawl takes about as long as its slowest disk
rather than all of them together. Which disk a root is on is known only on
Windows; elsewhere every root is crawled in turn.

`fs reindex` crawls every watch path again.

**Tuning.**

- Linux, without fanotify: the default inotify limit (8192 watches) is too low
  for large trees; `watcher.live_folders` keeps the watches to those folders, or
  `sudo sysctl -w fs.inotify.max_user_watches=524288` (add it to
  `/etc/sysctl.conf` to keep it).
- `indexer.crawl_threads` (default: the cores, at most 12) sets how many threads
  walk a crawl.
- `indexer.commit_interval_secs` (default 5): lower makes content search see
  changes sooner, at the cost of more disk writes.
- `search.max_fuzzy_candidates` caps how many entries `fuzzy:` scores; lower it
  if fuzzy searches are slow.
- `regex:`, `startwith:`, `endwith:`, `ww:`, and `|` or `!` over them are
  checked on every entry as the store reads it. For `child:` they are checked
  after entries are fetched, in growing batches until a page is full, up to
  `search.max_filter_candidates`. Lower it if such searches are slow; results
  may then be short when matches are rare.

## 13. Extensions

### 13.1 Loading

Set `extensions_dir` to a folder with one subfolder per extension. Each
subfolder holds an `extension.toml` and its executable:

```text
extensions/sftpd/extension.toml
extensions/sftpd/fs-ext-sftpd
```

```toml
name       = "sftpd"         # the folder's name
version    = "0.1.0"
protocol   = 1
executable = "fs-ext-sftpd"
```

From a clone, `scripts/ferry.sh build ext [NAME...]` (`scripts\ferry.ps1` on
Windows) builds the extensions and copies them like this into the installed fs's
`extensions` folder, or another with `--to DIR`, and prints the `extensions_dir`
line for the config.

**Lifecycle.**

- fsd starts each extension when it starts, restarts it if it crashes, and stops
  it on shutdown.
- An extension reads its own `[extensions.<name>]` section of the daemon's
  config.
- `fsd validate-config` checks those sections too.
- `fs ext <name> <command>` sends it a command.
- The executables also run alone: `fs-ext-sftpd --config <file> validate` checks
  the config without fsd.

**Extensions run with the daemon's rights.**

- On Unix, fsd refuses an extensions folder that anyone but root or its own user
  can write to, and refuses symlinks.
- On Windows the folder must be inside Program Files.
- The REST file API can't change the folder or the config file.

### 13.2 sftpd

sftpd serves one folder over SFTP.

```toml
[extensions.sftpd]
listen   = "127.0.0.1:2222"
root     = "/srv/fs/incoming"
host_key = "/var/lib/fs/sftpd/ssh_host_ed25519_key"   # generated if missing
# read_only = true

[[extensions.sftpd.users]]
name            = "uploader"
authorized_keys = "/etc/fs/sftpd/uploader.authorized_keys"
```

- **Login.** Public keys only, read from OpenSSH `authorized_keys` files. Key
  options such as `from=` are ignored, and logged.
- **The root.** Clients see `root` as `/`. `..` stops there, and paths that
  resolve through a symlink to outside it are refused.
- **No shell.** The exec channel answers only `sha256sum` and `rm -f` inside the
  root, so a client can check and clean up its uploads.
- **Renames.** An SFTP rename doesn't replace an existing file.

```sh
fs ext sftpd status     # listen address, root, users, host key fingerprint
```

A client should pin its host key, using the fingerprint `status` prints.

## 14. Library crates

**`fs-protocol`** is for Rust programs that talk to a running fsd:

```rust
use fs_protocol::ipc_client::IpcClient;
use fs_protocol::ipc_protocol::{IpcRequest, IpcResponse};

let mut client = IpcClient::connect(&fs_protocol::default_ipc_path()).await?;
if let IpcResponse::Search(r) = client
    .request(IpcRequest::Search { query: "*.rs".into(), limit: 20, offset: 0 })
    .await?
{
    for hit in r.hits {
        println!("{}", hit.path);
    }
}
```

The crate also holds `code`, the rules fsd's code index shares with Ferry,
`attrib`, the file attribute bits and their Windows mapping, and `efu`, which reads and writes Everything file lists.

**`fs-common`** holds what the daemon and the extensions share:

- the tracing setup (JSON lines, daily files);
- the error types;
- the `Extension` trait;
- the JSON-lines protocol between fsd and extension executables
  (`extension_stdio.rs`).

A new extension implements that protocol on stdin and stdout, and logs to stderr
only.

## 15. Scripts

Each script has a PowerShell (`.ps1`) and a shell (`.sh`) version unless noted.

| Script                | Does                                                                                                                                                                                                                                                                                                                                                                                                                                                            |
| --------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `ferry`               | `build fs`: release build of fsd, fs and fsd's extensions, in a folder to install elsewhere. An fsd running from `target/release` is stopped first and started again with its config after (`-NoRestart` / `--no-restart` leaves it stopped). `install fs`: the binaries and a config, optionally as a service; `-Uninstall` / `--uninstall` reverses it. `clean`: deletes this repo's build output. It also builds and runs Ferry: `--help` lists the commands |
| `fsd`                 | `run`, `start`, `stop` or `restart` fsd. `run` keeps it in the foreground; `start` starts it only if it isn't running (section 2); `stop` stops the service, or each background fsd through `fsd stop` (SIGTERM on Unix), and `-Force` / `FS_FORCE=1` kills one that doesn't stop                                                                                                                                                                               |
| `config.default.toml` | Every config field at its default                                                                                                                                                                                                                                                                                                                                                                                                                               |
| `bench`               | Benchmarks: `crawl` (the default) and `query`, crawl throughput and query latency; `live`, live-change latency per watcher backend (`bench-live.py`, with Python). The PowerShell version also has `windows`, the Windows end-to-end benchmark; `drives`, indexing whole drives; and `everything`, the same as `windows` against voidtools Everything                                                                                                           |
| `worktree`            | Git worktree helpers for development                                                                                                                                                                                                                                                                                                                                                                                                                            |

## 16. Troubleshooting

| Symptom                                                  | Look at                                                                                                      |
| -------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------ |
| `fs`: cannot connect                                     | Is fsd running (`scripts/fsd.sh start`)? Does `fs` read the same config, so the same `api.ipc_path`?         |
| `fs`: unsupported version                                | `fs` and `fsd` come from different builds; rebuild both                                                      |
| A config edit has no effect                              | fsd reads the file only at startup: run `fs config reload`, which says what is wrong with it, or restart fsd |
| Search finds nothing yet                                 | `fs stats`: the first crawl may still be running (`last_crawl_secs` is 0 until it ends)                      |
| `NOT_ALLOWED` from `fs open`, `fs ext` or `fs watch add` | fsd runs as a system service (section 8); for `fs watch`, run it as an administrator                         |
| REST 403 "this route is disabled"                        | No `api.auth_token_hash` (section 9.1)                                                                       |
| REST 401                                                 | Missing or wrong bearer token, or wrong user name or password                                                |
| REST 403 "taken only from this computer"                 | A password sent from another address with `api.os_login` (section 9.1)                                       |
| Linux: "too many open files" from the watcher            | Raise `fs.inotify.max_user_watches` (section 12)                                                             |
| Changes made while stopped are missing                   | On Windows without administrator rights, catch-up is a timestamp scan; `fs reindex` crawls everything again  |
