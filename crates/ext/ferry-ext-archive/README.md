# ferry-ext-archive

Reads RAR, 7z and tar archives (plain, `.tar.gz`/`.tgz`, `.tar.bz2`/`.tbz2`,
`.tar.zst`/`.tzst`), disc images (`.iso`),
the comic books packed that way (`.cbr`, `.cb7`, `.cbt`) and files packed with
gzip alone (`app.log.gz`, an archive of the one file `app.log`) for Ferry:

- `list`: the contents, named as Ferry's ZIP listing names them (`/` between
  folders, a folder's name ending in `/`).
- `read`, `read_part`, `extract`: one file, into memory (up to a size) or into a
  file.
- `to_zip`: the whole archive as a ZIP (`zip_name`: `x.rar` → `x.zip`, `x.cbr` →
  `x.cbz`).

ferry-core uses it behind its `archive` feature (`preview/archive/packed.rs`, on in
`crates/ferry-ui`), so the preview, the column view and scripts'
`ferry.zip`/`ferry.unzip` read these archives as they read a ZIP, and a file's
menu has Convert to ZIP. It began as fsd's `fs-ext-rar2zip` extension; only the
conversion is kept.

Each function has an `_in` form (`list_in`, `read_in`, …) that reads through any
`Read + Seek`, so a phone's or server's archive is read a range at a time, never
copied:

- 7z: the header at the end, then the block holding the file.
- tar: one header per file, the data between skipped; a file's bytes are read in
  place (`Item::at`). A `.tar.gz`, `.tar.bz2` or `.tar.zst` is unpacked from its start up to
  the file.
- `.gz`: gzip doesn't say how big its file is unpacked, so listing it unpacks it
  all, keeping nothing.
- ISO (`iso.rs`): the folders alone, as files on a disc aren't compressed and are
  read in place. UDF is asked first, with `libmkiso`, then ISO 9660 by its Rock
  Ridge names, its Joliet ones or its plain ones (`iso/iso9660.rs`). Links are
  left out, and a file packed with zisofs is listed but not read.
- RAR: one header per file (`rar.rs`, RAR 4 and 5); a stored file is read in
  place. A compressed one needs `rarchive` (`unpack.rs`), which opens only files on the computer
  (and finds a multi-part RAR's other parts beside it), so ferry-core copies the
  archive first.

A locked archive is read with the password set by `with_password` (Ferry asks
for it in a dialog); without one, the error says it's locked (`asks_password`).

## Building

RAR is unpacked by `rarchive`, in Rust alone (MIT; `licenses/`, which the build
scripts put in the bundle). It took the place of RARLAB's UnRAR, in C++, and is
pinned as it's young: before moving to another version, run the tests here and
`scripts/ferry.sh fuzz rar`. It reads only a file that starts with the RAR, so
the RAR in a program that unpacks itself (`.exe`) is found by `rar::start` and
copied out for it. It doesn't read a RAR older than RAR 1.5, one locked by RAR
1.5 or 2.0, or a dictionary over 4 GB.
A dictionary's memory is asked for before it's used (`unpack::Rar::room`), as
running out would end the app.

```sh
cargo test -p ferry-ext-archive
cargo test -p ferry-core --features archive
```

The tests make their tar, gzip, bzip2, zstd and 7z archives in a scratch folder.
The disc images in `tests/discs` were made for them with macOS's `hdiutil` and with
`bsdtar`.
Nothing here can make a RAR, so the RARs in `tests/data` come from the `unrar`
crate's own tests (MIT or Apache-2.0): RAR 4 and 5, solid, multi-part, Unicode
names and password-locked. Those in `tests/data/packed` are `rarchive`'s. Each is
listed from its headers and checked against `rarchive`'s listing, and what's
unpacked against the sizes and checksums UnRAR gave.
