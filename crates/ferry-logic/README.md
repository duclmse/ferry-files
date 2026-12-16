# ferry-logic

Ferry's logic that needs nothing of the computer it runs on: no files, devices,
threads or C libraries. The app and fsd's web page share it, so both order
names, read searches, rename and show documents the same way:

- [ferry-core](../ferry-core/README.md) re-exports its modules
  (`ferry_core::find`, `ferry_core::books::epub`) and adds what touches devices,
  such as `rename::rename_all`.
- `crates/ferry-wasm` wraps it in WebAssembly for the page
  ([web/NOTES.md](../../web/NOTES.md)).

## Where things are

| Module      | What                                                                                                              |
| ----------- | ----------------------------------------------------------------------------------------------------------------- |
| `entry`     | A listed item, the `/a/b` paths it goes by on every device, and the order of names                                |
| `find`      | Finding and replacing in a text (plain or regular expression, case, whole words), and filtering names             |
| `rename`    | Rules for renaming many items; `plan` gives each new name and what's wrong with it, before anything is renamed    |
| `fsd_query` | Searches in fsd's syntax, and completing the word being typed                                                     |
| `books`     | EPUB books in memory (`epub`), their XML (`xml`), chapters as blocks to show (`rich`), name case, reading places  |
| `diff`      | Two texts compared line by line, patch files, and both side by side                                               |
| `office`    | Word documents (.docx), spreadsheets (.xlsx, .xlsm) and delimited text (CSV, TSV), read for the preview           |
| `tar`       | A tar's entries, a step at a time: each step says which bytes it needs next, so file data is skipped              |
| `zip`       | Zip files read a part at a time and written whole; entries are stored or deflated, and encrypted ones are refused |

`zip::Pieces` is a file of which only the parts fetched so far are known. A read
past them fails and notes the ranges it lacked, for the page to fetch over HTTP
and try again.

## Features

| Feature        | Adds                                                                                                    |
| -------------- | ------------------------------------------------------------------------------------------------------- |
| `zip`          | `zip` and what reads zip files or their parts: `books::epub`, `books::rich` and `office`. On by default |
| `test-support` | `books::epub::sample`, a small book for other crates' tests                                             |

Both ways must build without warnings.

## Rules

- It must build for `wasm32-unknown-unknown`. Take no crate that needs
  JavaScript glue (wasm-bindgen) or decodes pictures: a picture's size comes from
  its header (`office/picture_size.rs`).
- The clock panics in a browser, so the page must not call what reads it: an
  EPUB's modified date, a rename template's `{date}`.
- EPUB edits splice the original text at `books::xml`'s byte offsets, so what an
  edit doesn't touch keeps its exact bytes. Don't write a document back out from
  a DOM.
- What reads disks or phones goes in ferry-core.

## Tests

```sh
cargo test -p ferry-logic
cargo check -p ferry-logic --target wasm32-unknown-unknown   # needs that Rust target
```

The `zip` crate is a dev-dependency only: the tests read what it writes.
