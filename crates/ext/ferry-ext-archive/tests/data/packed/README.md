RARs of kinds Ferry's other samples aren't, from the tests of
[rarchive](https://github.com/gelenmedya/rarchive) 0.1.2 (MIT, `LICENSE.txt`):
RAR 1.5 and 2.0, PPMd, a filter for programs across a solid block, locked names in
RAR 4 (password `başlık şifresi`) and RAR 5 (`şifre 123`), a file in many
blocks, and a set in three parts. The sizes and CRC-32s that
`tests/archives.rs` checks them against are what RARLAB's UnRAR (the `unrar`
crate 0.5) unpacked from them.
