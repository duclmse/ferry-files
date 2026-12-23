# File indexes as databases

Ferry's database driver for fsd's file index (`index.fsid`) and Everything file
lists (`.efu`, which Ferry, `fs` and Everything export). It's part of the app
(`crates/ferry-ui/src/db/fsid.rs`). It reads the file itself, so fsd needn't be
running, and never changes it. What the file is comes from how it starts, not
its name.

- `files`: a row per indexed file and folder.
- `extensions` (a view): files and bytes for each extension.
- `meta`: what fsd keeps with the index (last crawl, change-log position); for a
  list, why the first row left out was.
- `header`: the file's version, sizes and number of entries; for a list, how
  many rows were left out (`skipped_rows`), as their numbers can't be read.

The query box and the filter take SQLite's SQL, one statement at a time, reading
only:

```sql
SELECT path, size FROM files WHERE kind = 'file' ORDER BY size DESC LIMIT 50;
SELECT folder, count(*), sum(size) FROM files GROUP BY folder ORDER BY 3 DESC;
```

| Column                      | What it is                                                                                            |
| --------------------------- | ----------------------------------------------------------------------------------------------------- |
| `id`                        | The entry's number in this file; another save of the index may number it anew                         |
| `path`, `name`, `folder`    | The full path, its name and the folder (or archive) it's in                                           |
| `extension`                 | NULL when there's none                                                                                |
| `kind`                      | `file`, `folder` or `link`                                                                            |
| `size`                      | Bytes; NULL when a list doesn't give it                                                               |
| `modified`, `changed`       | UTC, `2026-12-16 03:46:33`; `changed` is the creation time on Windows and in lists; NULL when unknown |
| `hidden`, `content_indexed` | 0 or 1                                                                                                |
| `archive`                   | The archive an entry is inside, else NULL                                                             |
| `attributes`                | fsd's attribute bits (`fs_protocol::attrib`)                                                          |
| `generation`                | The crawl that last saw it; 0 for none                                                                |

A list has no `archive`, `content_indexed` or `generation` (NULL, 0 and 0), and
its Windows attribute bits are turned into fsd's. Folders have the size the list
gives, if any; in an index they have 0.

The file is read when the connection opens, and stays as it was then: connect
again to see what fsd has saved since (every 5 minutes, unless set otherwise).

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

- Read only what they're about: `folder = …`, `path = …`, `id = …`, and `path`
  or `folder` `LIKE '/a/b/%'` or `GLOB '/a/b/*'` (up to the first wildcard, when
  that's less than about an eighth of the index).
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

- Passed on to fsd, which reads only what they're about: `folder = …`,
  `path = …`, `path` or `folder` `LIKE '/a/b/%'` or `GLOB '/a/b/*'` (up to the
  folder before the first wildcard), `name = …`, `extension = …` (lowercase),
  `kind = 'file'` or `'folder'`, and `size` compared with a number. fsd may send
  rows that don't match, never fewer; SQLite checks each again. A value fsd's
  syntax can't say exactly (wildcards, quotes, `:` in a name) isn't passed on,
  and the query reads every entry.
- `id`, `content_indexed` and `generation` are NULL: fsd's entry numbers change
  as it reuses them.
- `header` holds fsd's counts (`Stats`), and the row count shown for `files` is
  their sum, which its crawls counted, not an exact count this moment.
- What it can't see, it doesn't: other users' home folders are left out for
  anyone else, as in searches. It needs an fsd that speaks IPC version 15 or
  later.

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

Double-click the file, or add a connection of the kind "File index (.fsid,
.efu)" and choose it. `fsd export-index` makes a copy of an index; the one of
the fsd that Ferry installed is `fsd/index/index.fsid` in Ferry's data folder. A
`ferry-db-fsid` left in the drivers folder from when this was an extension isn't
used, and can be deleted.

## Tests

```sh
cd crates/ferry-ui   # or -p ferry-ui at the root
cargo test fsid
FERRY_TEST_CSV=/path/to/big.csv cargo test --release a_big_delimited_file -- --ignored --nocapture
FERRY_FSD_IPC=/scratch/fsd.sock FERRY_FSD_DIR=/scratch/files cargo test the_live_index_answers_sql -- --ignored   # a scratch fsd watching a.txt and inner/b.md ("bb")
FERRY_TEST_FSID=/path/to/index.fsid cargo test --release real_index -- --ignored --nocapture   # and kept_copy_of_an_index_fsd_wrote
```
