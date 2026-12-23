# Ferry's own PDFium bindings: plan

Ferry draws and reads PDFs with PDFium, through the `pdfium-render` crate. This
replaces the crate with a small module of Ferry's own. PDFium itself stays: the
same library, version 8125, loaded at runtime from the same places.

Status: stages 1 to 5 are done, from the code at `409ab755`; the smaller
dependencies aren't. Compared on macOS (18 PDFs made for it, 290 others):
everything equal, every page drawn included, but for one link. That PDF has two
at one place, a thousandth of a point apart, which the stage 1 fix (leaving out
a link equal to the one before) listed once. Linux and Windows: their libraries
have the 48 functions, and nothing has been run there.

| Stage                          | What                                              | Ships on its own |
| ------------------------------ | ------------------------------------------------- | ---------------- |
| 1. Fix what's wrong today      | three bugs found while planning, with tests       | yes              |
| 2. Record what PDFium gives    | an example that writes a PDF's results to files   | yes              |
| 3. Bindings and safe wrapper   | `preview/pdfium/ffi.rs`, unused at first          | with 4           |
| 4. Switch over                 | `pdfium.rs` and `pdf.rs` use it, results compared | with 3           |
| 5. Remove the crate            | `Cargo.toml`, `AGENTS.md`, comments               | yes              |
| Separate: smaller dependencies | candle's tokenizers, `rodio`, `resvg`             | yes              |

---

## Is it worth it?

**Not for build time.** Clean debug builds of the app, one after the other on a
Mac that was busy with other work:

| Build                                                                    | Time  | Compile steps |
| ------------------------------------------------------------------------ | ----- | ------------- |
| As it is now                                                             | 393 s | 824           |
| With the smaller changes below, and `pdfium-render` built as a plain lib | 396 s | 773           |

That's no difference that can be told from noise. `pdfium-render` took 38 s of
compiling in the first one, but beside other crates. ferry-core started the
moment it finished, at 290 s, and other crates were still finishing at 284–289
s, so removing it can't be expected to bring the build forward by more than a
few seconds. Building without the crate at all hasn't been timed.

**What it does give:**

- About 218,000 lines of dependency go, 130,651 of them generated bindings for
  26 versions of PDFium. Ferry calls 48 of the 497 functions the crate binds.
  Three crates only it uses go too: `maybe-owned`, `utf16string`, `vecmath`.
- Moving to another PDFium no longer waits for the crate to support it.
- The file-reading callback is Ferry's, so a failed read can be reported as one
  (stage 1 has the bug this caused).
- One lock for each piece of work instead of one for each PDFium call, and one
  copy fewer of each page drawn.

**What it costs:** several hundred lines of `unsafe` code to look after, and a
check of the headers at each PDFium update.

Stage 1 is worth doing whatever is decided about the rest.

---

## Stage 1: fix what's wrong today

All three were found by reading the code. **None has been reproduced yet**, so
write each test first and see it fail.

1. **A short read is taken for a whole one.** PDFium asks its callback for a
   block and takes any non-zero answer to mean the block is filled. The crate
   calls `Read::read` once and returns how much it got. `PartReader`
   (`device_reader.rs`), used for a PDF stored uncompressed in an archive, gives
   only what's left of its 256 KB window, so a block across the window's edge
   would keep whatever was in the rest of the buffer.
   - Fix: a small `Read + Seek` wrapper round every `Input::Reader` that keeps
     reading until the buffer is full, the file ends or a read fails.
   - Test: a stored PDF of over 1 MB in a ZIP, with text on its last pages,
     reads the same through `zipped_reader` as from its bytes.
   - Left for stage 3: a read that fails part way still can't be reported
     properly, as the crate decides what PDFium is told.
2. **Links can be listed twice.** `FPDFLink_Enumerate` moves its position past
   annotations that aren't links. The crate's iterator adds one to its own count
   instead, so a link after a comment or a form field comes back again.
   - Fix: drop a link equal to the one before it in `links()`. Stage 3's loop
     makes this unnecessary.
   - Test: a page with a text note, then a link, lists one link.
3. **A PDF with newer encryption shows as not encrypted.** The crate knows
   security handler revisions 2, 3 and 4 and gives an error for others, which
   `info()` counts as not encrypted. AES-256 files use revisions 5 and 6.
   - Fix: count only the crate's `Unprotected` as not encrypted. The crate's
     error is for an unknown revision, so it means encrypted.
   - Test: needs a PDF with AES-256 and an empty user password. Check whether
     the `lopdf` in use can write one; if not, keep a small file made with
     another tool and note how it was made.

---

## Stage 2: record what PDFium gives

The two can't be compared in one program: both would load the same library, each
with its own lock, and PDFium must only be called from one thread at a time. So
the old results are written down first and compared with the new ones after.

Add `crates/ferry-core/examples/pdf_dump.rs`, which uses only functions that
stay the same through the switch. For each PDF in a folder it writes to an
output folder:

- `sizes`, `outline`, `info`, and `layer_of` and `text_of` for every page, as
  text with boxes in full;
- for `render`: each page 800 pixels wide, and one tile from the page at 3,000
  pixels wide, each as its size and a checksum, with `--pixels` keeping the
  pixels too, for looking at a difference;
- the error, for a PDF that doesn't open;
- the time each step took, in a separate file so it doesn't show as a
  difference.

It only reads the PDFs, and writes only to the output folder. Give a real
collection as the folder, plus made ones covering:

- pages turned 90, 180 and 270 degrees, and a page whose box doesn't start at
  0,0;
- form fields (text, tick box, list), and a PDF with no form;
- links: to a page, by an action, to the web, to a file, after a note;
- an outline that loops, and one nested more than 64 deep;
- attachments, with a name that isn't ASCII;
- metadata in UTF-16 with emoji, and none at all;
- locked with a password, encrypted without needing one, cut short, not a PDF,
  empty;
- text with characters PDFium has no Unicode for.

---

## Stage 3: bindings and a safe wrapper

`preview/pdfium.rs` stays where it is, with a new `preview/pdfium/ffi.rs` beside
it. `ffi.rs` holds every `unsafe` line; nothing outside it sees a PDFium handle.

### Functions

All 48 are exported by the macOS library in `libs/pdfium`. The Linux and Windows
libraries haven't been checked.

| For         | Functions                                                                                                                                                                                 |
| ----------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Library     | `FPDF_InitLibrary`, `FPDF_GetLastError`                                                                                                                                                   |
| Document    | `FPDF_LoadMemDocument64`, `FPDF_LoadCustomDocument`, `FPDF_CloseDocument`, `FPDF_GetPageCount`, `FPDF_GetPageSizeByIndexF`                                                                |
| Page        | `FPDF_LoadPage`, `FPDF_ClosePage`, `FPDF_GetPageWidthF`, `FPDF_GetPageHeightF`, `FPDF_PageToDevice`                                                                                       |
| Drawing     | `FPDFBitmap_CreateEx`, `FPDFBitmap_FillRect`, `FPDFBitmap_GetBuffer`, `FPDFBitmap_GetStride`, `FPDFBitmap_Destroy`, `FPDF_RenderPageBitmap`                                               |
| Form fields | `FPDFDOC_InitFormFillEnvironment`, `FPDFDOC_ExitFormFillEnvironment`, `FPDF_GetFormType`, `FPDF_FFLDraw`                                                                                  |
| Text        | `FPDFText_LoadPage`, `FPDFText_ClosePage`, `FPDFText_CountChars`, `FPDFText_GetUnicode`, `FPDFText_IsGenerated`, `FPDFText_GetLooseCharBox`                                               |
| Links       | `FPDFLink_Enumerate`, `FPDFLink_GetAnnotRect`, `FPDFLink_GetDest`, `FPDFLink_GetAction`, `FPDFAction_GetType`, `FPDFAction_GetDest`, `FPDFAction_GetURIPath`, `FPDFDest_GetDestPageIndex` |
| Outline     | `FPDFBookmark_GetFirstChild`, `FPDFBookmark_GetNextSibling`, `FPDFBookmark_GetTitle`, `FPDFBookmark_GetDest`, `FPDFBookmark_GetAction`                                                    |
| Info        | `FPDF_GetMetaText`, `FPDF_GetFileVersion`, `FPDF_GetSecurityHandlerRevision`, `FPDFDoc_GetAttachmentCount`, `FPDFDoc_GetAttachment`, `FPDFAttachment_GetName`, `FPDFAttachment_GetFile`   |

Copy each signature from the headers: `scripts/ferry.sh libs` downloads them
with the library (`include/` in the archive) but doesn't keep them. Mind that
`unsigned long`, which is `c_ulong`, is 32 bits on Windows and 64 elsewhere.

### Structs and constants

| Name                | Layout on 64-bit macOS, measured with the headers                          |
| ------------------- | -------------------------------------------------------------------------- |
| `FPDF_FILEACCESS`   | 24 bytes: length at 0, callback at 8, `param` at 16                        |
| `FPDF_FORMFILLINFO` | 280 bytes: `version` at 0, `xfa_disabled` at 136, the last callback at 272 |
| `FS_RECTF`          | 16 bytes, four `f32`: left, **top**, right, bottom                         |
| `FS_SIZEF`          | two `f32`: width, height                                                   |

- `FPDF_FILEACCESS` starts with an `unsigned long`. By the usual alignment rules
  the other offsets are the same on 64-bit Windows; measure it there.
- For `FPDF_FORMFILLINFO`, Ferry sets `version` to 2 and leaves everything else
  zero, as the crate does. A `#[repr(C)]` struct of `version: c_int` and 34
  pointer-sized zeros is enough. The real structure is the same size.
- Constants: `FPDF_ANNOT` 1, `FPDF_REVERSE_BYTE_ORDER` 16, `FPDFBitmap_BGRA` 4;
  errors 2 file, 3 format, 4 password, 5 security, 6 page; actions 1 go to a
  page, 3 web address; form type 0 none.
- Add `preview/pdfium/pdfium_offsets.c`, as `ffmpeg/libav_offsets.c` is, that
  prints these from the headers, and `const` assertions on the sizes in
  `ffi.rs`.

### Loading

Use `libloading`, which ferry-core already has. Look up all 48 functions from
one of `candidates()`; if any is missing, try the next. Leak the library, as
`devices/mtp/ffi.rs` does, so the function pointers are always good. Call
`FPDF_InitLibrary` once and never destroy the library, as now.

### One lock

PDFium's own header says none of it is thread-safe. The crate takes a lock for
each call, several for every character of a page's text.

- One `static LOCK: Mutex<()>`. A public operation (draw a page, read its text,
  open, info) takes it once and holds it until it's done. `FPDF_GetLastError`
  runs under the same hold as the load that failed.
- `ffi.rs` gives out a `Held` token with the lock. Every PDFium call is a method
  on it or takes it, so calling without the lock doesn't compile.
- Pages, text pages and bitmaps borrow `Held`, so they can't outlive it. They
  close without locking. Only `Doc`'s `Drop` takes the lock, so a `Doc` must
  never be dropped while it's held: a std `Mutex` locked twice by one thread
  hangs or panics.
- `find` over a whole PDF takes the lock a page at a time, so drawing gets a
  turn.
- Lock order: `DOCS`, then PDFium, then whatever the device takes to read. The
  callback runs with PDFium's lock held, so nothing in `Device` may call PDFium.
  This is so today.
- After a panic, take the poisoned lock with `into_inner`, as `DOCS` does.

The trade-off: a page with a great deal of text holds up drawing until it's
read, where the crate let calls in between. Stage 4 measures it.

### Documents

```rust
pub struct Doc {
    handle: FPDF_DOCUMENT,
    form: Option<Form>,      // the handle, and the boxed FORMFILLINFO PDFium points to
    source: Source,          // the bytes, or the boxed reader and its FILEACCESS
}
```

- `Drop` takes the lock, then closes the form
  (`FPDFDOC_ExitFormFillEnvironment`), then the document. The fields go after
  that, so PDFium never sees freed bytes.
- The form's struct, the reader and the `FILEACCESS` are boxed: PDFium keeps
  their addresses, so they mustn't move.
- Open the form as the crate does: with every document, closed at once if its
  type is none. The crate never calls `FORM_OnAfterLoadPage` or
  `FORM_OnBeforeClosePage`; leave them out too, so pages are drawn the same.
- `unsafe impl Send + Sync for Doc`, with a comment that the lock is why. The
  reader must be `Send`, as `PdfRead` already asks.

### The reading callback

- Wrap the body in `catch_unwind` and return 0 after a panic. `libav.rs`'s
  `io_read` is the pattern.
- Seek, then `read_exact`. Return 1 only when the whole block was read, else 0.
  The header promises a block is never empty or past the end of the file.
- Find the file's length with a seek; an error there is an error opening, not a
  length of 0 as in the crate. On Windows a file over 4 GB doesn't fit the
  length: refuse it with a plain message, not a cut-off number.
- Keep the last read error beside the reader, so that opening can say "Couldn't
  read the PDF: the phone was disconnected", not "This isn't a PDF".

### Strings

- Titles, metadata and attachment names are UTF-16LE, their lengths given **in
  bytes**, with the ending zero counted. Ask for the length, make a `Vec<u16>`,
  ask again, and use the shorter of the two lengths (the crate panics when they
  differ).
- A web address from `FPDFAction_GetURIPath` is bytes ending in a zero. One that
  isn't UTF-8 is no link, as now.
- Cut the zeros off the end. Empty, or not valid UTF-16, means none, as now.

---

## Stage 4: switch over

Keep the names and results ferry-ui uses: `pdfium()`, `Doc`, `Key`, `doc`,
`Input`, `reader_of`, `zipped_reader`, `sizes`, `render`, `text_of`, `PageText`,
`Link`, `openable`, and in `pdf.rs` `outline`, `info`, `find`, `marks`, `links`.
ferry-ui shouldn't need a change.

Some functions only ferry-core uses do change:

- `page`, `page_text(&PdfPage)` and `links(&PdfPage)` go inside, as a page can't
  leave the lock. `pdf::links` calls a new `links_of(doc, n)`.
- `open(pdfium, &[u8])` is only for tests: make it
  `open(Vec<u8>) -> Result<Doc, _>`.
- `outline` walks the bookmarks in `ffi.rs`'s safe types, with the same limits
  (`LEVELS_MAX`, `HEADINGS_MAX`).

Take care to keep:

- **Size drawn:** the scale is `w / page width`, and the height is
  `(page height × scale).round()`. Compute in `f32` as the crate does, or a page
  can come out a pixel different.
- **Drawing order:** fill white, `FPDF_RenderPageBitmap`, then `FPDF_FFLDraw`
  when there's a form, both with `FPDF_ANNOT | FPDF_REVERSE_BYTE_ORDER`. For a
  tile, the whole page's size with the start at (−x, −y).
- **Rows:** copy them straight from PDFium's buffer into the result by its
  stride. The crate copies the whole picture once more first.
- **Boxes:** `FPDF_PageToDevice` onto a 10,000 × 10,000 square with no turn
  asked for; PDFium applies the page's own.
- **Sizes:** if `FPDF_GetPageSizeByIndexF` fails, load the page, else 612 × 792.
- **Characters:** a value that isn't a `char` becomes U+FFFD; a generated
  character has no box.
- **Links:** the destination first, then the action's, then the web address.
  Position starts at 0 and only PDFium moves it.
- **Version:** `n / 10`.`n % 10`, or none when the call fails.
- **Encrypted:** any revision but −1.
- **Messages:** the same for no PDFium, locked and not a PDF.

### Compare

1. Run `pdf_dump` after stage 1 but before the switch, then after it, on the
   same folder and the same `libs/pdfium`.
2. `diff` the two outputs. Everything should be equal, pixels included. Explain
   any difference in the commit; don't widen a tolerance to hide it.
3. Compare the times: opening, drawing, all text of a long PDF. Then draw pages
   while a search runs on a long PDF, for the wait the lock adds.

### Tests to add

- The callback: a reader giving a few bytes at a time works; one that fails, and
  one that panics, give an error and don't stop the app.
- Eight threads drawing, reading text and dropping documents of three PDFs at
  once, with the cache holding two.
- A `Doc` dropped with a form and with a reader. Run these once with
  AddressSanitizer, which needs a nightly Rust. It sees only what goes through
  the allocator from PDFium's side, as PDFium isn't built with it.
- A library without one of the functions counts as no PDFium.

Then run:

```sh
cargo test -p ferry-core
cargo test -p ferry-core --features fsd,archive,libav,grpc
cargo test -p ferry-ui && cargo clippy -p ferry-ui --all-targets
scripts/ferry.sh build --debug
```

And in the app, by hand: scroll and zoom a long PDF, select and copy text, find,
follow a link and an outline entry, open the Info tab, fill-in forms shown, a
PDF on a phone, and one in a ZIP.

---

## Stage 5: remove the crate

- `crates/ferry-core/Cargo.toml`: remove `pdfium-render`. Check in `Cargo.lock`
  that `maybe-owned`, `utf16string` and `vecmath` went and nothing else moved.
- `AGENTS.md`, PDFium: it says "`pdfium-render` with the `pdfium_8125` bindings"
  and to keep the scripts' version and the cargo feature in step. Say instead
  that the bindings are written by hand in `preview/pdfium/ffi.rs`, and that a
  new version means running `pdfium_offsets.c` and comparing the signatures.
- `ffi.rs`'s notes: the PDFium version, where the headers are, and the lock
  rules.
- `THIRD_PARTY_NOTICES.md` lists PDFium itself, which stays.

Stages 3 and 4 are one commit, as unused bindings would give warnings. Stage 5
can be in it or follow. To go back, revert them; the stage 1 fixes stay.

### Platforms

| Platform | What to check                                                                                         |
| -------- | ----------------------------------------------------------------------------------------------------- |
| macOS    | all of the above; the bundled library in `Contents/Frameworks`                                        |
| Linux    | CI fetches PDFium and runs ferry-core's tests: confirm these ran, as they pass by skipping without it |
| Windows  | the 48 exports, `c_ulong` as 32 bits, a file over 4 GB refused, a spooled copy deleted after closing  |

---

## Separate: the smaller dependencies

These don't depend on the bindings, or on each other. They were built in a copy
of the repo on macOS, where they compile. No tests were run and the app wasn't
opened. They make the dependency list shorter; the build times above show no
gain.

1. **candle's tokenizers.** Ferry's model reads pictures, not text. Remove
   `tokenizers` from `vendor/candle-core/Cargo.toml` and `pub mod tokenizer;`
   from its `src/quantized/mod.rs`, and say so in `vendor/README.md`, which now
   says that builds without CUDA compile the same code as crates.io's. One more
   change to carry to the next candle. Check with the `the_ai_model` tests in
   ferry-core and fs-daemon.
2. **`resvg` 0.45 → 0.49** in ferry-ui, the version GPUI brings, so it's built
   once. Only `app_icon.rs` uses it. Check the icons it draws by eye.
3. **`rodio` 0.20 → 0.23**, with only its `playback` feature. `player/audio.rs`
   changes: `DeviceSinkBuilder::open_default_sink()` and `Player::connect_new`,
   samples as `f32`, and the channel count and rate as `NonZero`. Listen to it:
   play, pause, seek, volume, speed, and a headset plugged in while playing.
   Check Linux and Windows too.

## Not planned

- **PDF reading of Ferry's own.** Fonts, colour, damaged files: far too much,
  and PDFium does it well.
- **Building PDFium in.** It would make the build slower and the app depend on
  it to start.
- **Replacing candle, tantivy, GPUI, SQLite, rustls or UnRAR.** Each does far
  more of its work for Ferry than `pdfium-render` does, and would take much more
  than this to replace.
- **Filling in forms, editing or printing PDFs.** The bindings cover what Ferry
  does now. Add a function when something needs it.
