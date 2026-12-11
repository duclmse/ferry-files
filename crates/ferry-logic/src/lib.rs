//! Ferry's logic that needs nothing of the computer it runs on: no files, devices, threads or C
//! libraries, so it builds for the web page too (wasm32). ferry-core re-exports each module under
//! its old name and builds on it; what reads disks or phones stays there.
//!
//! - `entry`: a listed item, "/a/b" paths and the order of names.
//! - `find`: the Find box's options and name filter.
//! - `rename`: renaming rules and the names they give.
//! - `fsd_query`: searches in fsd's syntax, and completing a word of one.
//! - `books`: EPUB books in memory, their XML, chapters as text, names in another case.
//! - `diff`: texts compared line by line, and patches.
//! - `office`: Word documents, spreadsheets and CSV files read for the preview.
//!
//! What reads zip files (EPUB books, Office documents) is behind the `zip` feature, on unless
//! turned off, as the web page's build does.

pub mod books;
pub mod diff;
pub mod entry;
pub mod find;
pub mod fsd_query;
#[cfg(feature = "zip")]
pub mod office;
pub mod rename;
