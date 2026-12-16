# ferry-db-fsid

A Ferry database driver for fsd's file index (`index.fsid`) and Everything file
lists (`.efu`, which Ferry, `fs` and Everything export), built on
[ferry-db-protocol](../ferry-db-protocol/README.md). It reads the file itself,
so fsd needn't be running, and never changes it. What the file is comes from how
it starts, not its name.

- `files`: a row per indexed file and folder.
- `extensions` (a view): files and bytes for each extension.
- `meta`: what fsd keeps with the index (last crawl, change-log position); for a
  list, why the first row left out was.
- `header`: the file's version, sizes and number of entries; for a list, how many
  rows were left out (`skipped_rows`), as their numbers can't be read.

The query box and the filter take SQLite's SQL, one statement at a time, reading
only:

```sql
SELECT path, size FROM files WHERE kind = 'file' ORDER BY size DESC LIMIT 50;
SELECT folder, count(*), sum(size) FROM files GROUP BY folder ORDER BY 3 DESC;
```

| Column                        | What it is                                                                     |
| ----------------------------- | ------------------------------------------------------------------------------ |
| `id`                          | The entry's number in this file; another save of the index may number it anew  |
| `path`, `name`, `folder`      | The full path, its name and the folder (or archive) it's in                    |
| `extension`                   | NULL when there's none                                                         |
| `kind`                        | `file`, `folder` or `link`                                                     |
| `size`                        | Bytes; NULL when a list doesn't give it                                        |
| `modified`, `changed`         | UTC, `2026-12-16 03:46:33`; `changed` is the creation time on Windows and in lists; NULL when unknown |
| `hidden`, `content_indexed`   | 0 or 1                                                                         |
| `archive`                     | The archive an entry is inside, else NULL                                      |
| `attributes`                  | fsd's attribute bits (`fs_protocol::attrib`)                                   |
| `generation`                  | The crawl that last saw it; 0 for none                                         |

A list has no `archive`, `content_indexed` or `generation` (NULL, 0 and 0), and
its Windows attribute bits are turned into fsd's. Folders have the size the list
gives, if any; in an index they have 0.

The file is read when the connection opens, and stays as it was then: connect
again to see what fsd has saved since (every 5 minutes, unless set otherwise).

## How it's read

Neither kind of file can be searched where it is: an index is one compressed
stream, which only reads from its start. So it's unpacked once, as it's read, into
a temporary file with no name, gone when the connection closes
(`src/index/disk.rs`). Each query then reads the ranges of it that it needs, with
a few MB of them kept in memory. The copy has a record of one size for each entry
and links from a folder to what's in it, as fsd has in memory, so a query walks
down from the top only into the folders on its way.

- Read only what they're about: `folder = …`, `path = …`, `id = …`, and `path` or
  `folder` `LIKE '/a/b/%'` or `GLOB '/a/b/*'` (up to the first wildcard, when
  that's less than about an eighth of the index).
- Read every entry: all else, such as conditions on names, sizes and dates.
- A list has no links between folders and files, so its queries read every entry.
  Opening one still holds all of it in memory for a moment, several times its
  size.

An index of 980,000 entries (16 MB) opens in 0.24 s, its copy takes 105 MB of
disk, and the driver 9 MB of memory, then 10 to 30 MB in queries; what's in one
folder takes 3 to 15 ms, and reading every entry 0.2 to 1.5 s (on an M-series Mac).
Sorting or grouping much takes SQLite's own memory on top.

## The file's format

It reads version 5 of the index's format
([index-fsid-format.md](../../docs/fs/reference/index-fsid-format.md)). A change
to the format there needs one in `src/index.rs`.

## Use

```sh
cargo build --release -p ferry-db-fsid
```

Copy `target/release/ferry-db-fsid` into Ferry's drivers folder (Settings >
Databases) and turn it on there. Then add a connection of the kind "File index
(.fsid, .efu)" and choose the file. `fsd export-index` makes a copy of an index; the one of the
fsd that Ferry installed is `fsd/index/index.fsid` in Ferry's data folder.

## Tests

```sh
cargo test -p ferry-db-fsid
FERRY_TEST_FSID=/path/to/index.fsid cargo test --release -p ferry-db-fsid --test real_index -- --ignored --nocapture
```
