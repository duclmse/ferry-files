//! Ferry's logic that needs nothing of the computer it runs on: no files, devices, threads or C
//! libraries, so it builds for the web page too (wasm32). ferry-core re-exports each module under
//! its old name and builds on it; what reads disks or phones stays there.
//!
//! - `cron`: cron schedules (`*/15 9-17 * * mon-fri`), for script rules.
//! - `entry`: a listed item, "/a/b" paths and the order of names.
//! - `find`: the Find box's options and name filter.
//! - `rename`: renaming rules and the names they give.
//! - `fsd_query`: searches in fsd's syntax, and completing a word of one.
//! - `books`: EPUB books in memory, their XML, chapters as text, names in another case.
//! - `diff`: texts compared line by line, and patches.
//! - `office`: Word documents, spreadsheets and CSV files read for the preview.
//! - `similar`: pictures' perceptual hashes, and the groups of those alike.
//! - `tar`: a tar archive's entries, read from its stream a step at a time.
//! - `zip`: zip files read a part at a time (from bytes, a reader or parts fetched over HTTP) and
//!   written.
//!
//! Zip files and what reads them (EPUB books, Office documents) are behind the `zip` feature, on
//! unless turned off.

pub mod books;
pub mod cron;
pub mod diff;
pub mod entry;
pub mod find;
pub mod fsd_query;
#[cfg(feature = "zip")]
pub mod office;
pub mod rename;
pub mod similar;
pub mod tar;
#[cfg(feature = "zip")]
pub mod zip;
