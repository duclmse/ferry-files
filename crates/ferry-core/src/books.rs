//! EPUB books: the book in memory (`epub`), the XML tokenizer its edits splice by (`xml`), work
//! on many books at once (`batch`), and chapter names in another case (`case`). The editor's
//! commands are the UI's.

pub mod batch;
pub mod case;
pub mod epub;
pub mod library;
pub mod rich;
pub mod xml;
