# `index.fsid` file format

`index.fsid` is the on-disk snapshot of the memory store, fsd's file index. It
lives at `<data_dir>/index.fsid`; how the store is laid out in memory is
[memory-layout.md](memory-layout.md). fsd writes **version 6**: the path tails,
the entries and their links, each cut into blocks compressed on their own, so a
reader can open the file in microseconds and read only the blocks it needs. fsd
still loads [version 5](#version-5), one zstd frame, and saves it as version 6
the next time; a file of any other version is refused, and fsd crawls again.

Source of truth: `crates/fs-daemon/src/store/memory_store/` (`blocks.rs` for
version 6, `crud.rs` for the header and version 5's, `snapshot.rs` for the small
tables, `state.rs` for entries). Ferry's database driver for it,
`crates/ferry-ui/src/db/fsid/index.rs` and `index/disk.rs`, reads both versions
too, and `index/convert.rs` there writes version 6 from an `.efu` file list:
change them with it.

## Layout

```
offset   size   field
0        64     header
64              tails     part 0: blocks
                records   part 1: blocks
                firsts    part 2: blocks
                small     part 3: one block
table_at        table: where each part's blocks are
```

## Header

Fixed-width integers, little-endian.

| Offset | Size | Field            | Type  | Value                                    |
| -----: | ---: | ---------------- | ----- | ---------------------------------------- |
|      0 |    4 | `magic`          | bytes | `FSID` (`46 53 49 44`)                   |
|      4 |    2 | `version`        | u16   | `6`                                      |
|      6 |    2 |                  | u16   | `0`                                      |
|      8 |    8 | `usn_checkpoint` | u64   | Legacy, see below                        |
|     16 |    8 | `count`          | u64   | Entries, ghosts included                 |
|     24 |    8 | `live`           | u64   | Entries that aren't ghosts               |
|     32 |    8 | `table_at`       | u64   | Where the table starts                   |
|     40 |    8 | `table_len`      | u64   | Its length; `table_at + table_len` = end |
|     48 |   16 |                  |       | Zero                                     |

`usn_checkpoint` is still read and written, but nothing sets it, so it is `0` in
practice. The real change-log position is the `journal_position` key in `meta`.

## Parts and blocks

Each part is a run of bytes (its raw length), cut into blocks of one size (the
last may be shorter), each compressed alone with zstd at level 3. Blocks follow
each other with no gaps, the parts in order from offset 64, and the table
follows the last block.

| Part | Holds                                          | Block            | Width |
| ---: | ---------------------------------------------- | ---------------- | ----: |
|    0 | `tails`: every entry's tail, in entry order    | 16 KiB           |     1 |
|    1 | `records`: one [72-byte record](#records) each | 16,344 B (227)   |    72 |
|    2 | `firsts`: `count + 1` u32 values               | 16 KiB           |     4 |
|    3 | `small`: the [small tables](#the-small-tables) | its whole length |     1 |

A block with a width above 1 is stored **shuffled**: byte 0 of every value, then
byte 1 of every value, and so on, which compresses like columns. Byte `j` of
value `v` is at `j * values + v`, so a reader can take a field without
unshuffling the block. Sizes are read from the table, not assumed: a records
block holds whole records, so record `i` is in block `i / (block / 72)`.

### The table

Unsigned LEB128 varints:

```
part count (4)
for each part, in order:
  id  raw_len  block  width  block_count
  block_count x compressed length
```

A block's offset is 64 plus the compressed lengths before it, across parts.
`block_count` is `ceil(raw_len / block)`.

## Records

Little-endian, 72 bytes each, the [entry fields](#entry-fields) without
`indexed_at` and with the entry's next sibling:

| Offset | Size | Field                     |
| -----: | ---: | ------------------------- |
|      0 |    8 | `tail_off`                |
|      8 |    8 | `size`                    |
|     16 |    8 | `mtime` (i64)             |
|     24 |    8 | `ctime` (i64)             |
|     32 |    4 | `tail_len`                |
|     36 |    4 | `parent`                  |
|     40 |    4 | `name_off`                |
|     44 |    4 | `archive_len`             |
|     48 |    4 | `ext`                     |
|     52 |    4 | `attrib`                  |
|     56 |    4 | `generation`              |
|     60 |    4 | `flags` (in the low byte) |
|     64 |    4 | `next`                    |
|     68 |    4 | Zero                      |

`tail_off` is the tail's offset in the `tails` part. fsd writes the tails in
entry order with no gaps, but readers must use `tail_off`.

### Links

A folder's entries (those whose `parent` is it) form a list: `firsts[i]` is
entry `i`'s first, and each entry's `next` the one after it, in entry order;
`0xFFFFFFFF` ends a list and means none. `firsts[count]` starts the list of the
entries with no parent. So a reader lists a folder, or walks down to a path,
without an index of its own. fsd builds its own links again on load and doesn't
read these.

fsd numbers the entries it saves folder by folder: a folder's entries together,
then the subtree of each in turn. A list and a subtree are then each one run of
blocks, where numbering by creation spread one folder over a third of them, and
a reader pays a decompression for each block it touches. Parents still come
before their entries.

## Entry fields

One entry per indexed file, directory, archive member or ghost. An entry's
**number** is its zero-based position among the records.

|   # | Field         | Type | Meaning                                                                  |
| --: | ------------- | ---- | ------------------------------------------------------------------------ |
|   1 | `tail_off`    | u64  | Byte offset of the tail in `arena`                                       |
|   2 | `tail_len`    | u32  | Byte length of the tail                                                  |
|   3 | `parent`      | u32  | Entry this path extends; `0xFFFFFFFF` (`NO_PARENT`) if the tail is whole |
|   4 | `name_off`    | u32  | Byte offset of the file name within the tail                             |
|   5 | `archive_len` | u32  | Length of the archive-path prefix of the full path; 0 if none            |
|   6 | `ext`         | u32  | 1-based index into `exts`; 0 = no extension                              |
|   7 | `size`        | u64  | Size in bytes                                                            |
|   8 | `mtime`       | i64  | Modification time, Unix seconds                                          |
|   9 | `ctime`       | i64  | Unix seconds: inode change time on Unix, creation time on Windows        |
|  10 | `indexed_at`  | i64  | When the entry was indexed, Unix seconds                                 |
|  11 | `attrib`      | u32  | `ATTRIB_*` bitmask (`store/mod.rs`)                                      |
|  12 | `flags`       | u8   | See below                                                                |
|  13 | `generation`  | u32  | Crawl that last saw the entry; 0 = never tagged by a crawl               |

### Flags

| Bit | Mask | Name        | Meaning                                                   |
| --: | ---: | ----------- | --------------------------------------------------------- |
|   0 |    1 | `F_DIR`     | Directory                                                 |
|   1 |    2 | `F_HIDDEN`  | Hidden                                                    |
|   2 |    4 | `F_SYMLINK` | Symbolic link                                             |
|   3 |    8 | `F_CONTENT` | Content has been indexed                                  |
|   4 |   16 | `F_EXTRA`   | Has a row in `extra`; readers ignore the row without this |
|   5 |   32 | `F_DEAD`    | Ghost: removed, kept only so descendants' paths resolve   |

Bits 6 and 7 are unused and written as zero.

### Rebuilding a path

Walk `parent` links to the root and concatenate the tails, root first:

```
path(i) = (parent == NO_PARENT ? "" : path(parent)) + arena[tail_off .. tail_off + tail_len]
```

A tail is one of:

- `/name` (or `\name`), for a child of an indexed directory.
- `!/inner`, for an archive's top-level member whose parent is the archive.
- The whole path, when the parent was not indexed yet. `parent` is then
  `NO_PARENT`.

Virtual archive paths use `!/` as the separator, for example
`/data/a.zip!/in/c.txt`.

### Derived fields

- **Name:** `extra.name` if present, otherwise the tail from `name_off` to its
  end. `name_off == tail_len` means an empty name.
- **Extension:** `exts[ext - 1]`, or none when `ext` is 0.
- **Archive path:** the first `archive_len` bytes of the full path, otherwise
  `extra.archive_path`.

### Ghosts

When an entry is removed while others still extend it, it stays as a ghost with
`flags == F_DEAD` and `generation == 0`. Its other fields are stale and it has
no `extra` row. Saving drops every dead entry that no live entry extends and
numbers the rest [folder by folder](#links). Ghosts must not be returned as
results, but their tails still count when rebuilding paths.

## The small tables

The `small` part is the [postcard](https://postcard.jamesmunns.com/wire-format)
encoding of the tables below, in order: `exts`, `extra`, `meta`, `crawl_gen`.

| Type          | Encoding                                                  |
| ------------- | --------------------------------------------------------- |
| `u8`          | One raw byte                                              |
| `u32`, `u64`  | Unsigned LEB128 varint (at most 5 and 10 bytes)           |
| `i64`         | Zigzag `(n << 1) ^ (n >> 63)`, then as an unsigned varint |
| `string`      | varint byte length, then UTF-8 bytes                      |
| `seq<T>`      | varint element count, then the elements                   |
| `Option<T>`   | `00` for none; `01` followed by `T` for some              |
| tuple, struct | Fields in order, with no framing                          |

### `exts`

The extension strings that `Entry.ext` indexes. Order has no meaning.

### `extra`

`(entry number, Extra)` pairs, sorted by entry number, for fields that are rare
or do not fit the path layout. `Extra` fields in order:

| Field          | Type             | Used for                                           |
| -------------- | ---------------- | -------------------------------------------------- |
| `id`           | `Option<i64>`    | Record id, if one was assigned                     |
| `tantivy_id`   | `Option<string>` | Document id in the full-text index                 |
| `name`         | `Option<string>` | Name that is not a suffix of the tail              |
| `archive_path` | `Option<string>` | Archive path that is not a `!/` prefix of the path |

### `meta`

String key/value pairs, sorted by key. Keys `fsd` uses:

| Key                | Value                                                     |
| ------------------ | --------------------------------------------------------- |
| `last_crawl_time`  | Unix seconds, in decimal. Its absence forces a full crawl |
| `total_files`      | Count from the last crawl, in decimal                     |
| `journal_position` | JSON [`Position`](#journal_position)                      |

Readers must keep keys they do not recognise.

#### `journal_position`

```json
{
  "event_id": 748574341,
  "roots": [["/data/watch", "96633AD9-2030-4FB7-9335-CDC24FE7821E"]],
  "usn": [{"...": "Windows only, omitted when empty"}]
}
```

`event_id` is the FSEvents event id on macOS and wall-clock time on Linux and
Windows. `roots` pairs each watch root with the identity of its volume's change
log; if the list differs from the current one, replay is not trusted.

### `crawl_gen`

Counter of crawls. An entry whose `generation` is behind it was not seen by the
latest crawl.

## Validity

A reader must reject the file if any of these hold. `fsd` then logs a warning,
starts with an empty index and crawls again.

| Check                                                                          |
| ------------------------------------------------------------------------------ |
| File shorter than the header, or `magic` is wrong                              |
| `version` is not one the reader supports                                       |
| `table_at + table_len` isn't the file's length                                 |
| The table's parts aren't 0 to 3 in order, or have another width                |
| A block count isn't `ceil(raw_len / block)`, or a block is past the table      |
| The last block doesn't end where the table starts, or the table goes on        |
| A block doesn't decompress to its length                                       |
| `records`' raw length isn't `count x 72`, or `firsts`' isn't `(count + 1) x 4` |
| `tails` isn't valid UTF-8                                                      |
| A tail runs past `tails`                                                       |
| `parent != NO_PARENT` and `parent >= ` the entry's own number                  |
| `ext > exts.len`, or an `extra` key is not a valid entry number                |

fsd checks all of these when it loads the file, except `firsts`' length and
blocks, which it doesn't read; it also refuses a `name_off` that is past the
tail or inside a character, two entries with the same path, and a `count` of
`0xFFFFFFFF` or more. Ferry reads blocks as queries need them, so it checks what
it reads as it reads it: a tail inside `tails`, a parent before its entry, a
list's `next` after the entry and a folder's first entry after the folder (so a
damaged file can't make a walk go round), and fails the query that meets the
damage.

The `parent` rule guarantees a walk terminates and that one pass in entry order
can resolve every parent. `archive_len` is not validated on load, so readers
must bounds-check it.

## Writing

1. Copy the index's arrays in memory (36 bytes an entry, its tail and any side
   row: about 120 bytes an entry for one Mac's index, freed after the write), so
   searches and changes wait only for the copy.
2. Number the entries to save: every ghost that no live entry extends is left
   out, with its tail and `extra` row, and the rest go
   [folder by folder](#links). `extra` keeps only the rows a file needs
   (`Extra::on_wire`); `meta` is sorted.
3. Write `<data_dir>/index.fsid.tmp`: 64 zero bytes, then each part's blocks, 64
   at a time made and compressed in parallel (packing records costs more than
   compressing them), then the table.
4. Seek back, write the header, and `fsync`.
5. Rename over `index.fsid`.

A crash at any point leaves the previous snapshot intact. `fsd` saves on clean
shutdown and, when no crawl is running, every `store.snapshot_interval_secs`
(default 300; 0 disables it) after 10,000 entries changed, or an hour after
fewer. The change-log position is saved with it, so a crash before the next save
is caught up from the log on the next start.

## Versions

Any change to the bytes needs a new `version` and an update to this document.

- **6**: blocks, read in place.
- **5**: one zstd frame. fsd and Ferry still read it.
- Older ones are refused, and fsd crawls again.

Over a real index of 1,124,496 entries on a Mac (fsd's
`a_real_index_saves_as_version_6`, Ferry's `real_index`):

|                               | Version 5 | Version 6 |
| ----------------------------- | --------: | --------: |
| Size                          |   18.3 MB |   17.5 MB |
| fsd loads it                  |    130 ms |    100 ms |
| fsd saves it                  |         - |    125 ms |
| Ferry opens it                |    260 ms |      2 ms |
| Ferry: a scan of every row    |    0.80 s |    0.93 s |
| Ferry: every entry's path     |    0.25 s |    0.37 s |
| Ferry: 10,000 random paths    |    0.17 s |    0.45 s |
| Ferry: walks to 1,115 folders |    0.90 s |    0.33 s |

Version 5 is unpacked whole into a scratch file (120 MB here) before Ferry's
first query, which then reads that file; version 6 is read where it is, a block
at a time (4 MB kept of each of tails, records and firsts), so reading pays for
decompressing as it goes. A random path costs a block or two per folder on its
way; a block is about 35 µs to decompress, where version 5's copy reads from the
page cache. Walks are where version 6 wins: Ferry keeps the entries with no
folder after the first walk, which every walk would otherwise compare again.

### Version 5

A 30-byte header, then the body compressed as one zstd frame at level 1. There
are no per-section offsets, so nothing in it can be read before everything ahead
of it is decompressed.

```
offset  size       field
0       30         header
30      data_len   body: one zstd frame that decompresses to raw_len bytes of
  arena_len   varint
  arena       arena_len bytes of UTF-8: the tails
  entry_count varint
  entries     entry_count x Entry
  exts        seq<string>
  extra       seq<(varuint32, Extra)>
  meta        seq<(string, string)>
  crawl_gen   zigzag i64
```

| Offset | Size | Field            | Type  | Value                                |
| -----: | ---: | ---------------- | ----- | ------------------------------------ |
|      0 |    4 | `magic`          | bytes | `FSID` (`46 53 49 44`)               |
|      4 |    2 | `version`        | u16   | `5`                                  |
|      6 |    8 | `usn_checkpoint` | u64   | Legacy                               |
|     14 |    8 | `raw_len`        | u64   | Body length, decompressed            |
|     22 |    8 | `data_len`       | u64   | Body length in the file (compressed) |

The body is postcard, as the small tables are. An entry is its 13 fields in the
order of [the table above](#entry-fields), `indexed_at` included, each a varint
(zigzag for the i64s) and `flags` one byte: at most 86 bytes.

A version 5 file is also rejected when `30 + data_len` is past the end of the
file, the body ends before `raw_len` bytes, `arena_len > raw_len`, or
`entry_count` exceeds `(raw_len - arena_len) / 12`.

#### Example

The first bytes of a real 771-byte body with a 288-byte arena, as the zstd frame
decompresses to them:

```
a0 02                     arena_len 288 (varint)
```

An entry for `a.txt` under directory entry 1, with its tail `/a.txt` at arena
offset 248, starts:

```
f8 01   tail_off 248
06      tail_len 6
01      parent 1
01      name_off 1, so the name is "a.txt"
00      archive_len 0
01      ext 1, so exts[0] = "txt"
```

### Choosing the blocks

`crates/fs-daemon/benches/fsid_v6.rs` measured the block sizes before version 6
was chosen, with a layout close to it. Over 2,000,000 entries (a real
1.12M-entry index, copied under a second root; 57 MB of path tails), on a Mac:

| Layout                   | Size    | Write  | Open               | 10k random paths | Load all |
| ------------------------ | ------- | ------ | ------------------ | ---------------- | -------- |
| version 5 (one frame)    | 31.9 MB | 154 ms | 173 ms (all of it) | -                | 173 ms   |
| 16 KB, zstd 3, shuffled  | 36.5 MB | 132 ms | 63 µs              | 1 s              | 63 ms    |
| 64 KB, zstd 1            | 38.0 MB | 108 ms | 27 µs              | 3 s              | 51 ms    |
| 64 KB, zstd 3, shuffled  | 33.7 MB | 89 ms  | 41 µs              | 3 s              | 51 ms    |
| 256 KB, zstd 3, shuffled | 31.9 MB | 125 ms | 20 µs              | 12 s             | 60 ms    |

- Opening reads only the header and table, in microseconds, against Ferry's
  unpacking of the whole file (261 ms for the 1.12M-entry original).
- Loading everything decompresses the blocks in parallel: 3 times faster than
  version 5's single frame. fsd loads it so.
- Random lookups cost one block decompression each, about 4 to 6 blocks a path
  through a 64-block cache. Small blocks win there, big blocks on size. Listing
  1000 random folders took 151 ms with 16 KB blocks and 1 s with 256 KB ones.
- Shuffling makes up most of what blocks cost in size: 64 KB blocks with zstd 3
  are 6% bigger than version 5, and 256 KB ones are the same size.

Version 6 first took 64 KB blocks. Numbering [folder by folder](#links) made
blocks compress better and queries touch fewer, and smaller blocks then cost
little. Over the 1.12M-entry index (Ferry's `reading_costs`):

| Blocks, numbering       | Size    | 10k random paths | Every path | Walks  |
| ----------------------- | ------- | ---------------- | ---------- | ------ |
| 64 KB, by creation      | 19.2 MB | 1.98 s           | 0.61 s     | 24.4 s |
| 64 KB, folder by folder | 15.5 MB | 0.97 s           | 0.33 s     | 0.32 s |
| 32 KB, folder by folder | 16.3 MB | 0.63 s           | 0.34 s     | 0.37 s |
| 16 KB, folder by folder | 17.5 MB | 0.45 s           | 0.37 s     | 0.33 s |

The creation-order row predates Ferry's other fixes (a reused zstd context, a
clock cache, reading only the fields a walk needs, the kept entries with no
folder); the rest have them. Version 6 takes 16 KB: a random path costs half of
64 KB's, and the file stays smaller than version 5's. A version 5 file's
unpacked copy, kept in Ferry's cache, opens in about a millisecond too, at 3.8
times the file's size on disk; a version 6 file needs none.
