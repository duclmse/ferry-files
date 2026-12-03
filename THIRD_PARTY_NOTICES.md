# Third-party notices

Ferry's own code is licensed under either of [MIT](LICENSE-MIT) or
[Apache-2.0](LICENSE-APACHE), at your option. The libraries below are not
Ferry's code and keep their own licences.

## Shipped in the app bundle

The bundle step fetches or builds these, and each one's licence file is
fetched with it:

| Library | Licence | Where its licence comes from |
| --- | --- | --- |
| PDFium | BSD-3-Clause, plus the third-party licences it is built with | `scripts/fetch-pdfium.sh` → `PDFium-LICENSE.txt`, `PDFium-third-party-LICENSES.txt` |
| FFmpeg (Linux and Windows; an LGPL build, never linked in) | LGPL-2.1-or-later | `scripts/fetch-ffmpeg.sh` → `FFmpeg-LICENSE.txt` |
| libmtp, libusb (macOS) | LGPL-2.1-or-later | `scripts/bundle-libmtp.sh` → `libmtp-COPYING.txt`, `libusb-COPYING.txt` |

Rust crates compiled into the app keep the licences in their own packages;
`cargo tree` lists them.

## UnRAR (`crates/fs-ext-rar2zip`)

`fs-ext-rar2zip` uses the `unrar` crate, which builds RARLAB's UnRAR source.
It is not part of the app bundle or of `ferry-fsd`. Anyone who ships it must
keep UnRAR's licence with it, which includes this paragraph:

> UnRAR source code may be used in any software to handle RAR archives without
> limitations free of charge, but cannot be used to develop RAR (WinRAR)
> compatible archiver and to re-create RAR compression algorithm, which is
> proprietary. Distribution of modified UnRAR source code in separate form or
> as a part of other software is permitted, provided that full text of this
> paragraph, starting from "UnRAR source code" words, is included in license,
> or in documentation if license is not available, and in source code
> comments of resulting package.
