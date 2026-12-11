//! EPUB books: the book in memory (`epub`), the XML tokenizer its edits splice by (`xml`), a
//! chapter's text as blocks to show (`rich`), and chapter names in another case (`case`).

pub mod case;
#[cfg(feature = "zip")]
pub mod epub;
#[cfg(feature = "zip")]
pub mod rich;
pub mod xml;
