# ferry-zip

Zip files for Ferry, fsd and fsd's web page: listed, read an entry at a time and
written. It reads the directory itself and leaves only deflate to flate2 and
checksums to crc32fast, so a zip of any size is opened from its last bytes and
an entry is unpacked as it's read, neither held whole in memory.

## Where things are

| Module   | What                                                                                                   |
| -------- | ------------------------------------------------------------------------------------------------------ |
| `lib`    | `Zip`: the directory (zip64 too), finding an entry, `reader` to unpack it as it's read, `read` whole    |
| `entry`  | `EntryReader`: an entry unlocked, inflated and checked against its size and checksum as it's read      |
| `crypt`  | Locked entries: ZipCrypto, and WinZip's AES (128, 192 and 256 bits) with the `aes` feature             |
| `write`  | `Writer`: a zip written an entry at a time, to what can seek; `write`: a small one in memory           |
| `copy`   | Entries copied from one zip to another as they are, still packed (and locked), under another name too  |
| `pieces` | `Pieces`: a file of which only the parts fetched are known, for the web page to fetch what a read lacks |
| `date`   | A zip's dates, to and from seconds since 1970                                                          |
| `crc`    | CRC-32: crc32fast's, and the single steps ZipCrypto takes                                              |

## Features

- `aes`: reads files locked with WinZip's AES.
- `fast`: flate2 runs on zlib-rs, which uses the processor's own instructions,
  instead of miniz_oxide.

Ferry and fsd have both. The web page has neither, to stay small.

## What it doesn't do

- Other ways of packing (Deflate64, bzip2, LZMA, Zstandard): such an entry is
  listed, and reading it is an error that says so.
- Zips in several parts, and the strong encryption of PKWARE's own.
- Lock the zips it writes: a locked entry copied from another stays locked with its own password.
- Change a zip in its place: a changed one is written anew.

ZipCrypto keeps only one byte to check a password by, so one wrong password in
256 gets past it; the entry's checksum catches it once it's read to the end.

## Rules

- It must build for `wasm32-unknown-unknown`: no files, clock or threads.
- With `aes` and `fast` and without, it must build without warnings.

## Tests

```sh
cargo test -p ferry-zip
cargo test -p ferry-zip --features aes,fast
```

`tests/data` has zips other programs made ([its README](tests/data/README.md)).
