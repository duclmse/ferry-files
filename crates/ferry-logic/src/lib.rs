//! Ferry's logic that needs nothing of the computer it runs on: no files, devices, threads or C
//! libraries, so it builds for the web page too (wasm32). ferry-core re-exports each module under
//! its old name and builds on it; what reads disks or phones stays there.
//!
//! - `code`: JSON, XML and CSS laid out or made small, for the editor's Format and Minify.
//! - `cron`: cron schedules (`*/15 9-17 * * mon-fri`), for script rules.
//! - `entry`: a listed item, "/a/b" paths and the order of names.
//! - `find`: the Find box's options and name filter.
//! - `panes`: the tree of panes that share a tab.
//! - `quick`: quick open's matching of file paths by the words typed.
//! - `rename`: renaming rules and the names they give.
//! - `fsd_query`: searches in fsd's syntax, and completing a word of one.
//! - `git`: what `git status` says, by path.
//! - `books`: EPUB books in memory, their XML, chapters as text, names in another case.
//! - `diff`: texts compared line by line, and patches.
//! - `office`: Word documents, spreadsheets and CSV files read for the preview.
//! - `similar`: pictures' perceptual hashes, and the groups of those alike.
//! - `tar`: a tar archive's entries, read from its stream a step at a time.
//! - `treemap`: sizes laid out as tiles that fill a rectangle.
//! - `zip`: the ferry-zip crate, which reads zip files a part at a time and writes them.
//! - `web`: fsd's web page's WebAssembly exports, feature `web` (`web/NOTES.md`).
//!
//! Zip files and what reads them (EPUB books, Office documents) are behind the `zip` feature, on
//! unless turned off.

pub mod books;
pub mod code;
pub mod cron;
pub mod diff;
pub use ferry_text as encoding;
pub mod entry;
pub mod find;
pub mod fsd_query;
pub mod git;
#[cfg(feature = "zip")]
pub mod office;
pub mod panes;
pub mod quick;
pub mod rename;
pub mod similar;
pub mod tar;
pub mod treemap;
// The page's exports, unsafe and `no_mangle`: never in the app's build, only the page's.
#[cfg(feature = "web")]
pub mod web;
#[cfg(feature = "zip")]
pub use ferry_zip as zip;
