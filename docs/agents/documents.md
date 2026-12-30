# PDF and EPUB

Paths are in `crates/ferry-core/src` unless they say otherwise. The root
`AGENTS.md` applies here too.

- **PDFium** is loaded at runtime (`preview/pdf/pdfium.rs`), from the bundle or
  `libs/pdfium` (`scripts/ferry.sh libs`, `ferry.ps1` on Windows). Its bindings
  are written by hand in `preview/pdf/pdfium/ffi.rs`, for the version the scripts
  fetch (8125) and only the functions used; all `unsafe` PDFium code stays
  there, behind its one lock (`Doc::hold`). Moving to another version means
  running `preview/pdf/pdfium/pdfium_offsets.c` against its headers, comparing the
  functions' declarations, and comparing what the `pdf_dump` example writes
  before and after. It is the only PDF reader in the app (lopdf is a
  dev-dependency, for building test PDFs), so the rest of the app must not
  require it: without it there is no PDF preview. The last two PDFs opened stay
  open (`pdfium::doc`), so a page doesn't parse the file again. Searching,
  marking and selecting text read the same PDFium text, so the matches listed
  are the ones marked and the text selected is the text searched. Page links go
  to their page, and only http, https and mailto addresses are opened
  (`pdfium::openable`).
- **A PDF's contents list** is edited by `preview/pdf/outline.rs`, over the bytes
  `preview/pdf/file.rs` reads itself, as PDFium can't write an outline. Showing
  a PDF stays with PDFium. Saving adds an update
  after the file's own bytes, which stay as they are, and refuses encrypted,
  signed and damaged PDFs. The reader's side is `pdf/outline.rs` in ferry-ui;
  `preview/pdfs.rs` there keeps changes not saved while other files are shown.
- **A PDF is made smaller** by `preview/pdf/shrink.rs`, which writes a new file from
  what `pdf/file.rs` reads and must leave every page looking the same: check a
  change to it with its `real_pdfs` test, which compares pages drawn by PDFium.
  Reduce file size… in the pane's menu (`pane/shown.rs`) asks whether it goes
  beside the PDF or in its place.
- **A PDF's pages** are turned, moved, deleted, extracted and merged by
  `preview/pdf/pages.rs`, which writes a whole new file, so a page deleted is
  gone from it, and clears up the links, headings and form fields that named
  that page. It refuses encrypted and signed PDFs and XFA forms. The reader's
  side is `pdf/pages.rs` in ferry-ui: a draft, which isn't open at the same time
  as the contents'. `preview/pdf/write.rs` writes the file for it and for
  `shrink`; check a change with both their `real_pdfs` tests.
- **A locked PDF** opens with the password typed for it (`password::of`, by the
  path `password::place` gives, for one in an archive too). Remove password…
  (`preview/pdf/unlock.rs`) makes a file without it: PDFium decrypts it
  (`Held::write_unlocked`), so don't add cryptography of Ferry's own, and
  `write` writes it again, without what's no longer used. The other PDF
  tools still refuse an encrypted PDF. Check a change with its `real_pdfs` test.
- **EPUB edits splice the original text.** `crates/ferry-core/src/books/epub.rs`
  edits by byte ranges from `books/xml.rs` tokens, so untouched markup keeps its
  exact bytes. Don't re-serialize whole documents with a DOM library. Validate
  edited XHTML/OPF with `xml::check` before storing it, and write error messages
  in plain language that name the line.
- **The EPUB editor is Rust only.** Don't bring back a JavaScript editor.
