# Scripting Ferry Files

Ferry Files runs [Lua 5.4](https://www.lua.org/manual/5.4/) scripts on the files
you pick: rename a batch of photos, sort downloads into folders, write a list of
what's on a phone. A script works the same on the computer, a phone or a server,
through the app, so every file it replaces or deletes is backed up first, as
with anything else you do in the app.

This guide is the app's own copy, written to the scripts folder as
`Scripting guide.md`. The app replaces it when it's updated, so keep your notes
elsewhere.

## Running a script

1. Pick files or folders in a pane, or pick nothing to run on the folder itself
   (in a Search tab, on everything it lists).
2. Right-click, then **Run script ▸** and the script's name.
3. A notice at the bottom of the pane says the script is running, with **Stop**,
   and shows what it prints as it goes and how many items it has changed. When
   it ends, the notice shows what the script printed, any error, and how many
   items it changed. ▶ runs it again on the same items.

The pane lists its folder again when the script changed something.

### Trying a script first

The eye button at the end of each script's row in **Run script ▸** tries it: it
runs the script without changing anything. Each change it asks for (writing,
making, copying, moving, renaming or deleting) is checked as it would be, then
becomes a line of its output instead: `Would move a.jpg to Grayscale/a.jpg`. A
change that would fail fails the same way. When it ends, ▶ runs it for real.

In a trial, `ferry.exists` and `ferry.stat` answer as if the changes so far had
been made: a folder the script would have made is there, and a file it would
have moved isn't. Other functions see the files as they are: `ferry.list`
doesn't show a file the trial would have made, and `ferry.read` reads a file as
it was. `ferry.trial` is `true` in a trial, so a script can say "would move"
instead of "moved".

A script can also have a shortcut: in **Settings > Scripts**, click **Add
shortcut** beside it and press the keys (Esc stops, ⌫ takes the shortcut away).
Pressing it runs the script on what's picked in the active pane, or on its
folder. A shortcut one of the app's commands already has is refused; change that
one under **Settings > Keyboard** first. The menu shows each script's shortcut
beside its name.

## Where scripts are

**Settings > Scripts** lists every script the app found, and where it looks:

- **The scripts folder**: the app's own, which it makes the first time with an
  example, `list sizes.lua`, and this guide. **Change…** picks another folder to
  use instead (new scripts go there), and **Use the app's** goes back. The
  folder button shows it in your file manager. A folder you pick is left as it
  is: the example and this guide stay in the app's folder.
- **Files and folders you add** with **Add scripts…** and **Add a folder…**. A
  folder's `.lua` files are taken, and those in the folders inside it. × takes
  an entry off the list; the files stay.

A script is any `.lua` file. Its name is the file's name without `.lua`, and its
first line, when it's a `--` comment, is what Settings says about it.

Folders sort scripts: in **Run script ▸**, each folder inside the scripts folder
is an item whose scripts and folders open beside it, and so on, up to 8 folders
deep. Settings and the command palette name such a script with its folders,
`comics/convert`. Folders called `lib`, and hidden ones (`.git`), aren't looked
in: `lib` is for modules.

### Sharing code between scripts

`require("util")` runs `util.lua` once and gives what it returned, so code
several scripts use can be kept in one file. It's looked for beside the script,
then in each folder above it up to the scripts folder, and in a `lib` folder in
each of those; `require("comics.pages")` is `comics/pages.lua`.

```lua
-- lib/sizes.lua: a module (in lib, so not listed as a script).
local M = {}
function M.shown(bytes)
  if bytes < 1024 then return bytes .. " B" end
  return string.format("%.1f KB", bytes / 1024)
end
return M
```

```lua
-- Lists the files picked with their sizes.
local sizes = require("sizes")
for _, path in ipairs(ferry.items) do
  local e = ferry.stat(path)
  if e and not e.dir then print(e.name, sizes.shown(e.size)) end
end
```

In Settings, **New script** makes a script in the scripts folder and opens it in
the editor, and the edit button next to each script opens that one. **Reload**
looks for scripts again; the menu also looks each time it opens.

## A first script

```lua
-- Prints the name and size of each file picked.
for _, path in ipairs(ferry.items) do
  local e = ferry.stat(path)
  if e and not e.dir then
    print(e.name, e.size)
  end
end
```

## What a script gets

Everything goes through the global table `ferry`. Paths are the app's:
`/sdcard/DCIM/a.jpg` on a phone, `/C:/Users/me/a.jpg` for the computer on
Windows, `/Users/me/a.jpg` on a Mac. Use `ferry.join` to build them rather than
adding `/` by hand.

Paths are taken as they are, as `$`, `%` and `~` can be in a name: for the
computer's paths as its system writes them (`C:\Users\me`, `~/Documents`,
`%USERPROFILE%`), `ferry.app_path` and `ferry.expand` make app paths, and
`ferry.os` says which system it is.

### Where the script runs

| Name             | What it is                                                                                                                                                                   |
| ---------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `ferry.dir`      | The pane's folder, or the folder right-clicked when it was the only one. Using it is an error on results from any folder (see "Searching", below).                           |
| `ferry.items`    | The paths picked, in the pane's order. Empty when nothing was picked, or when run on a folder right-clicked alone. On a search's results with none picked, all those listed. |
| `ferry.searched` | The search `ferry.items` are results of (see "Searching", below); `nil` when there was none.                                                                                 |
| `ferry.device`   | Where the files are: the computer's name, the phone's or the server's.                                                                                                       |
| `ferry.trial`    | `true` when tried (the eye button in **Run script ▸**): nothing changes.                                                                                                     |

### Looking

| Function             | What it does                                                                                                                                                                                                                                                                                                                                |
| -------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `ferry.list(dir)`    | What's in folder `dir`: a list of items (below).                                                                                                                                                                                                                                                                                            |
| `ferry.stat(path)`   | The item at `path`, or `nil` when there's nothing there.                                                                                                                                                                                                                                                                                    |
| `ferry.exists(path)` | `true` when there's a file or folder at `path`.                                                                                                                                                                                                                                                                                             |
| `ferry.media(path)`  | For a picture, video or sound (by its extension), a table: `kind` (`"picture"`, `"video"` or `"sound"`), and `width` and `height` in pixels and `duration` in seconds where the file's header tells them (`nil` otherwise). `nil` for any other file. Only the start of the file is read.                                                   |
| `ferry.colour(path)` | How colourful a picture is: a table with `share`, how much of it is in colour (0 to 1), and `peak`, the same for the most colourful of its 16 parts (a 4 × 4 grid). `nil` for a file that isn't a picture, or one it can't read (only JPEG, PNG, GIF, WebP and BMP can be). The whole file is read, up to 64 MB. `ferry.color` is the same. |

`ferry.colour` doesn't count faint colour (the fringes a JPEG leaves around
black lines) or a pale tint over the whole picture (yellowed paper). A gray
manga page has `share` and `peak` near 0; one with a colour panel in a corner
has a small `share` and a high `peak`; a colour page has both high:

```lua
for _, e in ipairs(ferry.list(ferry.dir)) do
  local c = ferry.colour(e.path)
  if c then
    local what = c.share > 0.3 and "colour" or c.peak > 0.3 and "colour patch" or "gray"
    print(e.name, what)
  end
end
```

`scripts/lua/move grayscale pictures.lua` in the app's source uses it to move
the grayscale pictures in a folder, and in the folders inside it down to three
levels, into a new folder.

An item is a table:

| Field   | What it is                                             |
| ------- | ------------------------------------------------------ |
| `name`  | Its name, `a.jpg`.                                     |
| `path`  | Its full path.                                         |
| `dir`   | `true` for a folder.                                   |
| `size`  | Bytes (0 for a folder).                                |
| `mtime` | When it was last changed, in seconds since 1970 (UTC). |

### Searching

| Function                         | What it does                                                                                                                                                                                                                                                                                                              |
| -------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `ferry.find(dir, name, options)` | The items in folder `dir` and in the folders inside it, the nearest first, with `name` in their names. `*` and `?` in it match any characters and any one (`"*.jpg"`); `nil` is any name. Works on any device.                                                                                                            |
| `ferry.search(query, options)`   | What the index has anywhere on the computer, in the same words as the search in the app: `"ext:pdf size:>10mb"`. It needs Ferry Service (**Settings > Search**). On an Everything or fsd server, it searches that server's index. On a phone or another server it's an error: use `ferry.find`. `max` is its only option. |
| `ferry.show(list, title)`        | Shows `list` (paths, or items) in a Search tab named `title`, when the script ends. What isn't there is left out; gives how many are. Up to 10,000 in a list, and 10 lists. Nothing is changed.                                                                                                                           |

`ferry.find` and `ferry.search` give a list of items, then `true` when that's
all of them. It's `false` when there were more than `max`, or when `ferry.find`
couldn't read one of the folders. Check it before deleting what a script
_didn't_ find:

```lua
local found, all = ferry.find(ferry.dir, "*.part")
if not all then print("There are more than these.") end
```

The options of `ferry.find`, which must all fit. An option that's misspelt is an
error.

| Option                 | What it does                                                                                                      |
| ---------------------- | ----------------------------------------------------------------------------------------------------------------- |
| `kind`                 | `"file"`, `"folder"`, `"picture"`, `"video"`, `"sound"`, `"document"`, `"book"` or `"archive"`, by its extension. |
| `ext`                  | An extension, or a list of them: `{"jpg", "png"}`.                                                                |
| `min_size`, `max_size` | Bytes, at least and at most. Files only, as are the next two.                                                     |
| `newer`, `older`       | Changed in the last so many days, or not changed for so many: `older = 365`.                                      |
| `case`                 | `true` when capitals must match.                                                                                  |
| `regex`                | `true` when `name` is a regular expression: `"^IMG_\\d+"`.                                                        |
| `hidden`               | `true` to find hidden items too, and look in hidden folders.                                                      |
| `depth`                | How many folders down to look: 1 is `dir` alone.                                                                  |
| `max`                  | The most items to give: 10,000 when left out, up to 100,000.                                                      |

Folders that are links on the computer are found but not looked in. An index can
be a moment behind the files, so `ferry.stat` a file `ferry.search` gave before
relying on its size or date.

```lua
-- Shows the pictures over 20 MB that haven't changed for a year.
local found = ferry.find(ferry.dir, nil, {kind = "picture", min_size = 20 * 1024 * 1024, older = 365})
ferry.show(found, "Big old pictures")
```

**Running on a search's results.** Run a script in a Search tab, or on what the
filter box found in the subfolders, and `ferry.items` is what's picked there, or
everything listed when nothing is. `ferry.searched` then says what was searched
for:

| Field      | What it is                                                                                                                                 |
| ---------- | ------------------------------------------------------------------------------------------------------------------------------------------ |
| `text`     | The words searched for, or the title of a script's list.                                                                                   |
| `dir`      | The folder searched, with those inside it. `nil` when the results are from any folder: a search of the whole computer, or a script's list. |
| `complete` | `false` when only the first results are listed.                                                                                            |

Results from any folder have no folder of their own, so using `ferry.dir` there
is an error, and the script stops rather than change a folder you don't see. A
script isn't run while the search is still going, or when it found nothing.

`scripts/lua/list duplicate names.lua` in the app's source works on a folder or
on a search's results, and shows the files that share a name. The tab a script's
list is in can be sorted, filtered and picked from like any search's; it isn't
kept when the app restarts.

### Inside a ZIP

A ZIP (or CBZ, EPUB, APK, JAR…) can be read without unpacking it. Only the parts
asked for are read, never the whole ZIP, so these are quick on a phone or a
server too. Nothing in the ZIP is changed (for an EPUB, see "Books", below): to
change a ZIP, `ferry.read` it and `ferry.write` a new one. `ferry.pack` (in
"Making a ZIP", below) makes a new ZIP from files and folders.

A RAR, 7z, tar or disc image (`.rar`, `.cbr`, `.7z`, `.cb7`, `.tar`, `.cbt`,
`.tar.gz`, `.tgz`, `.tar.bz2`, `.tbz2`, `.tar.zst`, `.tzst`, `.iso`) is read with the same `ferry.zip` and
`ferry.unzip`, by its name. Nothing in one is `stored`, so each file is unpacked
to be read, and a RAR's compressed file needs the whole RAR copied to the
computer first when it's on a phone or a server. Any other `.gz` (`app.log.gz`)
is read as an archive of its one file, named without the `.gz` (`app.log`). An
archive locked with a password is read once its password has been typed in the
app (open it in the preview); until then it fails, saying it's locked.

| Function                                | What it does                                                                                                                                                                                                                                                                                                   |
| --------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `ferry.zip(path)`                       | What's packed in the ZIP at `path`: a list of tables with `name` (its full name in the ZIP, `ch1/003.jpg`; folders end in `/`), `size` (bytes, unpacked), `dir`, and `stored` (`true` when packed without compression). Then how many items it has in all: the list has the first 5000.                        |
| `ferry.unzip(path, name)`               | The file `name` packed in the ZIP, unpacked, as a Lua string, and its size. Up to 64 MB.                                                                                                                                                                                                                       |
| `ferry.unzip(path, name, start, count)` | `count` bytes from byte `start` (0 is the first) of the file packed in the ZIP, and its size. `count` can be left out for the rest of it; less comes back near the end, and `""` past it. A file packed without compression is read in place; a compressed one is unpacked up to there. Up to 64 MB at a time. |

```lua
-- The CBZs with fewer than 10 pictures in them.
for _, e in ipairs(ferry.list(ferry.dir)) do
  if e.name:lower():match("%.cbz$") then
    local items, total = ferry.zip(e.path)
    local pics = 0
    for _, i in ipairs(items) do
      local ext = i.name:lower():match("%.(%w+)$")
      if ext == "jpg" or ext == "jpeg" or ext == "png" or ext == "webp" then pics = pics + 1 end
    end
    if pics < 10 then print(e.name, pics) end
  end
end

-- An EPUB's mimetype, and the first 4 bytes of a picture packed in a ZIP.
print(ferry.unzip(ferry.items[1], "mimetype"))
print(ferry.unzip(ferry.items[2], "pages/001.png", 0, 4) == "\137PNG")
```

`ferry.media` and `ferry.colour` take paths on the device, not names in a ZIP.

### Reading and writing files

| Function                   | What it does                                                                                                    |
| -------------------------- | --------------------------------------------------------------------------------------------------------------- |
| `ferry.read(path)`         | The file's contents, as a Lua string (any bytes, not only text). Up to 64 MB.                                   |
| `ferry.create(path, text)` | Makes a new file; `text` can be left out for an empty one. Fails when something is already at `path`.           |
| `ferry.write(path, text)`  | Writes the file, making it or replacing it. A file it replaces is backed up first.                              |
| `ferry.append(path, text)` | Adds `text` to the end of the file (made when it isn't there). The old version is backed up. Files up to 64 MB. |

### Config files

These turn the text of a config file into Lua tables, to read settings from it.
They only read: to change a config, write its text with `ferry.write`.

| Function           | What it does                                                                                                                                                                                             |
| ------------------ | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `ferry.json(text)` | JSON: objects become tables with keys, arrays become lists (from 1), numbers become Lua integers when they're whole.                                                                                     |
| `ferry.toml(text)` | TOML: tables and `[[arrays of tables]]` become tables and lists. Dates and times stay text, as written (`"1979-05-27T07:32:00Z"`).                                                                       |
| `ferry.yaml(text)` | YAML, as YAML 1.2 reads it (see below). A file with several documents split by `---` gives each one: `local a, b = ferry.yaml(text)`.                                                                    |
| `ferry.xml(text)`  | XML: the root element as a table, `{tag = "name", attr = {...}, ...}`, with what's inside it at 1, 2, …: elements as tables like it, and text as strings. Comments and spaces between tags are left out. |
| `ferry.null`       | What a `null` inside a list or map becomes, so the entry isn't lost: `if v == ferry.null then`. A file that's only `null` gives `nil`.                                                                   |

```lua
local cfg = ferry.json(ferry.read(ferry.join(ferry.dir, "settings.json")))
print(cfg.theme, #cfg.recent)

local compose = ferry.yaml(ferry.read(ferry.join(ferry.dir, "docker-compose.yml")))
for name, s in pairs(compose.services) do print(name, s.image) end

-- The title in an EPUB, from its OPF.
local opf = ferry.xml(ferry.unzip(ferry.items[1], "OEBPS/content.opf"))
for _, el in ipairs(opf) do
  if el.tag == "metadata" then
    for _, m in ipairs(el) do
      if m.tag == "dc:title" then print(m[1]) end
    end
  end
end
```

YAML is read the way docker-compose files, CI workflows and app settings are
written: maps and lists by indentation and in brackets (`[a, b]`, `{x: 1}`),
plain, `'single'` and `"double"` quoted text, `|` and `>` text over several
lines, and comments. Plain values that are numbers, `true`/`false` or `null` (or
`~`) become those, and the rest stay text, so `yes`, `no` and `on` are text, as
in YAML 1.2. Quoted values are always text, and keys are always text. Anchors
and aliases (`&a`, `*a`), tags (`!!str`) and `? ` keys aren't read: a file with
them gives an error naming the line, as does a mistake in a file.

An error says which line: `YAML line 4: the key "port" is there twice`.

### Books (EPUB)

`ferry.epub(path)` opens an EPUB to read and change, with the edits the book
editor makes: what a change doesn't touch keeps its exact bytes. The book is
changed in memory, and **nothing is written until `book:save()`**, so a script
that stops halfway leaves the file as it was. A book changed and not saved is
named in the output when the script ends. Books up to 512 MB.

Where a function takes a `chapter`, give its number in the reading order (from
1), its `path` in the book, or its table from `book:chapters()`. Adding, moving
or removing a chapter changes the numbers after it; the `path` stays the same.

| Function             | What it does                                                                                                                                                            |
| -------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `book:save()`        | Writes the book over its file, which is backed up first. Fails if the file changed since it was opened. Gives `false`, writing nothing, when there was nothing to save. |
| `book:save_as(path)` | Writes the book as it is now to a new file; its own file isn't changed. Fails when something is already at `path`.                                                      |
| `book.path`          | The file it was opened from.                                                                                                                                            |
| `book:check()`       | What's wrong with the book: a list of `{serious, text}`. `serious` is `true` for what readers may refuse.                                                               |

**Chapters**

| Function                              | What it does                                                                                                                                                                                                                                                                    |
| ------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `book:chapters()`                     | The chapters in reading order, each `{path, title, depth}`.                                                                                                                                                                                                                     |
| `book:text(chapter)`                  | Its words, a line for each paragraph or heading.                                                                                                                                                                                                                                |
| `book:source(chapter)`                | Its XHTML.                                                                                                                                                                                                                                                                      |
| `book:set_source(chapter, xhtml)`     | Replaces its XHTML, checked first: an error names the line.                                                                                                                                                                                                                     |
| `book:add_chapter(title, options)`    | Adds a chapter and gives its path. `after` is the chapter it goes after (the last one when left out); `html` is XHTML to put under its heading: `book:add_chapter("Notes", {after = 3, html = "<p>…</p>"})`. It's listed in the contents, and looks like the chapter before it. |
| `book:rename_chapter(chapter, title)` | Renames it in the contents, and its heading when that says the same.                                                                                                                                                                                                            |
| `book:move_chapter(chapter, to)`      | Moves it to place `to` in the reading order; its contents entries move with it.                                                                                                                                                                                                 |
| `book:remove_chapter(chapter)`        | Takes it out of the book and the contents. Links to it from other chapters stay, for `book:check()` to list.                                                                                                                                                                    |

**Find and replace**, in the chapters' words, never in their markup:

| Function                            | What it does                                                                                                                                                     |
| ----------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `book:find(text, options)`          | The chapters with `text` in them, each `{path, title, count, matches}`, then how many there are in all. `matches` has the first few, with the words around them. |
| `book:replace(text, with, options)` | Replaces every match, and gives how many.                                                                                                                        |

The options, all off when left out: `case` (capitals must match), `word` (whole
words only), `regex` (`text` is a regular expression, and `${1}` in `with` is
what its first group matched), `keep_case` (Cat becomes Dog, CAT becomes DOG)
and `chapter` (look in that one only). An option that's misspelt is an error. A
chapter whose XHTML is broken is left out; `book:check()` lists it.

```lua
-- Straightens "..." into … in every book picked.
for _, path in ipairs(ferry.items) do
  local book = ferry.epub(path)
  local n = book:replace("\\.\\.\\.", "…", {regex = true})
  if n > 0 then book:save() end
  print(ferry.basename(path), n)
end
```

**The table of contents**

| Function                                        | What it does                                                                                                                                  |
| ----------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------- |
| `book:toc()`                                    | Its entries in order, each `{title, path, id, depth}`. `id` is the place in the chapter, when it names one.                                   |
| `book:fill_toc()`                               | Adds the chapters that aren't in it, makes it when the book has none, and puts its page among the chapters. Gives how many chapters it added. |
| `book:add_bookmark(chapter, title)`             | Adds an entry for the chapter's start, beside the one it has.                                                                                 |
| `book:rename_entry(n, title)`                   | Renames entry `n` of `book:toc()` (from 1).                                                                                                   |
| `book:remove_entry(n)`                          | Takes the entry out; the chapter stays.                                                                                                       |
| `book:indent_entry(n)`, `book:outdent_entry(n)` | Moves the entry, with those under it, a level in or out.                                                                                      |

**Book info, cover and files**

| Function                    | What it does                                                                                                            |
| --------------------------- | ----------------------------------------------------------------------------------------------------------------------- |
| `book:meta()`               | `{title, creators, language, publisher, date, identifier, subjects, description}`; `creators` and `subjects` are lists. |
| `book:set_meta(fields)`     | Changes the fields given and leaves the rest: `book:set_meta{title = "Emma", creators = {"Jane Austen"}}`.              |
| `book:cover()`              | The cover picture's name in the book, or `nil`.                                                                         |
| `book:set_cover(data, ext)` | Makes `data` the cover: `book:set_cover(ferry.read(path), "jpg")`. JPEG, PNG, GIF, WebP or SVG.                         |
| `book:remove_cover()`       | Takes the cover away.                                                                                                   |
| `book:files()`              | Every file in the book, each `{name, size, type}`.                                                                      |
| `book:file(name)`           | A file's contents: `book:file(book:cover())`.                                                                           |
| `book:set_file(name, data)` | Replaces a file that's in the book, a style sheet say. XHTML and XML are checked first.                                 |

```lua
-- Names each book picked "Author - Title.epub", from its info.
for _, path in ipairs(ferry.items) do
  local m = ferry.epub(path):meta()
  local name = ((m.creators[1] or "Unknown") .. " - " .. m.title):gsub('[/\\:*?"<>|]', "_")
  ferry.rename(path, name .. ".epub")
end
```

`scripts/lua/replace in books.lua` in the app's source finds and replaces in
many books at once, showing what it found and asking before it saves each.

In a trial the edits are made in memory, so `book:find` and the rest answer as
in the real run, and `book:save()` only says `Would replace book.epub`.

### Databases

`ferry.db(path)` opens an SQLite database file to read, as the Databases view
does. `ferry.db(path, {write = true})` opens it to change as well.

- **On the computer**, the database is changed where it is. It's backed up just
  before the script first changes it, and the backup is in **Backups**.
- **On a phone or server**, the file is copied to the computer and the copy is
  changed. When the script ends (or calls `db:close()`), the copy goes back in
  place of the file there, which is backed up first. If the file there changed
  while the script ran, the copy doesn't go back and the script says so.
- A statement that destroys data (`DELETE` or `UPDATE` without `WHERE`,
  `DROP TABLE` and the like) first asks you, saying what it destroys. If you say
  no, the statement isn't run and the script gets an error.
- In a trial, nothing is changed: `db:exec` says what it would run, and gives 0.

| Function                         | What it does                                                                                                                                           |
| -------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `ferry.db(path)`                 | Opens the database file at `path` to read.                                                                                                             |
| `ferry.db(path, {write = true})` | Opens it to read and change.                                                                                                                           |
| `db:query(sql)`                  | Runs `sql` and gives every row, as a list of tables by column name. Numbers are numbers, text and blobs are strings (whole), and NULL is `ferry.null`. |
| `db:exec(sql)`                   | Runs one statement that changes the database, and gives how many rows it changed.                                                                      |
| `db:quote(value)`                | `value` written as SQL: `'text'` (with `'` doubled), a number, `NULL` for nil or `ferry.null`, `X'…'` for bytes that aren't text.                      |
| `db:tables()`                    | The tables and views, each `{schema, name, kind}`, with `kind` "table" or "view".                                                                      |
| `db:close()`                     | Closes the database; a copy from a phone or server goes back now.                                                                                      |

```lua
local db = ferry.db(ferry.items[1])
for _, t in ipairs(db:tables()) do print(t.kind, t.name) end
for _, r in ipairs(db:query("SELECT name, size FROM files ORDER BY size DESC LIMIT 10")) do
  print(r.name, r.size)
end
```

```lua
-- Marks the notes called "Shopping" as read.
local db = ferry.db(ferry.items[1], {write = true})
local n = db:exec("UPDATE notes SET read = 1 WHERE title = " .. db:quote("Shopping"))
print(n .. " notes marked")
```

Put values into SQL with `db:quote`, never as they are, so a `'` in them can't
end the text early. `BEGIN` and `COMMIT` work as in SQL, each with `db:exec`,
for changes that go together.

Rows come all at once, so a query for millions of them can use up the script's
memory: ask for what you need, with `WHERE` and `LIMIT`. **Stop** ends a query
that's running.

### Folders

| Function                  | What it does                                                                                     |
| ------------------------- | ------------------------------------------------------------------------------------------------ |
| `ferry.mkdir(path)`       | Makes a folder. Fails when something is already at `path`, or the folder above isn't there.      |
| `ferry.mkdir(path, true)` | Makes the folder and any folders above it that aren't there. A folder already at `path` is fine. |

### Copying, moving, renaming and deleting

These work on files and folders alike, on the device the pane shows.

| Function                       | What it does                                                                                                                                                                                                                                                                    |
| ------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `ferry.copy(from, to)`         | Copies a file, or a folder with everything in it, to the path `to`. A folder already at `to` gets the contents added; a file already there is never replaced: the copy stops with an error, and what was copied so far stays.                                                   |
| `ferry.move(from, to)`         | Moves a file or folder to the path `to`, which must be free. Within one of the computer's disks it's a single quick step. Otherwise each file is copied, read back, and its original deleted only when the copy matches (no backup is needed: the file is still on the device). |
| `ferry.rename(path, new_name)` | Renames in the same folder. Returns the new path.                                                                                                                                                                                                                               |
| `ferry.remove(path)`           | Deletes a file (backed up first) or an empty folder. Returns where the backup is.                                                                                                                                                                                               |
| `ferry.remove(path, true)`     | Deletes a folder with everything in it: each file backed up, each folder deleted once it's empty.                                                                                                                                                                               |

Big files are fine for `copy` and `move`: they go through a file on the
computer, not memory.

### Making a ZIP

| Function               | What it does                                                                                                                                                                                                                                                                                                                                                   |
| ---------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `ferry.pack(from, to)` | Packs `from`, a file or a folder with everything in it, into a new ZIP at `to` (a tar when `to` ends in `.tar`, `.tar.gz`, `.tar.bz2` or `.tar.zst`), and returns how many files went in. `from` can also be a list of paths. Each goes in under its own name: packing folder `Photos` gives `Photos/a.jpg`, `Photos/trip/b.jpg`… Fails when something is already at `to`. |

The ZIP is made in a file on the computer, a file at a time, then written to
`to`, so it works the same on a phone or a server and big folders needn't fit in
memory. Pictures, videos, sounds and other ZIPs are stored as they are (packing
them again saves next to nothing); the rest is compressed. Each file keeps the
date it was last changed (as UTC). In a trial, `ferry.pack` checks that `from`
is there and `to` isn't, says `Would pack Photos into Photos.zip`, and
returns 0.

`ferry.new_zip(path)` makes a ZIP the script fills itself: `zip:add(name, data)`
puts bytes in, `zip:close()` writes it to `path` (one not closed isn't made).
With `ferry.resize(data, side)`, which makes a picture fit in `side` × `side`
pixels, that shrinks every picture in a RAR, a CBR or a ZIP into a new ZIP;
[scripting-api.md](scripting-api.md) has the example.

### Asking

A script can ask a question in the pane's notice, and waits until it's answered.
**Stop** ends it while it waits.

| Function                   | What it does                                                                                                        |
| -------------------------- | ------------------------------------------------------------------------------------------------------------------- |
| `ferry.confirm(text)`      | Asks `text` with **Yes** and **No**: `true` for Yes, `false` for No.                                                |
| `ferry.ask(text)`          | Asks for an answer to type, with **OK** and **Cancel**: what was typed (Enter is OK), or `nil` for Cancel (or Esc). |
| `ferry.ask(text, default)` | The same, with `default` in the box to start with.                                                                  |

```lua
if not ferry.confirm("Rename " .. #ferry.items .. " files?") then return end
local prefix = ferry.ask("Start each name with:", "IMG_")
if not prefix then return end
```

A trial asks too, so it goes the way the real run would.

### Keeping values and telling

| Function                  | What it does                                                                                                                                                         |
| ------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `ferry.state.get(key)`    | What the script kept under `key` in an earlier run, or `nil`.                                                                                                        |
| `ferry.state.set(key, v)` | Keeps `v` (text, a number, `true`/`false` or a table of them) for later runs; `nil` forgets it. A trial keeps it only until it ends.                                 |
| `ferry.state.keys()`      | The keys kept.                                                                                                                                                       |
| `ferry.notify(text)`      | Tells `text` as a notice of its own when the script ends: what a rule says to whoever is there. At most 20 a run. In a trial it's a line of output, `Would tell: …`. |

Each script keeps its own values, up to 1 MB, in a file with the app's data (not
in the scripts folder): the last photo imported, a count, a setting asked for
once.

```lua
local n = (ferry.state.get("runs") or 0) + 1
ferry.state.set("runs", n)
ferry.notify("Sorted the downloads, " .. n .. " times so far.")
```

### Paths

| Function                | What it does                           |
| ----------------------- | -------------------------------------- |
| `ferry.join(dir, name)` | `dir` and `name` with one `/` between. |
| `ferry.basename(path)`  | The last part: `a.jpg`.                |
| `ferry.dirname(path)`   | The folder it's in: `/sdcard/DCIM`.    |

### Output

`print(...)` adds a line to what the notice shows when the script ends, its
values separated by tabs. The last 2,000 lines are kept. They show in the notice
as the script runs, a few times a second.

## The script's header

`--@` lines among the comments a script starts with say more of it. They're read
until the first line that isn't a comment.

```lua
-- Files new comic books.
--@on added "~/Downloads" *.cbz
--@menu *.cbz folders
--@column "Pages"
```

- `--@menu` says what **Run script ▸** offers it for: `files`, `folders`,
  `nothing` (no pick, on the folder) and name patterns (`*.cbz`, `IMG_*`). Every
  item picked must fit one; a script with no `--@menu` is offered for anything.
- `--@column NAME` gives the panes' list a column. Right-click the list's header
  and pick `NAME (script …)` to show it, and again to take it away. The script's
  `function column(item)` is called for each item listed (the table `ferry.stat`
  gives: `name`, `path`, `size`…), and what it returns is shown (`nil`:
  nothing). It runs as a trial, so it changes nothing, and at most 20 seconds
  for a folder's items; the column stays empty after an error, which a notice
  tells.
- `--@on …` makes the script a rule (below). A script may have several.

```lua
-- Shows how many chapters each EPUB has.
--@column Chapters
function column(item)
  if item.name:lower():match("%.epub$") then
    local ok, book = pcall(ferry.epub, item.path)
    if ok then return #book:chapters() end
  end
end
```

## Rules: scripts that run by themselves

A rule runs a script when something happens: files arrive in a folder, a phone
connects, a time comes. Each `--@on` line is a rule:

| Line                                                                                                                 | Runs                                                                                                                                                                                                                                                                                                                                                                                                                                                             |
| -------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `--@on added FOLDER [PATTERN...]`                                                                                    | When files fitting a `PATTERN` (`*.pdf`; several, as `*.zip *.rar` or `"*.zip;*.rar"`; all when left out) appear in `FOLDER` or the folders in it, once they stop growing (2 seconds unchanged, so a download is finished). A folder moved in counts for its files.                                                                                                                                                                                              |
| `--@on changed FOLDER [PATTERN...]`                                                                                  | The same, and also when such a file changes.                                                                                                                                                                                                                                                                                                                                                                                                                     |
| `--@on device [NAME]`                                                                                                | When a phone or server whose name fits `NAME` connects (any, when left out).                                                                                                                                                                                                                                                                                                                                                                                     |
| `--@on daily [TIME]`                                                                                                 | Every day at `TIME` (`09:30`, `9am`, `9:30pm`, `noon`; midnight when left out), or later that day when nothing ran rules then.                                                                                                                                                                                                                                                                                                                                   |
| `--@on hourly [:MM]`, `weekdays [TIME]`, `weekends [TIME]`, `weekly [DAYS] [TIME]`, `monthly [DAY] [TIME]`, `yearly` | Shorthands for `cron`: `weekly mon,thu 6pm`, `monthly 15th 9am`. Left out, the day is Sunday or the 1st and the time midnight.                                                                                                                                                                                                                                                                                                                                   |
| `--@on cron "0 9 * * mon-fri"`                                                                                       | At the minutes a crontab schedule names, the computer's time: minute, hour, day, month and weekday, each `*`, a number, a range (`1-5`), a list (`1,15`) or a step (`*/15`); months and weekdays also by name. `@hourly`, `@daily`, `@weekly`, `@monthly` and `@yearly` too. A day and a weekday both given mean either, as in crontab. One missed while nothing ran rules runs once later, if it was in the last day; a rule turned on waits for its next time. |
| `--@on every 30m`                                                                                                    | Every 30 minutes (`2h`, `1h30m`, `hour`, `2 hours`; a plain number is minutes).                                                                                                                                                                                                                                                                                                                                                                                  |
| `--@on start`                                                                                                        | When the app starts.                                                                                                                                                                                                                                                                                                                                                                                                                                             |
| `--@on search "QUERY" [every 10m]`                                                                                   | When the search finds what it didn't find before, looked at every 10 minutes unless it says. Needs fsd. What's already there at the first look doesn't count.                                                                                                                                                                                                                                                                                                    |
| `--@on copied [FOLDER]`                                                                                              | After a copy or move into `FOLDER` (anywhere, when left out) ends.                                                                                                                                                                                                                                                                                                                                                                                               |
| `--@on deleting [FOLDER]`                                                                                            | Before files in `FOLDER` (anywhere, when left out) are deleted: the script can refuse.                                                                                                                                                                                                                                                                                                                                                                           |
| `--@on conflict`                                                                                                     | When a file copied or moved in has a name that's taken: the script can name the copy.                                                                                                                                                                                                                                                                                                                                                                            |
| `--@on removed FOLDER [PATTERN...]`                                                                                  | When files fitting a `PATTERN` go from `FOLDER`, whoever deleted them.                                                                                                                                                                                                                                                                                                                                                                                           |
| `--@on renamed FOLDER [PATTERN...]`                                                                                  | When a file or folder in `FOLDER` is renamed or moved within it.                                                                                                                                                                                                                                                                                                                                                                                                 |
| `--@on grown FOLDER 20GB`                                                                                            | When `FOLDER` comes to hold more than that.                                                                                                                                                                                                                                                                                                                                                                                                                      |
| `--@on stale FOLDER [30d] [PATTERN...]`                                                                              | Once a day, with the files not changed for that long (30 days when left out).                                                                                                                                                                                                                                                                                                                                                                                    |
| `--@on disk [mounted\|ejected] [NAME]`                                                                               | When a disk is mounted or ejected (only that one, when given; `mounted [NAME]` and `ejected [NAME]` for short).                                                                                                                                                                                                                                                                                                                                                  |
| `--@on low-space [FOLDER] [10%]`                                                                                     | When the disk of `FOLDER` (your home folder's, when left out) gets that little free (`20GB` too; 10% when left out).                                                                                                                                                                                                                                                                                                                                             |
| `--@on idle [10m]`                                                                                                   | When nobody has used the computer for 10 minutes (10 minutes when left out).                                                                                                                                                                                                                                                                                                                                                                                     |
| `--@on wake`                                                                                                         | When the computer wakes from sleep.                                                                                                                                                                                                                                                                                                                                                                                                                              |
| `--@on power [battery\|plugged]`                                                                                     | When it's plugged in or goes on battery (`battery` and `plugged` alone for short).                                                                                                                                                                                                                                                                                                                                                                               |
| `--@on network [joined\|left] [NAME]`                                                                                | When it joins or leaves a network (only that one, when given).                                                                                                                                                                                                                                                                                                                                                                                                   |
| `--@on transfer-failed`                                                                                              | When a copy or move fails or skips files.                                                                                                                                                                                                                                                                                                                                                                                                                        |
| `--@on indexed`                                                                                                      | When Ferry Service finishes indexing.                                                                                                                                                                                                                                                                                                                                                                                                                            |
| `--@on after SCRIPT`                                                                                                 | After the script `SCRIPT` ran as a rule.                                                                                                                                                                                                                                                                                                                                                                                                                         |
| `--@on opened [PATTERN...]`                                                                                          | When the preview shows a file fitting a `PATTERN` for a moment.                                                                                                                                                                                                                                                                                                                                                                                                  |
| `--@on clipboard [files\|text\|picture] [PATTERN...]`                                                                | When something is copied, in any program: files, text (`clipboard text https://*`) or a picture.                                                                                                                                                                                                                                                                                                                                                                 |
| `--@on quit`                                                                                                         | As the app quits (10 seconds for all of them).                                                                                                                                                                                                                                                                                                                                                                                                                   |

A `--@if` line holds a script's rules until it holds: `--@if power` (plugged in)
or `--@if idle 5m` (nobody using the computer for 5 minutes). Their events wait
meanwhile, and run once, together, when it does.

[Rule events](rule-events.md) tells each kind in detail: what its run gets, how
often it's looked at, and where it runs.

Folders are whole (`/Users/me/Downloads`) or start with `~`, your home folder.
Quote one with spaces: `"~/My Books"`.

### What a rule's run gets

`ferry.event` says why it runs:

| Field          | What it is                                                                             |
| -------------- | -------------------------------------------------------------------------------------- |
| `kind`         | The rule's word: `added`, `device`, `daily`…                                           |
| `rule`         | The `--@on` line, after `--@on`.                                                       |
| `paths`        | The files it's about: new, copied, found, or about to be deleted.                      |
| `folder`       | The rule's folder, or the device's top folder.                                         |
| `device`       | The device's name.                                                                     |
| `query`        | A search rule's search.                                                                |
| `name`, `from` | For `conflict`: the name that's taken, and the file being copied.                      |
| `old`          | For `renamed`: each path's old path, in the order of `paths`.                          |
| `change`       | What happened: `mounted`/`ejected`, `battery`/`plugged`, `joined`/`left`, `files`/`text`/`picture`. |
| `bytes`        | For `grown`: the folder's size; for `low-space`: the space free.                       |
| `error`        | For `transfer-failed`: what went wrong; for `after`: the first script's error, if any. |
| `after`        | For `after`: the script that ran.                                                      |
| `text`, `picture` | For `clipboard`: the text copied, or the picture's bytes (`name`: a name for it).   |

`ferry.items` are `ferry.event.paths`, on the device they're on (the computer
for schedules, with `ferry.dir` your home folder). Outside a rule, `ferry.event`
is `nil`.

Two functions answer the hooks:

| Function                | What it does                                                                                                                                  |
| ----------------------- | --------------------------------------------------------------------------------------------------------------------------------------------- |
| `ferry.refuse(why)`     | In a `deleting` rule: nothing is deleted, and `why` is said.                                                                                  |
| `ferry.rename_to(name)` | In a `conflict` rule: both files stay, the one copied in named `name` (or `name (2)` if that's taken too). Without it, the app asks as usual. |

```lua
-- Keeps the thesis from being deleted.
--@on deleting "~/Documents/Thesis"
for _, p in ipairs(ferry.event.paths) do
  if p:match("%.tex$") then ferry.refuse("The thesis's .tex files stay.") end
end
```

```lua
-- Names the copy after the folder it came from, instead of asking.
--@on conflict
local from = ferry.basename(ferry.dirname(ferry.event.from))
local stem, ext = ferry.event.name:match("^(.-)(%.[^.]*)$")
ferry.rename_to((stem or ferry.event.name) .. " from " .. from .. (ext or ""))
```

### Turning a rule on

**Settings > Scripts** lists the rules under the scripts. A rule is off until
you turn it on, and turns on only after a trial:

1. The eye button tries it: it runs as a trial, with an event made up for it (a
   folder rule gets up to three of its folder's files), and shows what it would
   do.
2. The check box turns it on. A script edited after its trial stops running
   until it's tried again, as what was tried isn't what would run.

**All rules off** holds every rule at once, and stops one running; the command
palette has it too.

### What keeps rules safe

- A rule never asks (nobody may be there): `ferry.confirm` and `ferry.ask` raise
  an error. Keep settings in `ferry.state`.
- Rules run one at a time. A rule runs at most 30 times an hour; after that it's
  held, and a notice says so, until the hour's runs are fewer. A rule stops
  after 10 minutes.
- A rule's own changes don't start rules: what it made in a folder isn't new to
  `added`.
- `deleting` and `conflict` rules run as trials, at most 10 seconds, while the
  delete or copy waits: they can't change anything (nor keep `ferry.state`). One
  that fails stops the delete, and says which rule to fix or turn off.
- Every change goes through the app and is backed up, as with any script.
- The rules' last runs are listed in **Settings > Scripts**: when, why, what
  each changed and any error. Notices tell what a run said with `ferry.notify`,
  an error, or how many files it changed.

### Rules without the app

While the app runs, it runs the rules. So does Ferry Service (fsd, which
**Settings > Search** installs), also while the app is closed: installing it
puts `ferry-rules` in its extensions folder (`extensions/rules`, beside its
config) and adds `[extensions.rules]` to its config, and fsd then starts it with
itself. **Settings > Scripts** says which of the two runs them.

- **Ferry Service run as you** (on a Mac and on Linux) runs your rules: the
  scripts and switches of **Settings > Scripts**, read again within a few
  seconds of a change there, so the app needn't ask it anything. Only one runner
  runs a rule at a time: while fsd's runs them, the app's runs only the rules
  that need the app: `device`, `copied`, `transfer-failed`, `opened`, `clipboard`
  and `quit` (it sees phones connect, does the copies and shows the preview). Its runs and
  errors are in fsd's log and in the list of runs.
- **Ferry Service run for the whole computer** (every Windows service, a system
  unit elsewhere) doesn't run anyone's own rules, as it would run them as the
  computer's account. It runs the computer's rules instead: the scripts in the
  folders its config names, which only an administrator may change (on a Mac and
  Linux, every folder up to the root and every file in them owned by root,
  writable by no one else; on Windows, inside Program Files). A folder that
  isn't is left out, and the problem shown.

  ```toml
  [extensions.rules]
  scripts = ["/Library/Ferry/rules"]   # the computer's scripts
  # folder = "/var/lib/ferry/rules"    # where its switches and runs are kept (else data_dir/rules)
  ```

  Their switches are under **This computer's rules** in **Settings > Scripts**:
  showing, trying and turning one on or off asks for an administrator each time
  (the system's password prompt), and the app passes it to fsd as
  `ferry-rules ask`. Such an fsd answers its extensions' commands only from an
  administrator, so no one else can.

A trial over fsd must finish within its 60 seconds for a command.
`ferry-rules --list` says which of your rules would run.

## When something goes wrong

A function that can't do what it's asked raises an error that says why, in plain
words ("…/a.txt is already there. Not replaced."). Uncaught, it stops the
script, and the notice shows it in red. Catch it with `pcall` to carry on:

```lua
local ok, err = pcall(ferry.create, ferry.join(ferry.dir, "notes.txt"), "hello")
if not ok then
  print("skipped: " .. err)
end
```

Changes made before an error stay made. Files a script replaced or deleted are
in **Backups** (in the sidebar), where they can be put back.

## What a script can't do

So that every change goes through the app and is backed up, scripts don't get
Lua's `io`, `os`, `package` or `debug` libraries, or `dofile` and `loadfile`
(`require` is the app's own, and reads only `.lua` files in the scripts folder;
`load` takes only text). They have `string`, `table`, `math`, `utf8` and
`coroutine`, and the basics (`pairs`, `ipairs`, `tostring`, `pcall` and so on).

- A script works on the device the pane shows. To copy between devices, use the
  app's own copy.
- One script runs at a time.
- A script may use up to 512 MB of memory.
- **Stop** ends a script within a moment. A copy under way finishes its current
  file first.

## Examples

### Number the photos picked

```lua
-- Renames the files picked to 001.jpg, 002.jpg… in the order they're shown.
for i, path in ipairs(ferry.items) do
  local ext = ferry.basename(path):match("%.[^.]+$") or ""
  local new = string.format("%03d%s", i, ext:lower())
  print(ferry.basename(path) .. " → " .. new)
  ferry.rename(path, new)
end
```

### Sort a folder by type

```lua
-- Moves each file in the folder into a folder named after its extension (JPG, PDF…).
for _, e in ipairs(ferry.list(ferry.dir)) do
  local ext = e.name:match("%.([^.]+)$")
  if not e.dir and ext then
    local to = ferry.join(ferry.dir, ext:upper())
    ferry.mkdir(to, true)
    local ok, err = pcall(ferry.move, e.path, ferry.join(to, e.name))
    if not ok then print(err) end
  end
end
```

### Back up the folder picked

```lua
-- Copies each folder picked next to itself, as "name (copy)".
for _, path in ipairs(ferry.items) do
  local to = path .. " (copy)"
  if ferry.exists(to) then
    print(ferry.basename(to) .. " is already there")
  else
    ferry.copy(path, to)
    print("copied " .. ferry.basename(path))
  end
end
```

### Write a list of what's here

```lua
-- Writes "contents.txt" in the folder: each item with its size, folders first.
local lines = {}
for _, e in ipairs(ferry.list(ferry.dir)) do
  if e.name ~= "contents.txt" then
    lines[#lines + 1] = (e.dir and "[folder] " or "") .. e.name .. (e.dir and "" or ("  " .. e.size))
  end
end
table.sort(lines)
ferry.write(ferry.join(ferry.dir, "contents.txt"), table.concat(lines, "\n") .. "\n")
print(#lines .. " items listed")
```

### Delete what isn't media, and small pictures

The full version of this one, with settings at its top (the smallest size kept,
whether sounds count, whether to go into folders inside, and a list-only mode,
which trying it turns on), is in the app's source as
`scripts/lua/delete non-media and small media.lua`.

```lua
-- Deletes files that aren't media, and pictures and videos under 500×500.
for _, e in ipairs(ferry.list(ferry.dir)) do
  if not e.dir then
    local m = ferry.media(e.path)
    local small = m and m.width and (m.width < 500 or m.height < 500)
    if not m or small then
      ferry.remove(e.path)
      print("deleted " .. e.name)
    end
  end
end
```

### Pack folders into ZIPs, then delete them

`scripts/lua/zip folders.lua` in the app's source packs each folder picked into
a ZIP next to it. It asks once whether to delete the folders afterwards, asks
for another name when a ZIP is already there, and deletes a folder only when its
ZIP has as many files in it as were packed. In short:

```lua
-- Packs each folder picked into name.zip, then deletes it (files backed up first).
local delete = ferry.confirm("Delete the folders once packed?")
for _, path in ipairs(ferry.items) do
  local n = ferry.pack(path, path .. ".zip")
  print("packed " .. ferry.basename(path) .. " (" .. n .. " files)")
  if delete then ferry.remove(path, true) end
end
```

### Convert archives to ZIPs, making their pictures smaller

`scripts/lua/convert archives to zip.lua` in the app's source turns each RAR,
7z, tar, tar.gz, tar.bz2, tar.zst, .gz or ISO picked into a ZIP beside it (a .cbr, .cb7 or
.cbt into a .cbz). It first asks how many pixels a picture may have: type one
(1600, for the longer side; 1600 shorter, 1600 width or 1600 height for another)
and the JPEG, PNG, GIF, WebP and BMP pictures inside that are bigger are made
smaller, ZIPs and CBZs picked included (into "name (smaller).zip"); leave it
empty to copy everything as it is. The shrinking is the module
`scripts/lua/lib/pictures.lua`, which `resize pictures.lua` shares (copy the
`lib` folder too). It asks once whether to delete the originals, asks for
another name when a ZIP is already there, and skips an archive of more than
5,000 files and folders, as a script lists only that many. The core of it:

```lua
local from = ferry.items[1]
local zip = ferry.new_zip(from:gsub("%.rar$", "") .. ".zip")
for _, e in ipairs(ferry.zip(from)) do
  if not e.dir then
    local data = ferry.unzip(from, e.name)
    -- A JPEG stays a JPEG, so its name fits. The script also renames pictures that change format.
    if e.name:lower():match("%.jpe?g$") then data = ferry.resize(data, 1600) or data end
    zip:add(e.name, data)
  end
end
print(zip:close() .. " files")
```

### Shrink the archives that land in Downloads

`scripts/lua/shrink downloaded archives.lua` is a rule: once tried and turned on
in **Settings > Scripts**, each ZIP, CBZ, RAR, CBR or 7z that appears in
`~/Downloads` has its pictures made at most 2560 pixels on their longer side
(`SIDE` at its top), with `lib/pictures.lua`. The archive becomes a ZIP of the
same name (a CBZ for a comic; a RAR's gets `.zip`), its original deleted and
backed up once the ZIP holds every file (`KEEP_ORIGINALS = true` keeps both, the
new one as "name (smaller).zip"). One whose pictures all fit is left alone. It
runs where the rules run: in the app, or in Ferry Service while the app is
closed.

### Make pictures smaller

`scripts/lua/resize pictures.lua` in the app's source makes the pictures picked
smaller, or those in the folders picked, or in the pane's folder when nothing is
picked. It asks for the size as the script above does (`1600`, `1600 shorter`,
`1200 width`, `900 height`), then, when there are folders inside, whether to do
their pictures too, and whether to replace the pictures (each backed up first)
or put the smaller ones in a `resized` folder beside them. Pictures that fit
already are left alone. It takes its resizing from `lib/pictures.lua` with
`require("pictures")`:

```lua
local pictures = require("pictures")
local size = pictures.parse("1200 width") -- {side = 1200, by = "width"}
for _, path in ipairs(ferry.items) do
  local name, data, smaller = pictures.shrink(ferry.basename(path), ferry.read(path), size)
  -- A JPEG stays a JPEG, so its name doesn't change; the script handles those that do.
  if smaller and name == ferry.basename(path) then ferry.write(path, data) end
end
```

### Index ZIPs and CBZs into a database

`scripts/lua/index cbz.lua` in the app's source puts every ZIP and CBZ in the
folders picked (and the folders inside them), or in the pane's folder, into an
SQLite database, which it asks for (`archives.sqlite` there unless another is
typed) and makes when it isn't there. Each archive is a row of `archives`: its
size, date, how many files and pictures it holds, their size unpacked, and the
title, author, series and number its ComicInfo.xml or info.yaml gives. Each file
in it is a row of `entries` (an archive's first 5,000). Run again, it reads only
the archives that are new or changed and takes out the ones gone. Open the
database in the Databases view to search it:

```sql
SELECT a.path, e.name, e.size FROM entries e JOIN archives a ON a.id = e.archive_id
WHERE e.name LIKE '%.pdf' ORDER BY e.size DESC;
```

It reads ComicInfo.xml and info.yaml with `lib/comics.lua`, which
`rename cbz.lua` shares: `require("comics").info(path)` gives
`{title, author, series, number, from}`, or `nil` and why.

### Clear out empty folders

```lua
-- Deletes the empty folders inside the folder, however deep.
local function sweep(dir)
  local left = 0
  for _, e in ipairs(ferry.list(dir)) do
    if e.dir and sweep(e.path) == 0 then
      ferry.remove(e.path)
      print("removed " .. e.path)
    else
      left = left + 1
    end
  end
  return left
end
sweep(ferry.dir)
```
