# Lua scripting API reference

Every value and function a Ferry Files script gets, with its arguments, what it
gives back, its limits and what it does in a trial. [scripting.md](scripting.md)
is the guide (running scripts, examples); this is the reference. The code is
`crates/ferry-core/src/scripts.rs` and `scripts/` (`api.rs`, `search.rs`,
`files.rs`, `config.rs`, `epub.rs`, `db.rs`, `trial.rs`).

## The environment

- **Lua 5.4** (mlua), with the basics (`print`, `pairs`, `ipairs`, `pcall`,
  `error`, `tostring`, `select`, `setmetatable`…) and the `string`, `table`,
  `math`, `utf8` and `coroutine` libraries.
- **Not given:** `io`, `os`, `package`, `debug`, `dofile`, `loadfile` (`load`
  takes only text, not precompiled chunks). Every read and change goes
  through `ferry`, on the device the pane shows, so each write and delete is
  checked and backed up as the app's own are.
- **`require(name)`** takes code from another `.lua` file of the scripts folder
  (see "Modules" below).
- **Memory:** 512 MB per run. **One script at a time.**
- **Output:** `print(...)` joins its values with tabs into a line; the last
  2,000 lines are kept, and the notice shows them a few times a second (every
  250 ms).
- **Stop** ends a script within a moment: between calls, inside a long
  `ferry.find`, a database query, or while it waits on
  `ferry.ask`/`ferry.confirm`. A copy under way finishes its current file first.

### Paths

Paths are the app's, absolute, with `/`: `/Users/me/a.jpg` on a Mac,
`/C:/Users/me/a.jpg` on Windows, `/sdcard/DCIM/a.jpg` on a phone. A file in an
archive is `…/b.zip!/docs/c.txt`; it can be read (`ferry.zip`, `ferry.unzip`)
but not changed. Build paths with `ferry.join`.

Paths are taken as they are: `$`, `%` and `~` can be in a name, so nothing is
expanded and `C:\Users\me` is not an app path. A script that takes the
computer's paths as the system writes them (typed in `ferry.ask`, read from a
file) makes them app paths itself, choosing how by `ferry.os` (see "Paths",
below).

### Modules

`require(name)` runs the module `name` once and gives what it returned (`true`
when it returned nothing); later calls give the same value. A dot is a folder:
`require("comics.pages")` is `comics/pages.lua`, or `comics/pages/init.lua`.
The module gets its name and its path as `...`, and shares the script's
globals, `ferry` included.

It's looked for in the script's folder, then in each folder above it up to the
scripts folder (or the folder added in Settings) the script was found in, and
in each of those in its `lib` folder too. Nothing outside is read. Run script
lists no script from a `lib` folder, so that's where modules go:

```
scripts/
  lib/
    util.lua           -- require("util") from any script
  comics/
    convert.lua        -- Run script ▸ comics ▸ convert
    pages.lua          -- require("pages") from convert.lua; also listed
```

Errors: a name with `/`, `\`, `:` or an empty part; a module not found (the
message says where to put it); one required again while it's still loading
(two modules requiring each other); and the module's own errors, which name its
file and line (`lib/util.lua:3: …`).

### Errors

A `ferry` function that can't do what it's asked raises an error with a plain
message ("…/a.txt is already there. Not replaced."), at the script's line.
Uncaught, it ends the script and the notice shows it; `pcall` catches it.
Changes made before the error stay made, and what was replaced or deleted is in
**Backups**. Passing the wrong type of argument is an error too.

### Trials

The eye button in **Run script ▸** runs a script as a trial: `ferry.trial` is
`true`, and every change is checked (a missing source, a taken destination fail
as they would) and then printed as `Would …` instead of made. `ferry.exists` and
`ferry.stat` see the trial's changes so far; `ferry.list`, `ferry.read`,
`ferry.find` and the rest see the files as they are. Questions are still asked.
What each change returns in a trial is given below.

## Values

| Name             | Type          | What it is                                                                                                                                                                                                           |
| ---------------- | ------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `ferry.dir`      | string        | The pane's folder, or the folder right-clicked alone. On search results from any folder, reading it is an error ("There's no ferry.dir here…").                                                                      |
| `ferry.items`    | list of paths | What was picked, in the pane's order. Empty when nothing was picked or a folder was right-clicked alone. In a Search tab with nothing picked: everything listed.                                                     |
| `ferry.searched` | table or nil  | When run on search results: `text` (the words, or a script list's title), `dir` (the folder searched, `nil` for the whole computer or a script's list), `complete` (`false` when only the first results are listed). |
| `ferry.device`   | string        | The device's name: the computer's, a phone's or a server's.                                                                                                                                                          |
| `ferry.trial`    | boolean       | `true` in a trial.                                                                                                                                                                                                   |
| `ferry.null`     | light value   | What `null` in JSON/YAML/TOML and SQL `NULL` become inside tables. Compare with `==`.                                                                                                                                |

## Items

`ferry.list`, `ferry.stat`, `ferry.find` and `ferry.search` give items:

| Field   | Type    | What it is                              |
| ------- | ------- | --------------------------------------- |
| `name`  | string  | `a.jpg`                                 |
| `path`  | string  | Full path.                              |
| `dir`   | boolean | `true` for a folder.                    |
| `size`  | integer | Bytes; 0 for a folder.                  |
| `mtime` | integer | Last changed, seconds since 1970 (UTC). |

## Looking

### `ferry.list(dir)` → items

What's in folder `dir`, one level. Error when `dir` isn't a folder or can't be
read.

### `ferry.stat(path)` → item or nil

The item at `path`, `nil` when nothing's there. Sees a trial's changes.

### `ferry.exists(path)` → boolean

Sees a trial's changes.

### `ferry.media(path)` → table or nil

For a picture, video or sound by its extension,
`{kind, width, height, duration}`: `kind` is `"picture"`, `"video"` or
`"sound"`; `width` and `height` (pixels) and `duration` (seconds) are `nil` when
the header doesn't say. `nil` for other files. Reads only the start of the file.

| kind    | Extensions                                            |
| ------- | ----------------------------------------------------- |
| picture | jpg jpeg png gif webp bmp heic heif avif tif tiff svg |
| video   | mp4 m4v mov 3gp mkv webm avi wmv mpg mpeg ts          |
| sound   | mp3 m4a aac wav flac ogg oga opus wma                 |

### `ferry.colour(path)` / `ferry.color(path)` → `{share, peak}` or nil

How much of a picture is in colour, 0 to 1 (`share`), and the same for its most
colourful part of a 4 × 4 grid (`peak`). Faint colour (JPEG fringes) and a tint
over the whole picture don't count. JPEG, PNG, GIF, WebP and BMP only; `nil` for
anything else or a file it can't decode. Reads the whole file, up to 64 MB.

## Searching

### `ferry.find(dir, name, options)` → items, all

Items in `dir` and the folders inside it, nearest first, whose names hold
`name`. `name`: `*` and `?` are wildcards (`"*.jpg"`); `nil` or `""` is any
name. `all` is `false` when there were more than `max` or a folder couldn't be
read.

| Option                 | Type           | Meaning                                                                                                                         |
| ---------------------- | -------------- | ------------------------------------------------------------------------------------------------------------------------------- |
| `kind`                 | string         | `"file"`, `"folder"`, `"picture"`, `"video"`, `"sound"`, `"document"`, `"book"`, `"archive"` (by extension, as the app's find). |
| `ext`                  | string or list | `"jpg"` or `{"jpg", "png"}`.                                                                                                    |
| `min_size`, `max_size` | integer        | Bytes, inclusive. Files only.                                                                                                   |
| `newer`, `older`       | number         | Changed within the last N days / not changed for N days. Files only.                                                            |
| `case`                 | boolean        | Capitals must match.                                                                                                            |
| `regex`                | boolean        | `name` is a regular expression.                                                                                                 |
| `hidden`               | boolean        | Find hidden items and look in hidden folders.                                                                                   |
| `depth`                | integer ≥ 1    | Levels to look in; 1 is `dir` alone.                                                                                            |
| `max`                  | integer        | Most items given: default 10,000, at most 100,000.                                                                              |

An unknown option is an error, as is a `regex` that isn't one. How it looks:

1. A server with an index (Everything, fsd) is asked first, when there's a
   `name` and no `depth`; a partial answer falls back to walking.
2. On the computer, with the `fsd` feature and Ferry Service running, fsd's
   index answers (waiting up to 30 s for it), again without `depth`.
3. Otherwise the folders are walked. Folder links on the computer are found, not
   entered.

### `ferry.search(query, options)` → items, all

The device's index, in the app's search words (`"ext:pdf size:>10mb"`). On the
computer it needs Ferry Service; on an Everything or fsd server it searches that
server. On a phone or another server it's an error (use `ferry.find`). An empty
query is an error. Only option: `max` (as above). An index can trail the disk:
`ferry.stat` before relying on size or date.

### `ferry.show(list, title)` → integer

Shows `list` (paths or items) in a Search tab named `title` when the script
ends; gives how many of them exist (the rest are left out). At most 10,000 paths
a list and 10 lists a run. Changes nothing, and works the same in a trial.

## Archives

A ZIP and what's a ZIP inside (CBZ, EPUB, APK, JAR…), and with the `archive`
feature RAR, 7z, tar and disc images
(`.rar .cbr .7z .cb7 .tar .cbt .tar.gz .tgz .tar.bz2 .tbz2 .tar.zst .tzst .iso`); a lone `.gz` is an
archive of one file named without `.gz`. Only the parts asked for are read. A
locked archive is read once its password was typed in the app this run.

### `ferry.zip(path)` → entries, total

The first 5,000 entries, each `{name, size, dir, stored}`: `name` is the full
name inside (folders end in `/`), `size` unpacked bytes, `stored` `true` when
not compressed (never for RAR, 7z, tar, ISO). `total` counts them all.

### `ferry.unzip(path, name [, start [, count]])` → string, size

The entry unpacked, as a string of bytes, and its full size. With `start`
(0-based) and `count`, that range: less near the end, `""` past it; `count` left
out is the rest. Up to 64 MB a call. A stored entry is read in place; a
compressed one is unpacked up to the range. A RAR's compressed entry on a phone
or server needs the whole RAR copied to the computer first.

### `ferry.pack(from, to)` → integer

Packs `from` (a file, a folder with everything in it, or a list of paths) into a
new archive at `to`; gives how many files went in. Each goes in under its own
name (`Photos/a.jpg`). The name says which archive: a tar for `.tar` (`.cbt`),
gzipped for `.tar.gz` (`.tgz`), bzip2ed for `.tar.bz2` (`.tbz2`, `.tbz`), packed
with zstd for `.tar.zst` (`.tzst`), a ZIP
for any other. In a ZIP media and archives are stored, the rest deflated; in a
tar every file gets mode 644 and every folder 755. Dates are kept (UTC). Built
in a file on the computer and written to `to`, so it works on phones and
servers. Error when `to` exists. Trial: checks `from` is there and
`to` isn't, prints `Would pack …`, gives 0.

### `ferry.new_zip(path)` → zip

A new ZIP at `path` that the script fills itself, for what isn't a file yet: a
picture made smaller, a file read out of another archive, text made by the
script. Error when something is at `path`, its folder isn't there, or it's
named as a tar (`ferry.pack` makes tars).

- `zip:add(name, data)` puts the bytes `data` in under `name` (`Photos/a.jpg`;
  a leading `/` is dropped). Error for a name with `\`, an empty, `.` or `..`
  part, or one already added (case ignored). Media and archives are stored, the
  rest deflated; the date is now.
- `zip:close()` writes the ZIP to `path` and gives how many files went in.
  Nothing is at `path` before that: a ZIP not closed when the script ends isn't
  made, and the notice says so.
- `zip.path` is where it goes.

It's built in a file on the computer, like `ferry.pack`'s. Trial: the checks on
`path` are made, `add` checks names but keeps nothing, and `close` prints
`Would make …` and gives the count.

```lua
-- Every picture in a CBR, at most 1600 px, into a CBZ beside it.
local from = ferry.items[1]
local zip = ferry.new_zip(from:gsub("%.%w+$", "") .. " (small).cbz")
for _, e in ipairs(ferry.zip(from)) do
  if not e.dir then
    local data = ferry.unzip(from, e.name)
    local small, ext = ferry.resize(data, 1600)
    if small then
      zip:add(e.name:gsub("%.%w+$", "." .. ext), small)
    else
      zip:add(e.name, data) -- not a picture: as it is
    end
  end
end
print(zip:close() .. " files")
```

## Reading and writing

| Function                      | Gives  | Notes                                                                                         |
| ----------------------------- | ------ | --------------------------------------------------------------------------------------------- |
| `ferry.read(path)`            | string | Any bytes. Up to 64 MB.                                                                       |
| `ferry.create(path [, text])` | —      | New file (empty when `text` is left out). Error when something is at `path`.                  |
| `ferry.write(path, text)`     | —      | Makes or replaces; a replaced file is backed up first.                                        |
| `ferry.append(path, text)`    | —      | Adds to the end (makes the file if missing); the old version is backed up. Files up to 64 MB. |

In a trial each prints `Would …` and writes nothing.

### `ferry.resize(data, side [, {by, format, quality}])` → data, ext, width, height

The picture in the string `data` (JPEG, PNG, GIF, WebP or BMP; a GIF's first
frame) made smaller until its longer side is `side` pixels (it fits in `side` ×
`side`), keeping its shape, and turned upright as its camera noted. It's never made bigger. Gives the new picture's
bytes, its extension (`"jpg"` or `"png"`) and its size; `nil` when `data` isn't
a picture it reads. Nothing is written: pass the bytes to `ferry.write`,
`ferry.create` or `zip:add`.

- `by`: the side measured: `"longer"` (left out), `"shorter"`, `"width"` or
  `"height"`. `ferry.resize(data, 1000, {by = "height"})` makes a picture
  1000 pixels high, whatever its width; one 1000 pixels high or less is kept.
  The side is measured after the picture is turned upright.
- `format`: `"jpg"` or `"png"`. Left out, a JPEG stays JPEG and a PNG PNG; the
  others become PNG when they have see-through parts, else JPEG. See-through
  parts turned to JPEG become white.
- `quality`: JPEG quality, 1 to 100, 85 when left out.

A picture that already fits, is upright and keeps its format comes back as the
same bytes. Error for a `side` under 1 or a picture too big to decode.

## Folders and files

| Function                       | Gives              | Notes                                                                                                                                                                                                                          |
| ------------------------------ | ------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `ferry.mkdir(path)`            | —                  | Error when `path` exists or its parent doesn't.                                                                                                                                                                                |
| `ferry.mkdir(path, true)`      | —                  | Makes the missing parents too; a folder already there is fine.                                                                                                                                                                 |
| `ferry.copy(from, to)`         | —                  | A file, or a folder with everything in it. A folder at `to` gets the contents added; a file is never replaced: the copy stops with an error, keeping what was copied. Big files go through a file on the computer, not memory. |
| `ferry.move(from, to)`         | —                  | `to` must be free. One quick step within one of the computer's disks; otherwise each file is copied, read back, and its original deleted only when they match.                                                                 |
| `ferry.rename(path, new_name)` | new path           | In the same folder.                                                                                                                                                                                                            |
| `ferry.remove(path)`           | backup path or nil | A file (backed up first; gives where the backup is) or an empty folder (`nil`).                                                                                                                                                |
| `ferry.remove(path, true)`     | nil                | A folder with everything in it: each file backed up, each folder deleted once empty.                                                                                                                                           |

Everything works on the device the pane shows; there's no copying between
devices from a script. In a trial each is checked, then printed as `Would …`
(and gives `nil`); `ferry.stat`/`ferry.exists` then see the result.

## Paths

| Function                | Gives                                  |
| ----------------------- | -------------------------------------- |
| `ferry.join(dir, name)` | `dir` and `name` with one `/` between. |
| `ferry.basename(path)`  | The last part, `a.jpg`.                |
| `ferry.dirname(path)`   | The folder it's in, `/sdcard/DCIM`.    |

For the computer's paths as its system writes them; they change nothing, and
never look at the files:

| Value or function       | Gives                                                                                                                                                                                                          |
| ----------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `ferry.os`              | The computer's system: `"macos"`, `"windows"`, `"linux"` (Rust's names, so also `"freebsd"`…).                                                                                                                   |
| `ferry.app_path(text)`  | `text` as an app path, nothing expanded: `C:\Users\me\a.jpg` is `/C:/Users/me/a.jpg` and `\\nas\Photos` is `//nas/Photos` on Windows; one starting with `/` is kept (its `\` made `/` on Windows). Elsewhere it's as given. |
| `ferry.expand(text)`    | As the path bar reads it: `~` at the start is the home folder, `%NAME%` (Windows) or `$NAME`/`${NAME}` (elsewhere) the variable when it's set, then as `ferry.app_path`. `$HOME` in a name is replaced too.      |

```lua
-- A folder typed by the user, as they'd write it on their system.
local typed = ferry.ask("Folder to look in:", ferry.os == "windows" and "%USERPROFILE%\\Pictures" or "~/Pictures")
if typed then
  for _, e in ipairs(ferry.list(ferry.expand(typed))) do print(e.name) end
end
```

## Config files

Read only: to change one, build its text and `ferry.write` it. A mistake gives
an error naming the line.

| Function           | Gives                                                                                                                                                                                    |
| ------------------ | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `ferry.json(text)` | Objects as keyed tables, arrays as lists from 1, whole numbers as integers, `null` as `ferry.null` inside tables (`nil` for a file that's only `null`).                                  |
| `ferry.toml(text)` | Tables and arrays of tables as tables and lists; dates and times as their text.                                                                                                          |
| `ferry.yaml(text)` | Each document of the file (`local a, b = ferry.yaml(t)`), read as YAML 1.2: `yes`/`no`/`on` stay text; quoted values and keys are text. Anchors, aliases, tags and `? ` keys are errors. |
| `ferry.xml(text)`  | The root element, `{tag, attr, [1], [2]…}`: child elements as such tables, text as strings; comments and spacing between tags left out.                                                  |

## Asking

The question shows in the pane's notice and the script waits for it; **Stop**
ends the wait. A trial asks too.

| Function                      | Gives                                                                                 |
| ----------------------------- | ------------------------------------------------------------------------------------- |
| `ferry.confirm(text)`         | `true` for Yes, `false` for No.                                                       |
| `ferry.ask(text [, default])` | What was typed (Enter is OK), or `nil` for Cancel/Esc; `default` fills the box first. |

## SQLite databases: `ferry.db`

Scripts read and change **SQLite database files**, through the same code as the
Databases view. Database servers (MySQL, PostgreSQL, Redis) and every other
driver extension aren't open to scripts, nor are saved connections.

### `ferry.db(path [, {write = true}])` → db

Opens the file at `path` on the script's device; error when it's missing, a
folder, or not a database. Read-only unless `write = true`.

- **On the computer** it's opened where it is. Opened to change, it's backed up
  just before the first change (into **Backups**).
- **On a phone or server** it's copied to the computer and the copy is opened. A
  changed copy goes back when the script ends or calls `db:close()`, through
  `Device::write`: the file there is backed up, and if it changed meanwhile the
  copy isn't written and the script is told.
- **In a trial** it's opened read-only whatever was asked.

### Methods

| Method            | Gives        | Notes                                                                                                                                                                                                                                                                                                                          |
| ----------------- | ------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `db:query(sql)`   | list of rows | Every row, each a table by column name. Integers and reals as numbers, text and blobs as whole strings (blobs as bytes), `NULL` as `ferry.null`. A value over 16 MB is an error. Rows come 500 at a time but all are held, so use `WHERE`/`LIMIT`. On a database open to change, a statement that isn't a read changes it too. |
| `db:exec(sql)`    | integer      | Runs a statement that changes the database; gives the rows changed. Error on a read-only database. Trial: prints `Would change <file>: <statement>`, gives 0. `BEGIN`/`COMMIT` work, each with its own `db:exec`.                                                                                                              |
| `db:quote(value)` | string       | `value` as an SQL literal: `'text'` with `'` doubled, numbers as they are, booleans as 1/0, `NULL` for `nil` or `ferry.null`, `X'…'` for bytes that aren't UTF-8. Infinity, NaN, tables and functions are errors.                                                                                                              |
| `db:tables()`     | list         | Every table and view, `{schema, name, kind}`, `kind` `"table"` or `"view"`.                                                                                                                                                                                                                                                    |
| `db:close()`      | —            | Closes it; a changed copy from a phone or server goes back now. Later calls on it are errors ("This database is closed.").                                                                                                                                                                                                     |

**Destroying statements ask first.** `DELETE` or `UPDATE` without `WHERE`,
`DROP TABLE` and the like (`db::guard::warnings`) ask in the notice, saying what
they'd destroy; No means the statement isn't run and the script gets an error.
This holds for `db:query` and `db:exec`.

```lua
local db = ferry.db(ferry.items[1], {write = true})
db:exec("BEGIN")
for _, r in ipairs(db:query("SELECT id, title FROM notes WHERE title LIKE '%draft%'")) do
  db:exec("UPDATE notes SET title = " .. db:quote(r.title:gsub("draft", "final")) .. " WHERE id = " .. r.id)
end
db:exec("COMMIT")
db:close()
```

## EPUB books: `ferry.epub`

### `ferry.epub(path)` → book

Opens an EPUB (up to 512 MB) to read and edit in memory, splicing the original
bytes as the book editor does. **Nothing is written until `book:save()`**; a
book changed and not saved is named in the output when the script ends. A
`chapter` argument is its number in the reading order (from 1), its `path` in
the book, or its table from `book:chapters()`; adding, moving or removing
chapters renumbers the later ones.

**Saving and checking**

| Method / field       | Gives   | Notes                                                                                                                                                                    |
| -------------------- | ------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `book.path`          | string  | The file it came from.                                                                                                                                                   |
| `book:save()`        | boolean | Writes over its file, backed up first; error when the file changed since it was opened; `false` (nothing written) when nothing changed. Trial: prints `Would replace …`. |
| `book:save_as(path)` | —       | Writes to a new file; error when `path` exists.                                                                                                                          |
| `book:check()`       | list    | Problems, each `{serious, text}`; `serious` for what readers may refuse.                                                                                                 |

**Chapters**

| Method                                      | Gives                                                                                                                                       |
| ------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------- |
| `book:chapters()`                           | Reading order, each `{path, title, depth}`.                                                                                                 |
| `book:text(chapter)`                        | Its words, a line per paragraph or heading.                                                                                                 |
| `book:source(chapter)`                      | Its XHTML.                                                                                                                                  |
| `book:set_source(chapter, xhtml)`           | Replaces it, checked first (error names the line).                                                                                          |
| `book:add_chapter(title [, {after, html}])` | The new chapter's path. Goes after `after` (default: last), `html` under its heading; listed in the contents, styled as the chapter before. |
| `book:rename_chapter(chapter, title)`       | Renames it in the contents, and its heading when that matched.                                                                              |
| `book:move_chapter(chapter, to)`            | Moves it to place `to`, with its contents entries.                                                                                          |
| `book:remove_chapter(chapter)`              | Takes it out of the book and the contents; links to it stay, for `check`.                                                                   |

**Find and replace** (in the words, never the markup; broken chapters skipped)

| Method                                 | Gives                                                                                                      |
| -------------------------------------- | ---------------------------------------------------------------------------------------------------------- |
| `book:find(text [, options])`          | Chapters with matches, each `{path, title, count, matches}` (the first few, with context), then the total. |
| `book:replace(text, with [, options])` | How many were replaced.                                                                                    |

Options, all `false` when left out: `case`, `word`, `regex` (`${1}` in `with` is
group 1), `keep_case` (Cat → Dog, CAT → DOG), and `chapter` (that one only). An
unknown option is an error.

**Contents**

| Method                                                | Gives                                                           |
| ----------------------------------------------------- | --------------------------------------------------------------- |
| `book:toc()`                                          | Entries in order, each `{title, path, id, depth}`.              |
| `book:fill_toc()`                                     | How many chapters it added; makes a contents when there's none. |
| `book:add_bookmark(chapter, title)`                   | —                                                               |
| `book:rename_entry(n, title)`, `book:remove_entry(n)` | — (`n` from 1, as in `toc()`)                                   |
| `book:indent_entry(n)`, `book:outdent_entry(n)`       | — (with the entries under it)                                   |

**Info, cover, files**

| Method                      | Gives                                                                                                                |
| --------------------------- | -------------------------------------------------------------------------------------------------------------------- |
| `book:meta()`               | `{title, creators, language, publisher, date, identifier, subjects, description}`; `creators`, `subjects` are lists. |
| `book:set_meta(fields)`     | Changes the fields given.                                                                                            |
| `book:cover()`              | The cover's name in the book, or `nil`.                                                                              |
| `book:set_cover(data, ext)` | `ext`: jpg, png, gif, webp or svg.                                                                                   |
| `book:remove_cover()`       | —                                                                                                                    |
| `book:files()`              | Each `{name, size, type}`.                                                                                           |
| `book:file(name)`           | Its bytes.                                                                                                           |
| `book:set_file(name, data)` | Replaces a file already there; XHTML and XML checked first.                                                          |

## Limits at a glance

| What                                                                 | Limit                                        |
| -------------------------------------------------------------------- | -------------------------------------------- |
| Script memory                                                        | 512 MB                                       |
| `ferry.read`, `ferry.append`, `ferry.unzip` (a call), `ferry.colour` | 64 MB                                        |
| `ferry.epub`                                                         | 512 MB books                                 |
| A database value from `db:query`                                     | 16 MB                                        |
| `ferry.find`/`ferry.search`                                          | 10,000 items by default, `max` up to 100,000 |
| `ferry.zip`                                                          | first 5,000 entries listed                   |
| `ferry.show`                                                         | 10,000 paths a list, 10 lists a run          |
| Output kept                                                          | last 2,000 lines                             |
| Scripts at once                                                      | 1                                            |
