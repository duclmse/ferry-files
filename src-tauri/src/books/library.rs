//! Books, many at a time: the commands for the library, checks, info changes and shrinking. The
//! work is ferry-core's (`books::library`).

use super::{batch, epub};
use crate::*;
use ferry_core::books::library as lib;
use ferry_core::files::find::Matches;

/// Every EPUB under `dir`, nearest first.
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn library(
    state: State<'_, AppState>,
    src: String,
    dir: String,
    hidden: bool,
) -> Result<Matches, String> {
    let dev = state.source(Some(&src))?;
    blocking(move || Ok(lib::library(&dev, &dir, hidden))).await
}

/// A book's title, authors and so on, for the library. Remembered on the Mac until the file changes.
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn book_info(
    state: State<'_, AppState>,
    src: String,
    path: String,
    size: u64,
    mtime: i64,
) -> Result<batch::Info, String> {
    if let Some(i) = batch::cached(&src, &path, size, mtime) {
        return Ok(i);
    }
    let dev = state.source(Some(&src))?;
    blocking(move || lib::info(&src, &dev, &path, size, mtime)).await
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn book_check(
    state: State<'_, AppState>,
    src: String,
    path: String,
) -> Result<Vec<epub::Issue>, String> {
    let dev = state.source(Some(&src))?;
    blocking(move || lib::check(&dev, &path)).await
}

#[derive(Serialize)]
pub(crate) struct Changed {
    changed: bool,
    backup: bool,
}

/// Changes a book's info (see `batch::Change`) and writes it back, backing up the old file.
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn book_change(
    state: State<'_, AppState>,
    src: String,
    path: String,
    change: batch::Change,
) -> Result<Changed, String> {
    let dev = state.source(Some(&src))?;
    blocking(move || {
        let (changed, backup) = lib::change(&dev, &path, &change)?;
        Ok(Changed { changed, backup })
    })
    .await
}

#[derive(Serialize)]
pub(crate) struct ShrinkResult {
    #[serde(flatten)]
    shrunk: batch::Shrunk,
    /// The smaller copy, made next to the book; None when it wouldn't be smaller.
    path: Option<String>,
}

/// Makes a smaller copy of a book next to it, named "… (smaller).epub". The book itself is left alone.
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn book_shrink(
    state: State<'_, AppState>,
    src: String,
    path: String,
    max_side: u32,
    quality: u8,
) -> Result<ShrinkResult, String> {
    let dev = state.source(Some(&src))?;
    blocking(move || {
        let (shrunk, path) = lib::shrink(&dev, &path, max_side, quality)?;
        Ok(ShrinkResult { shrunk, path })
    })
    .await
}
