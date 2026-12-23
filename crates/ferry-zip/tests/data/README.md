# Test zips

Made by other programs, for `tests/others.rs`. The password of the locked ones
is `sesame`. All but `zipcrypto-stream.zip` hold the folder `docs`, `docs/words.txt`
(400 lines, `line 0 of the words` on) and `short.txt` (`inside`).

| File                   | Made with                                                       |
| ---------------------- | --------------------------------------------------------------- |
| `zip64.zip`            | Info-ZIP's `zip -fz`: zip64's records, though it's small        |
| `zipcrypto.zip`        | `zip -P sesame`                                                 |
| `zipcrypto-stream.zip` | `zip -P sesame` from standard input: the words, in an entry `-` |
| `aes128.zip`           | bsdtar's `--options zip:encryption=aes128`                      |
| `aes256.zip`           | bsdtar's `--options zip:encryption=aes256`                      |

bsdtar locks the short file as AE-2 (no checksum) and the long one as AE-1.
