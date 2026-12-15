//! EPUB books: the book in memory (`epub`), the XML tokenizer its edits splice by (`xml`), work
//! on many books at once (`batch`), and chapter names in another case (`case`). All but
//! `batch` and `library` are ferry-logic's. The editor's
//! commands are the UI's.

pub mod batch;
pub mod library;

pub use ferry_logic::books::{case, epub, place, rich, xml};

#[cfg(test)]
mod epub_tests;
