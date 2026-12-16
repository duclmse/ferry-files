//! EPUB books: the book in memory (`epub`), the XML tokenizer its edits splice by (`xml`), and
//! chapter names in another case (`case`). All are ferry-logic's. The editor's commands are the
//! UI's.

pub use ferry_logic::books::{case, epub, place, rich, xml};

#[cfg(test)]
mod epub_tests;
