# Files inside ZIPs

fsd indexes the files inside ZIPs as entries of their own, read from the ZIP as
it's crawled, never extracted to disk (`indexer/archive.rs`).

## Paths

An inner file's path is the ZIP's path, `!/`, then the entry's name as stored,
with forward slashes:

```
/home/user/project.zip!/src/main.rs
C:\data\archive.zip!/reports/q1.xlsx
```

- The separator is `!/` on every OS. Code splits on it by hand, never with
  `std::path::Path`.
- These paths exist only in the index. Each inner entry also stores
  `archive_path`, the real ZIP, used to drop all its entries when the ZIP
  changes or goes.
- An inner entry's parent is the text before its last separator, so `parent:`
  and `depth:` need nothing special: the top-level members of `a.zip` have the
  parent `a.zip!`.
- Inner entries have no ctime (it's the mtime), no attributes, and are never
  hidden or links.

## Settings (`[archive_index]`)

| Setting                   | Default   | Meaning                                                                                         |
| ------------------------- | --------- | ----------------------------------------------------------------------------------------------- |
| `enabled`                 | `true`    | Index inner files                                                                               |
| `formats`                 | `["zip"]` | Only `zip` is supported                                                                         |
| `inner_extension_limits`  |           | Content bytes to index per extension; unlisted ones use `[content.extension_limits]`; `0` skips |
| `max_entries_per_archive` | `10000`   | Entries past this are skipped (`0`: no limit)                                                   |
| `max_nesting_depth`       | `0`       | ZIPs inside ZIPs: `0` doesn't recurse; a nested ZIP is read into memory, up to a cap            |
| `passwords`               | `[]`      | Tried on entries locked with ZipCrypto or AES; one none opens is indexed by name, with a warning |

Content of an inner file is read up to its limit and skipped when it looks
binary. `skip_network_content` skips content on network mounts; names are still
indexed.

## Changes

A ZIP created, changed or renamed is crawled again (its old entries removed
first, in one transaction per archive); a ZIP deleted takes its entries with it.

## Queries

| Query                        | Finds                                                      |
| ---------------------------- | ---------------------------------------------------------- |
| `archive:`                   | Inner entries only                                         |
| `noarchive:`                 | Real files only                                            |
| `archiveof:<path>`           | Entries of that ZIP; wildcards allowed (`archiveof:*.zip`) |
| `parent:/data/docs.zip!/src` | Inner files in `src/` of that ZIP                          |

## APIs

- Search hits carry `archive_path` and `archive_entry` (null, or empty in gRPC,
  for real files); stats count `archive_entries_indexed` and `archives_crawled`.
- `open` on an inner file extracts it to a temporary file and opens that
  (`api/open.rs`).
- The TUI marks inner entries with the ZIP's name.
