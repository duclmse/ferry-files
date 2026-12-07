# ferry-ext-archive

RAR, 7z and tar archives (plain, `.tar.gz`/`.tgz` and `.tar.bz2`/`.tbz2`), and the comic books
packed that way (`.cbr`, `.cb7`, `.cbt`), for Ferry:

- `list`: what's in one, named as Ferry's ZIP listing names things (`/` between folders, a
  folder's name ending in `/`).
- `read`, `read_part`, `extract`: one file in it, into memory (up to a size) or into a file.
- `to_zip`: the whole archive made a ZIP (`zip_name` names it: `x.rar` → `x.zip`,
  `x.cbr` → `x.cbz`).

It was `fs-ext-rar2zip`, fsd's watch-convert-and-upload extension. Only the conversion is kept,
and it's now a library: ferry-core uses it behind its `archive` feature (`preview/packed.rs`),
on by default in `crates/ferry-ui`. Through it the preview, the column view and scripts'
`ferry.zip`/`ferry.unzip` read these archives as they read a ZIP, and a file's menu has
Convert to ZIP.

Each has a `_in` form (`list_in`, `read_in`, `read_part_in`, `extract_in`, `to_zip_in`) that
reads the archive through any `Read + Seek`, so ferry-core reads a phone's or server's archive
a range at a time, never copying it:

- 7z: the header at the end, then the block a file is in.
- tar: a header a file, the data between skipped; a file's bytes are read in place
  (`Item::at`). A `.tar.gz` or `.tar.bz2` is unpacked from its start up to the file.
- RAR: a header a file (`rar.rs`, RAR 4 and RAR 5), and a file held as it is read in place.
  A compressed file needs UnRAR, which opens only a file on the computer by its path (and finds
  a multi-part RAR's other parts beside it), so for that ferry-core copies the archive first.

Archives locked with a password aren't opened.

## Building

RAR is read with the `unrar` crate, which compiles RARLAB's UnRAR C++ source, so a C++
compiler is needed (MSVC on Windows, Xcode's command line tools or `build-essential`
elsewhere). UnRAR's licence lets it read RAR archives, never make them; it must go with the
program, and `scripts/build-ferry.sh` and `build-ferry.ps1` put it in the bundle's `licenses`
folder. See `THIRD_PARTY_NOTICES.md`.

```sh
cargo test -p ferry-ext-archive
cargo test -p ferry-core --features archive
```

The tests make their tar, gzip, bzip2 and 7z archives in a scratch folder. Nothing may make a
RAR, so the RARs in `tests/data` come from the `unrar` crate's own tests (MIT or Apache-2.0):
RAR 4 and RAR 5, solid, multi-part, Unicode names and password-locked ones. Each is listed from
its headers and checked against UnRAR's listing.
