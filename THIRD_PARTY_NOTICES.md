# Third-party notices

Ferry's own code is licensed under either of [MIT](LICENSE-MIT) or
[Apache-2.0](LICENSE-APACHE), at your option. The libraries below are not
Ferry's code and keep their own licences.

## Shipped in the app bundle

The bundle step fetches or builds these, with each one's licence file:

| Library                                                                                | Licence                                                      | Where its licence comes from                                                                          |
| -------------------------------------------------------------------------------------- | ------------------------------------------------------------ | ----------------------------------------------------------------------------------------------------- |
| PDFium                                                                                 | BSD-3-Clause, plus the third-party licences it is built with | `scripts/ferry.sh libs` (`ferry.ps1` on Windows) → `PDFium-LICENSE.txt`, `PDFium-third-party-LICENSES.txt` |
| FFmpeg (an LGPL build, loaded at runtime, never linked in; built from source on macOS) | LGPL-2.1-or-later                                            | `scripts/ferry.sh libs` (`ferry.ps1` on Windows) → `FFmpeg-LICENSE.txt`                                    |
| dav1d (macOS, when meson and ninja are installed)                                      | BSD-2-Clause                                                 | `scripts/ferry.sh libs` → `dav1d-LICENSE.txt`                                                         |
| libmtp, libusb (macOS)                                                                 | LGPL-2.1-or-later                                            | `scripts/ferry.sh libs libmtp` → `libmtp-COPYING.txt`, `libusb-COPYING.txt`                           |

Rust crates compiled into the app keep the licences in their own packages;
`cargo tree` lists them.

## xterm.js (fsd's web page)

fsd's page, built into `fsd`, includes
[xterm.js](https://github.com/xtermjs/xterm.js) and its fit add-on, under the
MIT licence:

> Copyright (c) 2017-2019, The xterm.js authors (https://github.com/xtermjs/xterm.js)
> Copyright (c) 2014-2016, SourceLair Private Company (https://www.sourcelair.com)
> Copyright (c) 2012-2013, Christopher Jeffrey (https://github.com/chjj/)
>
> Permission is hereby granted, free of charge, to any person obtaining a copy
> of this software and associated documentation files (the "Software"), to deal
> in the Software without restriction, including without limitation the rights
> to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
> copies of the Software, and to permit persons to whom the Software is
> furnished to do so, subject to the following conditions:
>
> The above copyright notice and this permission notice shall be included in
> all copies or substantial portions of the Software.
>
> THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
> IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
> FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
> AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
> LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
> OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
> THE SOFTWARE.

## UnRAR (`crates/ext/ferry-ext-archive`)

`ferry-ext-archive`, in the app through ferry-core's `archive` feature (on by
default in `crates/ferry-ui`), uses the `unrar` crate, which builds RARLAB's
UnRAR source. `scripts/ferry.sh build` and `ferry.ps1 build` put UnRAR's licence
in the bundle's `licenses` folder (`UnRAR-license.txt`); anyone who ships the
app otherwise must keep it with it. It includes this paragraph:

> UnRAR source code may be used in any software to handle RAR archives without
> limitations free of charge, but cannot be used to develop RAR (WinRAR)
> compatible archiver and to re-create RAR compression algorithm, which is
> proprietary. Distribution of modified UnRAR source code in separate form or as
> a part of other software is permitted, provided that full text of this
> paragraph, starting from "UnRAR source code" words, is included in license, or
> in documentation if license is not available, and in source code comments of
> resulting package.
