# `index.fsid` file format

`index.fsid` is the on-disk snapshot of the memory store, fsd's file index. It
lives at `<data_dir>/index.fsid`. This document describes **version 5**, the
only version `fsd` reads and writes: a header, then the body compressed as one
zstd frame. A file of any other version is refused, and fsd crawls again.

Source of truth: `crates/fs-daemon/src/store/memory_store/` (`crud.rs` for the
header, `snapshot.rs` for the body, `state.rs` for entries). Ferry's database
driver for it, `crates/ferry-ui/src/db/fsid/index.rs`, reads this format too:
change it with them.

## Layout

```
offset  size       field
0       30         header
30      data_len   body: one zstd frame that decompresses to raw_len bytes of
  arena_len   varint
  arena       arena_len bytes of UTF-8
  entry_count varint
  entries     entry_count x Entry
  exts        seq<string>
  extra       seq<(varuint32, Extra)>
  meta        seq<(string, string)>
  crawl_gen   zigzag i64
```

There are no padding bytes, alignment or per-section offsets, so sections can
only be reached by reading in order. There is no checksum.

## Header

Fixed-width integers, little-endian.

| Offset | Size | Field            | Type  | Value                                |
| -----: | ---: | ---------------- | ----- | ------------------------------------ |
|      0 |    4 | `magic`          | bytes | `FSID` (`46 53 49 44`)               |
|      4 |    2 | `version`        | u16   | `5`                                  |
|      6 |    8 | `usn_checkpoint` | u64   | Legacy, see below                    |
|     14 |    8 | `raw_len`        | u64   | Body length, decompressed            |
|     22 |    8 | `data_len`       | u64   | Body length in the file (compressed) |

`usn_checkpoint` is still read and written, but nothing sets it, so it is `0` in
practice. The real change-log position is the `journal_position` key in `meta`.

## Encoding

`fsd` compresses at zstd level 1: paths repeat their folders' words, so the
fastest level gets most of the gain. Every offset and length below refers to the
decompressed body.

The decompressed body is the
[postcard](https://postcard.jamesmunns.com/wire-format) encoding of the
snapshot:

| Type          | Encoding                                                  |
| ------------- | --------------------------------------------------------- |
| `u8`          | One raw byte                                              |
| `u32`, `u64`  | Unsigned LEB128 varint (at most 5 and 10 bytes)           |
| `i64`         | Zigzag `(n << 1) ^ (n >> 63)`, then as an unsigned varint |
| `string`      | varint byte length, then UTF-8 bytes                      |
| `seq<T>`      | varint element count, then the elements                   |
| `Option<T>`   | `00` for none; `01` followed by `T` for some              |
| tuple, struct | Fields in order, with no framing                          |

`arena` has the same bytes as a postcard `string`.

## Arena

All path tails concatenated. `fsd` writes them in entry order with no gaps and
no dead bytes, so each `tail_off` equals the sum of the preceding `tail_len`s.
Readers must use `tail_off` and not assume this.

## Entry

One entry per indexed file, directory, archive member or ghost. An entry's
**number** is its zero-based position in `entries`. Each encoded entry takes at
most 86 bytes (the reader buffers 96).

Fields, in order:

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
renumbers the rest, keeping their relative order. Ghosts must not be returned as
results, but their tails still count when rebuilding paths.

## Tables after the entries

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

| Check                                                                 |
| --------------------------------------------------------------------- |
| File shorter than the header, or `magic` is wrong                     |
| `version` is not one the reader supports                              |
| `30 + data_len` is past the end of the file                           |
| The body is not a valid zstd frame, or ends before `raw_len` bytes    |
| `arena_len > raw_len`, or `arena` is not valid UTF-8                  |
| `entry_count` exceeds `(raw_len - arena_len) / 12`                    |
| A tail runs past `arena`                                              |
| `tail_off`, its end, or `tail_off + name_off` is not a UTF-8 boundary |
| `name_off > tail_len`                                                 |
| `parent != NO_PARENT` and `parent >= ` the entry's own number         |
| `ext > exts.len`                                                      |
| An `extra` key is not a valid entry number                            |
| Two entries rebuild to the same path, ghosts included                 |

The `parent` rule guarantees a walk terminates and that one pass in entry order
can resolve every parent. Bytes after `30 + data_len` are ignored, and `fsd`
writes none. `archive_len` is not validated on load, so readers must
bounds-check it.

## Writing

1. Copy the index's arrays in memory (about 100 bytes an entry, freed after the
   write), so searches and changes wait only for the copy.
2. Write the whole snapshot to `<data_dir>/index.fsid.tmp`, streaming the body
   through the zstd encoder, with `raw_len` and `data_len` as 0.
3. Seek back, patch in `raw_len` and `data_len`, and `fsync`.
4. Rename over `index.fsid`.

A crash at any point leaves the previous snapshot intact. `fsd` saves on clean
shutdown and, when no crawl is running, every `store.snapshot_interval_secs`
(default 300; 0 disables it) after 10,000 entries changed, or an hour after
fewer. The change-log position is saved with it, so a crash before the next
save is caught up from the log on the next start.

## Versions

Only version 5 exists. Over the 1.43M entries of C: on a CI runner, the body
uncompressed took 78 MB. Any change to the bytes needs a new `version` and an
update to this document; fsd reads only the version it writes, so an index of
another version is crawled again.

### A version 6 prototype

Version 5 is one zstd frame, so nothing in it can be read before everything
ahead of it is decompressed: Ferry unpacks a whole index before its first query
(`crates/ferry-ui/src/db/fsid/index.rs`). `crates/fs-daemon/benches/fsid_v6.rs`
tries a layout that can be read where it is. fsd doesn't write it.

- A 64-byte header (`FSID`, 6, section count, where the section table is, entry
  count).
- Three sections: the arena, the entries and the small tables. Each is cut
  into blocks compressed on their own, then the table lists each section's raw
  length, block length and record width, and each block's compressed length.
- Entries are 72 bytes wide, without `indexed_at`, and carry each folder's first
  child and each entry's next sibling, so a folder lists itself without an
  index of its own. A block of entries holds whole entries. With "shuffled",
  it is stored byte-transposed (byte k of every entry together), which
  compresses like columns.

Over 2,000,000 entries (a real 1.12M-entry index, copied under a second root;
57 MB of path tails), on a Mac:

| Layout                    | Size    | Write  | Open  | 10k random paths | Load all |
| ------------------------- | ------- | ------ | ----- | ---------------- | -------- |
| version 5 (one frame)     | 31.9 MB | 154 ms | 173 ms (all of it) | -   | 173 ms   |
| 16 KB, zstd 3, shuffled   | 36.5 MB | 132 ms | 63 µs | 1 s              | 63 ms    |
| 64 KB, zstd 1             | 38.0 MB | 108 ms | 27 µs | 3 s              | 51 ms    |
| 64 KB, zstd 3, shuffled   | 33.7 MB |  89 ms | 41 µs | 3 s              | 51 ms    |
| 256 KB, zstd 3, shuffled  | 31.9 MB | 125 ms | 20 µs | 12 s             | 60 ms    |

- Opening reads only the header and table, in microseconds, against Ferry's
  unpacking of the whole file (261 ms for the 1.12M-entry original).
- Loading everything decompresses the blocks in parallel: 3 times faster than
  version 5's single frame, which is how fsd would load it.
- Random lookups cost one block decompression each, about 4 to 6 blocks a path
  through a 64-block cache. Small blocks win there, big blocks on size. Listing
  1000 random folders took 151 ms with 16 KB blocks and 1 s with 256 KB ones.
- Shuffling makes up most of what blocks cost in size: 64 KB blocks with zstd 3
  are 6% bigger than version 5, and 256 KB ones are the same size.

A reader for queries would want blocks of 16 to 64 KB and a bigger cache than
the benchmark's 64 blocks. Kept unpacked copies (Ferry's "Keep the unpacked
copy") already open in about a millisecond, at 3.8 times the file's size on disk.

## Example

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
