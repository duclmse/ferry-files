//! EPUB books: the book in memory (`epub`), the XML tokenizer its edits splice by (`xml`), a
//! chapter's text as blocks to show (`rich`), chapter names in another case (`case`), and a
//! reading place found again in another view of a chapter (`place`).

pub mod case;
#[cfg(feature = "zip")]
pub mod epub;
pub mod place;
#[cfg(feature = "zip")]
pub mod rich;
pub mod xml;
