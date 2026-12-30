# File indexes as databases

Ferry's database driver for fsd's file index (`index.fsid`) and Everything file
lists (`.efu`, which Ferry, `fs` and Everything export). It's part of the app
(`crates/ferry-ui/src/db/fsid.rs`). It reads the file itself, so fsd needn't be
running. It never changes an index; a list's rows can be changed
([Changing a list](#changing-a-list)). What the file is comes from how it starts, not
its name. The two are connection types of their own, "Ferry index (.fsid)" and
"Everything file list (.efu)", each opening only its own kind.

- `files`: a row per indexed file and folder.
- `extensions` (a view, not for a list): files and bytes for each extension.
- `meta`: what fsd keeps with the index (last crawl, change-log position); for a
  list, why the first row left out was.
- `header`: the file's version, sizes and number of entries; for a list, how
  many rows were left out (`skipped_rows`), as their numbers can't be read.

The query box and the filter take SQLite's SQL, one statement at a time (only
reading, but for a list opened for changes):

```sql
SELECT path, name, size FROM files WHERE kind = 'file' ORDER BY size DESC LIMIT 50;
SELECT path, count(*), sum(size) FROM files GROUP BY path ORDER BY 3 DESC;
SELECT name WHERE name LIKE '%report%';
```

A `SELECT` that names columns without a `FROM` asks `files` (delimited text's
own table there), as the last one does (`fsid/from.rs`). `LIKE` without a `%`
matches only the whole name.

An index's `files`:

| Column                      | What it is                                                                                            |
| --------------------------- | ----------------------------------------------------------------------------------------------------- |
| `id`                        | The entry's number in this file; another save of the index may number it anew                         |
| `path`, `name`              | The folder (or archive) it's in, and its name                                                         |
| `extension`                 | NULL when there's none                                                                                |
| `kind`                      | `file`, `folder` or `link`                                                                            |
| `size`                      | Bytes; 0 for a folder                                                                                 |
| `modified`, `changed`       | UTC, `2026-12-16 03:46:33`; `changed` is the creation time (in an index an older fsd made on a Mac or Linux, when the details last changed); NULL when unknown |
| `hidden`, `content_indexed` | 0 or 1                                                                                                |
| `archive`                   | The archive an entry is inside, else NULL                                                             |
| `attributes`                | fsd's attribute bits (`fs_protocol::attrib`)                                                          |
| `generation`                | The crawl that last saw it; 0 for none                                                                |

Two more columns aren't shown, nor in `SELECT *`, but can be named in a query:
`full_path`, the path and name together, and `folder`, the same as `path`.

A list's `files` has the columns of an `.efu` file, under their names there:

| Column                          | What it is                                       |
| ------------------------------- | ------------------------------------------------ |
| `Filename`                      | The full path                                    |
| `Size`                          | Bytes                                            |
| `Date Modified`, `Date Created` | UTC, `2026-12-16 03:46:33` (the file has ticks)  |
| `Attributes`                    | Windows' attribute bits, as the file gives them  |

What the list doesn't give is NULL. A name with a space is written in double
quotes: `SELECT Filename WHERE "Date Modified" > '2026'`.

The file is read when the connection opens, and stays as it was then: connect
again to see what fsd has saved since (every 5 minutes, unless set otherwise).

## Changing a list

With "Allow changes" on (the lock in the bar, or the connection's form), a
list's `files` takes `INSERT`, `UPDATE` and `DELETE` from the query box, and its
rows can be edited and deleted in the grid (`db/fsid/editing.rs`). The other
tables stay read-only, as does a list in an archive or on another device, which
is read from a copy. Add row puts an `INSERT` in the query box, as a row needs a
`Filename`.

```sql
UPDATE files SET Filename = replace(Filename, 'D:\', 'E:\');
DELETE FROM files WHERE Filename LIKE '%\Thumbs.db';
```

- Each statement, or change in the grid, is saved whole or not at all, through
  `Device::write`, which backs the list up. Only the fields changed are written
  anew (`fs_protocol::efu::edit`): a date left alone keeps its ticks, and rows
  that can't be read stay.
- If another program changed the file since it was opened, nothing is saved.
- `Size` and `Attributes` are whole numbers, dates are UTC as they're shown (the
  time may be left out) and from 1601 on. Empty is NULL, but not for a
  `Filename`.
- `RETURNING` isn't supported, nor is `BEGIN`: each statement is its own.
- A save writes the whole list and reads it again, so on a big list each one
  takes as long as opening it and more. One statement for many rows is quicker
  than many statements.

An index isn't changed: it's fsd's own record of the disk. A running fsd saves
over the file, and its crawls would undo an edit. To change a list's index, change
the list and convert it again.

## How it's read

An index fsd saved as version 6 is read where it is: it's cut into blocks
compressed on their own, and opening it reads only its table of them, in a few
milliseconds. Each query then decompresses the blocks it needs, with a few MB of
them kept in memory (`db/fsid/index/disk.rs`). It has a record of one size for
each entry and links from a folder to what's in it, as fsd has in memory, so a
query walks down from the top only into the folders on its way.

An index of version 5 (an older fsd) and a list can't be searched where they
are: one is a single compressed stream, which only reads from its start, the
other text. So they're unpacked once, as they're read, into a temporary file
with no name, laid out the same way and gone when the connection closes.

- Read only what they're about: `path = …`, `full_path = …`, `id = …`, and
  `path` or `full_path` `LIKE '/a/b/%'` or `GLOB '/a/b/*'` (up to the first
  wildcard, when that's less than about an eighth of the index).
- Read every entry: all else, such as conditions on names, sizes and dates.
- A list has no links between folders and files, so its queries read every
  entry. Opening one still holds all of it in memory for a moment, several times
  its size.

An index of 980,000 entries (16 MB) opens in 0.24 s, its copy takes 105 MB of
disk, and reading it 9 MB of memory, then 10 to 30 MB in queries; what's in one
folder takes 3 to 15 ms, and reading every entry 0.2 to 1.5 s (on an M-series
Mac). Sorting or grouping much takes SQLite's own memory on top.

### Keeping the unpacked copy

The pin over a version 5 index or a list on the computer keeps its unpacked copy
in Ferry's cache (`indexes/` in the system's cache folder,
`db/fsid/index/kept.rs`), so the next open reads it where it is instead of
unpacking the file again. The pin again deletes it. The copy names the file it
came from, with its size and modified time: when they change (fsd saves its
index every few minutes), the next open unpacks the file again and keeps the new
copy in place of the old. A copy that is damaged or of another Ferry is made
again the same way. There is one copy per path; its name is the path's hash.

An index of 1,124,000 entries (18 MB) unpacks in 0.26 s; its kept copy (120 MB)
takes 0.07 s to write and opens in 1.3 ms (release build, M-series Mac). What it
costs is the disk: about 7 times the file. A version 6 index has no pin: it
opens in 2 to 4 ms as it is. A scan of every entry takes about 1.15 times as
long as of an unpacked copy (0.93 s against 0.80 s for that index), and a random
path 2.5 times (45 µs against 17 µs), as its blocks are decompressed on the way;
walks to folders are faster (0.33 s against 0.9 s for 1,115), as the entries
with no folder are kept after the first.

## The running fsd's index

A connection of the kind "This computer's index (Ferry Service)" reads the
running fsd's own index, as it is at each query, with nothing copied or unpacked
(`db/fsid/live.rs`, ferry-core's `fsd/rows.rs`). It has the same tables; `files`
is read through fsd's IPC (`Rows`), a page of 4,000 entries at a time in the
index's order, so a query that stops early asks for no more.

- Passed on to fsd, which reads only what they're about: `path = …`,
  `full_path = …`, `path` or `full_path` `LIKE '/a/b/%'` or `GLOB '/a/b/*'` (up
  to the folder before the first wildcard), `name = …`, `extension = …`
  (lowercase), `kind = 'file'` or `'folder'`, and `size` compared with a number.
  fsd may send rows that don't match, never fewer; SQLite checks each again. A
  value fsd's syntax can't say exactly (wildcards, quotes, `:` in a name) isn't
  passed on, and the query reads every entry.
- `id`, `content_indexed` and `generation` are NULL: fsd's entry numbers change
  as it reuses them.
- `header` holds fsd's counts (`Stats`), and the row count shown for `files` is
  their sum, which its crawls counted, not an exact count this moment.
- What it can't see, it doesn't: other users' home folders are left out for
  anyone else, as in searches. It needs an fsd that speaks IPC version 15 or
  later.

## A list made an index

Convert to Ferry index (.fsid), in a list's right-click menu, writes `x.fsid`
beside `x.efu` (`x (2).fsid` when that's taken), in version 6
(`db/fsid/index/convert.rs`). The list stays. An index has no "not known": a
size or date the list doesn't give is 0. A path listed twice is one entry, as
its last row says. Rows that can't be read are left out, and counted when it's
done. A folder the list has no row for gets no entry.

## In the preview

The preview shows a `.fsid` or `.efu` file as a tree: name, size and date
changed, folders opened in place. Its entries are only listed; none opens. Its
Open in Databases button is for queries. `db/fsid/index/tree.rs` reads every
entry once to find what's in which folder, keeping 8 bytes for each, and makes a
folder's rows when it's opened. Before that's done, a big one shows what's known
at once: a version 6 `.fsid` the folders as it links them itself, without some of
what fsd met before its folder, and an `.efu` its first megabyte. The whole
tree then takes its place, with the same folders open and the same rows in view.
A version 5 `.fsid` still has to be unpacked first. A folder that has no entry
of its own (all of them, in a list of files alone) is made up from the paths,
and an open one with only a folder in it is on that one's row. Windows paths part at `\` (`C:\`, `\\server\share`),
others at `/`, whichever computer reads them. An index on another device is
copied to this computer to be read, up to 64 MB.

## Delimited text

A `.csv`, `.tsv`, `.tab` or `.psv` file opens the same way, as one table named
after the file (`2024 sales.csv` is `t2024_sales`), from the preview's Open in
Databases (Open still edits it as text) or a connection of the kind "Delimited
text (.csv, .tsv)" (`db/fsid/delimited.rs`). Each query reads the file from its
start a line at a time, so a file of any size is never held whole; nothing is
passed down, as there is no index to use.

Its first 1,000 records say the rest:

- The separator: tab for `.tsv` and `.tab`, `|` for `.psv`, and for `.csv` the
  one of comma, semicolon and tab found most steadily on its first lines.
- Whether the first record names the columns: yes unless one of its fields is a
  number. Otherwise the columns are `column1`, `column2`…; an empty or repeated
  name gets the same, or a `_2`.
- Each column's type: INTEGER or REAL when every value read is one, else TEXT. A
  value starting with 0 (`02134`) makes the column TEXT, as it's a code; a later
  value that isn't of its column's type stays text.
- An empty field is NULL; a record's fields past the columns are left out.

Fields are split as RFC 4180 says, and text that isn't UTF-8 reads as U+FFFD.

A CSV of 2,000,000 records (100 MB) opens in 3 ms; counting its rows takes 1.0
s, and grouping them 1.5 s (release build, M-series Mac).

## The file's format

It reads versions 6 and 5 of the index's format
([index-fsid-format.md](fs/reference/index-fsid-format.md)). A change to the
format there needs one in `db/fsid/index.rs`.

## Use

Double-click the file, or add a connection of the kind "Ferry index (.fsid)" or
"Everything file list (.efu)" and choose it. A list's connection kept from when
both were one type becomes the second, by its file's name. `fsd export-index`
makes a copy of an index; the one of the fsd that Ferry installed is
`fsd/index/index.fsid` in Ferry's data folder. A `ferry-db-fsid` left in the
drivers folder from when this was an extension isn't used, and can be deleted.

## Tests

```sh
cd crates/ferry-ui   # or -p ferry-ui at the root
cargo test fsid
FERRY_TEST_CSV=/path/to/big.csv cargo test --release a_big_delimited_file -- --ignored --nocapture
FERRY_FSD_IPC=/scratch/fsd.sock FERRY_FSD_DIR=/scratch/files cargo test the_live_index_answers_sql -- --ignored   # a scratch fsd watching a.txt and inner/b.md ("bb")
FERRY_TEST_FSID=/path/to/index.fsid cargo test --release real_index -- --ignored --nocapture   # and kept_copy_of_an_index_fsd_wrote
```
