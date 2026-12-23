# ferry-zip

Zip files for Ferry, fsd and fsd's web page: listed, read an entry at a time and
written. It reads the directory itself and leaves only deflate to miniz_oxide,
so a zip of any size is opened from its last bytes and an entry is unpacked as
it's read, neither held whole in memory.

## Where things are

| Module   | What                                                                                                   |
| -------- | ------------------------------------------------------------------------------------------------------ |
| `lib`    | `Zip`: the directory (zip64 too), finding an entry, `reader` to unpack it as it's read, `read` whole    |
| `entry`  | `EntryReader`: an entry unlocked, inflated and checked against its size and checksum as it's read      |
| `crypt`  | Locked entries: ZipCrypto, and WinZip's AES (128, 192 and 256 bits) with the `aes` feature             |
| `write`  | `Writer`: a zip written an entry at a time, to what can seek; `write`: a small one in memory           |
| `pieces` | `Pieces`: a file of which only the parts fetched are known, for the web page to fetch what a read lacks |
| `date`   | A zip's dates, to and from seconds since 1970                                                          |
| `crc`    | CRC-32                                                                                                 |

## What it doesn't do

- Other ways of packing (Deflate64, bzip2, LZMA, Zstandard): such an entry is
  listed, and reading it is an error that says so.
- Zips in several parts, and the strong encryption of PKWARE's own.
- Lock the zips it writes.

ZipCrypto keeps only one byte to check a password by, so one wrong password in
256 gets past it; the entry's checksum catches it once it's read to the end.

## Rules

- It must build for `wasm32-unknown-unknown`: no files, clock or threads.
- Both ways, with `aes` and without, must build without warnings.

## Tests

```sh
cargo test -p ferry-zip
cargo test -p ferry-zip --features aes
```

`tests/data` has zips other programs made ([its README](tests/data/README.md)).
