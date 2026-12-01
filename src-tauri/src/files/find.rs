//! Finding files: by name in fsd's index (the palette's `:`), or by walking a folder (the books
//! library).

use super::*;
pub(crate) use ferry_core::files::find::*;

/// A page of what fsd found for the palette's `:`.
#[derive(Serialize)]
pub(crate) struct FoundFiles {
    pub(crate) entries: Vec<Entry>,
    /// The offset to ask for more with; None when there are no more.
    pub(crate) next: Option<u32>,
}

/// Files and folders on the computer that fit `text` (fsd's search syntax), from fsd's index
/// (the palette's `:`): up to `max` (100 when not given) from fsd's `offset`th on, in fsd's
/// order. Err says why not (fsd isn't running, still indexing, can't read the search, or this
/// build has no fsd).
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn find_files(
    text: String,
    offset: Option<u32>,
    max: Option<u32>,
) -> Result<FoundFiles, String> {
    #[cfg(feature = "fsd")]
    {
        let (offset, max) = (offset.unwrap_or(0), max.unwrap_or(100).clamp(1, 1000));
        blocking(move || {
            crate::fsd::find(&text, offset, max).map(|f| FoundFiles {
                entries: f.entries,
                next: f.next,
            })
        })
        .await
    }
    #[cfg(not(feature = "fsd"))]
    {
        let _ = (text, offset, max);
        Err("This build of the app has no fsd searches.".into())
    }
}

/// Asks where to save, then writes everything fsd finds for `text` there as an Everything file
/// list (.efu). None when cancelled; otherwise the file (app path) and how many it holds.
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn find_files_efu(
    app: tauri::AppHandle,
    text: String,
) -> Result<Option<(String, u64)>, String> {
    #[cfg(feature = "fsd")]
    {
        use tauri_plugin_dialog::DialogExt;
        blocking(move || {
            let Some(file) = app
                .dialog()
                .file()
                .add_filter("Everything file lists", &["efu"])
                .set_file_name("Found.efu")
                .blocking_save_file()
                .and_then(|f| f.into_path().ok())
            else {
                return Ok(None);
            };
            let n = crate::fsd::save_efu(&text, &file)?;
            Ok(Some((crate::platform::app_path(&file), n)))
        })
        .await
    }
    #[cfg(not(feature = "fsd"))]
    {
        let _ = (app, text);
        Err("This build of the app has no fsd searches.".into())
    }
}

/// Shows a file or folder on this computer in its folder, in Finder (File Explorer, Files).
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn reveal(path: String) -> Result<(), String> {
    blocking(move || {
        let local = crate::platform::native(&path);
        tauri_plugin_opener::reveal_item_in_dir(&local)
            .map_err(|e| format!("Can't show {}: {e}", local.display()))
    })
    .await
}

/// Opens the system's own window about a file or folder on this computer: Get Info in Finder,
/// Properties in File Explorer, or the file manager's Properties elsewhere.
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn show_properties(app: tauri::AppHandle, path: String) -> Result<(), String> {
    blocking(move || {
        crate::platform::show_properties(
            |f| app.run_on_main_thread(f).map_err(|e| e.to_string()),
            &crate::platform::native(&path),
        )
    })
    .await
}

/// Shows a file in Quick Look, in its own window (elsewhere than macOS, opens it in its default
/// app). A device file is copied first.
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn quick_look(
    state: State<'_, AppState>,
    src: String,
    path: String,
) -> Result<(), String> {
    let mac = src == "mac";
    let dev = state.source(Some(&src))?;
    blocking(move || crate::platform::quick_look(&local_copy(&dev, mac, &path)?)).await
}
