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
  place. A compressed one needs UnRAR, which opens only files on the computer
  (and finds a multi-part RAR's other parts beside it), so ferry-core copies the
  archive first.

A locked archive is read with the password set by `with_password` (Ferry asks
for it in a dialog); without one, the error says it's locked (`asks_password`).

## Building

The `unrar` crate compiles RARLAB's UnRAR C++ source, so a C++ compiler is
needed (MSVC on Windows, Xcode's command line tools or `build-essential`
elsewhere). UnRAR's licence allows reading RAR, never making it, and must ship
with the program: the build scripts put it in the bundle's `licenses` folder
(see `THIRD_PARTY_NOTICES.md`).

```sh
cargo test -p ferry-ext-archive
cargo test -p ferry-core --features archive
```

The tests make their tar, gzip, bzip2, zstd and 7z archives in a scratch folder.
The disc images in `tests/discs` were made for them with macOS's `hdiutil` and with
`bsdtar`.
Nothing may make a RAR, so the RARs in `tests/data` come from the `unrar`
crate's own tests (MIT or Apache-2.0): RAR 4 and 5, solid, multi-part, Unicode
names and password-locked. Each is listed from its headers and checked against
UnRAR's listing.
