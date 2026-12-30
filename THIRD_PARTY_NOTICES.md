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

## nucleo-matcher (quick open)

`ferry-logic` matches quick open's words with the
[`nucleo-matcher`](https://github.com/helix-editor/nucleo) crate, unchanged,
under the Mozilla Public License 2.0; its source is at that address and on
crates.io. The build scripts put the licence in the bundle's `licenses` folder
(`nucleo-matcher-LICENSE.txt`).

## rarchive (`crates/ext/ferry-ext-archive`)

`ferry-ext-archive`, in the app through ferry-core's `archive` feature (on by
default in `crates/ferry-ui`), unpacks RAR with the `rarchive` crate, and its
tests use some of that crate's samples (`tests/data/packed`). The build scripts
put its licence in the bundle's `licenses` folder (`rarchive-LICENSE.txt`):

> MIT License
>
> Copyright (c) 2026 Özer Güzel (gelenmedya)
>
> Permission is hereby granted, free of charge, to any person obtaining a copy
> of this software and associated documentation files (the "Software"), to deal
> in the Software without restriction, including without limitation the rights
> to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
> copies of the Software, and to permit persons to whom the Software is
> furnished to do so, subject to the following conditions:
>
> The above copyright notice and this permission notice shall be included in all
> copies or substantial portions of the Software.
>
> THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
> IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
> FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
> AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
> LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
> OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
> SOFTWARE.
