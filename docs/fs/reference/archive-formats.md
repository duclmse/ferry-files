# Archive Sidecar Formats

The archive service keeps two kinds of sidecar file next to its index: `.zidx`,
the tree of one ZIP, and `.dzx`, random-access points into one deflated entry.
Both are memory-mapped and read in place. All integers are little-endian.
[USAGE.md](../USAGE.md) section 10 covers the settings and routes that use them.

## `.zidx` (version 2)

Code: `src/zidx/mod.rs`, `zidx/builder.rs`, `zidx/reader.rs`.

Path: `{zidx_dir}/blake3(zip_path).zidx` (the hex hash of the path string), so
sidecars stay in one flat folder whatever the ZIP's depth.

```text
[Header       - 20 bytes]
[Node table   - node_count × 48 bytes]
[String pool  - string_bytes bytes, UTF-8]
```

### Header

| Offset | Type    | Field          | Value            |
| ------ | ------- | -------------- | ---------------- |
| 0      | [u8; 4] | magic          | `"ZIDX"`         |
| 4      | u32     | version        | 2                |
| 8      | u32     | `node_count`   |                  |
| 12     | u32     | `string_bytes` | size of the pool |
| 16     | u32     | `root_node`    | 0                |

### Node

| Offset | Type | Field                 | Notes                                    |
| ------ | ---- | --------------------- | ---------------------------------------- |
| 0      | u32  | `parent`              | the root is its own parent (0)           |
| 4      | u32  | `first_child`         | `u32::MAX` = none                        |
| 8      | u32  | `next_sibling`        | `u32::MAX` = none                        |
| 12     | u32  | `name_off`            | offset into the string pool              |
| 16     | u16  | `name_len`            | bytes                                    |
| 18     | u8   | kind                  | 1 = directory, 0 = file                  |
| 19     | u8   | padding               |                                          |
| 20     | u16  | compression           | 0 stored, 8 deflate; others written as 0 |
| 22     | u16  | padding               |                                          |
| 24     | u64  | `compressed_size`     |                                          |
| 32     | u64  | `uncompressed_size`   |                                          |
| 40     | u64  | `local_header_offset` | where the entry's local header starts    |

### Rules

- Nodes are in preorder, so a parent's id is below its children's. Children are
  sorted by name. The root is named `/`.
- `kind` says whether a node is a directory; an empty directory and a file both
  have no children.
- Directories implied by file paths (`a/b/c.txt` with no `a/` entry) are
  created. Backslashes in entry names become `/`.
- Each name is stored once in the pool and shared by every node with it.
- An archive with more than `u32::MAX` entries is refused (`TooLarge`).
- Version 1 files (40-byte nodes, u32 sizes) are refused at open; they are built
  again.

## `.dzx` (version 1)

Code: `src/archive/dzx.rs`, `dzx/builder.rs`, `dzx/reader.rs`.

A `.dzx` lets a range request start inflating near the range instead of at the
start of the entry. It is built only for deflated entries (method 8) of at least
`dzx_min_entry_bytes`.

Path: `{dzx_dir}/blake3(zip_path + "#" + local_header_offset).dzx`, one file per
entry.

```text
[Header           - 32 bytes]
[Block table      - block_count × 56 bytes]
[Window snapshots - block_count × 32768 bytes]
```

### Header

| Offset | Type    | Field               | Value                                           |
| ------ | ------- | ------------------- | ----------------------------------------------- |
| 0      | [u8; 4] | magic               | `"DZX1"`                                        |
| 4      | u32     | version             | 1                                               |
| 8      | u32     | `block_size`        | uncompressed bytes per block (65536 by default) |
| 12     | u32     | flags               | bit 0: window snapshots present                 |
| 16     | u64     | `uncompressed_size` |                                                 |
| 24     | u64     | `block_count`       |                                                 |

### Block entry

| Offset | Type | Field           | Notes                                  |
| ------ | ---- | --------------- | -------------------------------------- |
| 0      | u64  | `comp_offset`   | into the compressed stream             |
| 8      | u64  | `uncomp_offset` | into the uncompressed data             |
| 16     | u32  | `comp_size`     |                                        |
| 20     | u32  | `uncomp_size`   |                                        |
| 24     | u8   | `bit_count`     | always 0: blocks start on a byte       |
| 25     | 3 B  | padding         |                                        |
| 28     | u32  | `bit_buffer`    | always 0                               |
| 32     | u32  | `snapshot_idx`  | which window snapshot seeds this block |
| 36     | 20 B | padding         |                                        |

### Window snapshots

Each is the 32 KiB of output before its block starts: deflate's back references
reach that far. Block 0's window is empty. A history shorter than 32 KiB sits at
the end, zero-padded in front.

### Reading a range

1. The block holding offset `o` is `min(o / block_size, block_count - 1)`.
2. The reader seeds an inflater with that block's window by feeding it as a
   non-final stored block and throwing away the output.
3. It inflates from `comp_offset` and skips to `o`.

### Building

- The builder feeds the inflater one compressed byte at a time, so it never
  reads past a block boundary.
- A boundary is kept only if decoding from it alone, with its window, gives the
  same bytes (`verify_block_boundary`). If not, it tries one byte further on,
  past an empty stored block left by a sync flush
  (`verify_boundary_with_retry`).
- An entry with no such resync points gets no `.dzx`; range requests on it
  inflate from the start.
