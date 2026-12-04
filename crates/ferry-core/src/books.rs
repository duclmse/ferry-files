//! EPUB books: the book in memory (`epub`), the XML tokenizer its edits splice by (`xml`) and work
//! on many books at once (`batch`). The editor's commands are the UI's.

pub mod batch;
pub mod epub;
pub mod library;
pub mod rich;
pub mod xml;
