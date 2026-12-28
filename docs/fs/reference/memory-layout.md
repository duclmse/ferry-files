# Memory layout of the file index

fsd keeps its file index in memory, in the memory store. This is how it is laid
out there: what an entry holds, what sits beside the entries, and when memory is
taken and given back. The same index saved to disk is
[index-fsid-format.md](index-fsid-format.md).

Source of truth: `crates/fs-daemon/src/store/memory_store/`: `state.rs` (the
entries, links and path index), `tails.rs`, `sparse.rs`, `name_filter.rs`, `sort.rs`, and `crud.rs`
(loading, saving, compacting). Nothing outside fsd reads this layout, so it can
change without a version; a compile-time check holds an entry to 28 bytes.

## Overview

```
MemoryStore
  state: RwLock<IndexState>
    entries       Vec<Entry>            28 bytes each; an entry's number is its place
    tails         Tails                 every entry's own part of its path
    first_child   Sparse                by entry number, only for those with children
    next_sibling  Vec<u32>              by entry number
    created       Sparse                creation dates that differ from the modification date
    orphans       BTreeMap<String, Vec<u32>>   entries with no parent, by folder
    index         HashTable<u32>        full path -> entry number
    extra         HashMap<u32, Extra>   side rows, for the few entries that need one
    exts, ext_ids                       extensions, and their numbers
    names         NameFilters           a Bloom filter for each 4,096 entries
    sorted        SortIndexes           an order for each sort key asked for
    meta, crawl_gen, usn_checkpoint     saved with the index
    first_gen                           what the entries' generations count from
    dead, pinned, revision              counts
  saved_revision, saving                what the last save held; one save at a time
```

Everything refers to an entry by its **number**, a u32. Numbers stay the same
until the index is [compacted](#removing-and-compacting) or loaded again.
`0xFFFFFFFF` (`NO_PARENT`) means none.

## Entries

| Offset\* | Size | Field         | Meaning                                                                    |
| -------: | ---: | ------------- | -------------------------------------------------------------------------- |
|        0 |    4 | `tail_off`    | Where the tail starts in `tails`, bits 0-31                                |
|        4 |    4 | `parent`      | The entry this path extends, or `NO_PARENT`; always a lower number         |
|        8 |    4 | `size`        | Bytes                                                                      |
|       12 |    4 | `mtime`       | Unix seconds, unsigned: 1970 to 2106                                       |
|       16 |    2 | `tail_len`    | The tail's length in bytes; all ones = 65,535 or more, kept in `tails.long` |
|       18 |    2 | `generation`  | The crawl that last saw the entry, counted from `first_gen`; 0 = none      |
|       20 |    2 | `archive_len` | Length of the archive's path at the start of the full path; 0 = not in one |
|       22 |    2 | `attrib`      | `ATTRIB_*` bits                                                            |
|       24 |    2 | `ext`         | 1-based number in `exts`; 0 = none                                         |
|       26 |    1 | `tail_hi`     | Bits 32-39 of the tail's start                                             |
|       27 |    1 | `flags`       | [The file's flags](index-fsid-format.md#flags)                             |

\* In the order declared. The struct isn't `repr(C)`, so Rust may order the
fields differently; only the size is certain.

A 40-bit tail offset allows 1 TiB of tails, and a u32 number just under 4.3
billion entries.

### Tails, names and paths

An entry stores only the part of its path below its parent: `/name`, `!/name`
for an archive's top-level member, or the whole path when it has no parent. A
full path is built by walking the parents; as a parent's number is always lower,
the walk ends. Paths are compared and matched tail by tail, without building
them.

The name is a slice of the tail, and where it starts isn't stored: after the
separator the tail begins with, or after the last one of a whole path. When an
entry's name starts elsewhere, its side row says where.

### Values that don't fit

`size`, `mtime`, `archive_len`, `attrib` and `ext` are narrower than
the values they stand for. A value that doesn't fit is kept at full width in the
entry's [side row](#side-rows), and the field holds all ones (`WIDE16`,
`WIDE32`) to say so: a file of 4 GiB or more, or a date before 1970. The file
keeps every value at full width in the entry instead, so a side row made only
for this isn't saved.

### Creation dates

Most files were created when they were last modified, so an entry has no
creation date of its own: `created` holds one only where the two differ. It is a
`Sparse` column: for each 4,096 entries, a bit an entry saying whether it has a
value, and the values in order. That's about 1.3 bits an entry and 4 bytes a
value, so it never takes much more than a field would, even if every date
differs, where a hash table would take 9 bytes or more a value. `first_child` is
one too.

### Generations

A crawl's number only has to be told from those before it, so an entry has 16
bits of it. When the count passes 65,535, every generation is lowered by 32,768;
those older than that become 0, which every crawl counts as older. A load with a
count past 32,767 starts from 0 as well.

## Side rows

`extra` has a row for each entry with something its 28 bytes can't say, flagged
`F_EXTRA`: a value that doesn't fit, a record or full-text id, a name that isn't
the end of its path, or an archive path that isn't the start of it. A row takes
177 bytes in the hash table and the text it holds, so it pays only while few
entries need one.

## Links

`first_child[i]` is one entry whose `parent` is `i`, and `next_sibling` leads
from it to the others. Listing a folder, or all that's under it, follows these
instead of reading every entry. Dead entries stay in the lists, and an entry
added goes to the front of its folder's; loading and compacting put the lists in
entry order.

Entries with no parent are in `orphans` under the path of the folder they're in:
the top of each tree, and entries added before their folder was, as a crawl's
walkers write in parallel. Such an entry keeps its whole path as its tail even
once the folder is indexed, so many of them make both the tails and `orphans`
larger, and slow a folder's listing, which looks through all of `orphans`. The
map is ordered, so those anywhere under a folder are together.

So at the end of a crawl and at a load, when more than one entry in 50 has no
parent though its folder is indexed (`adopt_orphans`), each gets its folder as
its parent and only its own name as its tail, and all entries are renumbered
folder by folder, as a parent's number must be below its children's. Entries with
a name or a wide name offset in their side row are left as they are.

## Path index

A hash table of entry numbers only: a 4-byte number and a control byte a slot,
with a power of two of slots, at most 7/8 full. A lookup hashes the path, then
compares it with the entry's tails from the end. Growing the table builds each
entry's path again to hash it.

## Name filters

For each 4,096 entry numbers, a Bloom filter of the live names' 3-byte windows,
in ASCII lower case: 10 bits for each distinct window, 7 probes, about 0.8%
false hits. A search that needs some literal text in the name reads only the
blocks whose filters may hold all of its windows.

A filter is made when a search first needs it, and thrown away when a name in
its block is added or changed. Removing an entry leaves its windows in, which
costs a needless read at worst.

## Sort orders

For each key (name, size, date modified, date created), a list of the live entry
numbers in that order, 4 bytes an entry, made when a search first needs it.
Entries changed since are queued and merged in at the next such search. When
4,096 or an eighth of the list, whichever is more, are already queued, the next
change drops the list, to be made afresh. A search with few matches sorts them
directly and makes no list.

## Growing and trimming

- **Growing.** A full `entries` or `tails` grows by a thirty-second, at least
  4,096, not by doubling, which left up to half of the largest buffers unused.
  The links grow with the entries.
- **Reserving.** Before a crawl that knows how much it will add, room for it is
  taken at once, beyond any room another crawl took and hasn't filled.
- **Trimming.** At the end of a crawl and after a tidy, the entries, links and
  tails give back all but a sixty-fourth of spare room, at least 4,096.

## Removing and compacting

Removing an entry sets its flags to `F_DEAD` and drops its side row. Its slot,
tail and place in the path index stay, so nothing is renumbered and the paths of
entries below it still resolve; the same path added again takes the slot back.

Compacting makes new `entries` and `tails` without the dead entries that no live
one extends, renumbers the rest in the same order, and links them again. Sort
orders and name filters are dropped, as they go by number. It runs:

| When                     | If                                                           |
| ------------------------ | ------------------------------------------------------------ |
| After a removal          | More than 4,096 dead, and more than a quarter of all entries |
| Before a periodic save   | At least 4,096 dead, and at least a fiftieth of all entries  |
| At a tidy (or `fs tidy`) | Any are dead                                                 |

The first doesn't count dead entries the last compaction had to keep.

## Locks

One `RwLock` covers the whole state: searches share it, and a change waits for
them and holds them up in turn. Name filters and sort orders are made under the
read lock (a `OnceLock` for each filter, a `Mutex` for each order), so a search
can make them. Scans run on threads of their own (`memory-scan-N`), as sharing
them with work that takes this lock could deadlock.

A save copies the entries, tails, side rows and small tables under the read
lock, then encodes the copy without it. While it writes, the process holds that
copy and up to 28 bytes more an entry to number them.

## What it takes

`fs memory` shows each part of a running fsd, and fsd logs the same after a
crawl and at a load. An index of 1,806,048 entries on a Mac:

| Part         | In use | Allocated | Allocated an entry |
| ------------ | -----: | --------: | -----------------: |
| records      |  62 MB |     64 MB |             37.1 B |
| names        | 117 MB |    128 MB |             74.3 B |
| child links  |  33 MB |     33 MB |             19.2 B |
| path index   | 8.6 MB |     10 MB |              5.8 B |
| side rows    |  23 MB |     23 MB |             13.3 B |
| name filters | 2.2 MB |    2.2 MB |              1.3 B |
| extensions   | 0.4 MB |    0.4 MB |              0.2 B |
| sort orders  |    0 B |       0 B |                0 B |
| Total        | 246 MB |    260 MB |            151.2 B |

The process took 286 MB. "Names" are the tails, and "child links" include
`orphans`: the links alone are 8 bytes an entry, so over half of that part here
is entries with no parent. 84,181 entries had a side row. Each sort order would
add 4 bytes an entry.

That was before entries were given their parents after a crawl, and before a load
made room for just the names it reads. On a copy of another Mac's index of
1,298,355 entries, of which 106,785 had no parent (6,701 after), those two took
the names from 67 to 34 MB allocated, the child links from 15 to 10 MB, and the
whole index from about 143 to 105 MB. Entries of 28 bytes instead of 36, with
creation dates and child links kept only where needed, took the same Mac's index
a day later (1,300,756 entries, just loaded) from 99.9 to 87.3 MB: records 34.7
MB, names 32.5, path index 10.0, child links 5.8, name filters 2.1, creation
dates 1.5 and extensions 0.6.

Names vary most from one disk to another: a Windows runner's whole volume, in
[BENCHMARKS.md](../BENCHMARKS.md), had 36 MB of them where its records took 66
MB (when an entry was larger than now).
