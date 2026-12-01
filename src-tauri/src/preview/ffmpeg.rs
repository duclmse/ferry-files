//! The command that gets a file ready to play through ffmpeg; the rest is ferry-core's
//! (`preview::ffmpeg`).

pub use ferry_core::preview::ffmpeg::*;

use crate::{platform, AppState};
use tauri::State;

/// Gets a file the web view can't play ready to play through ffmpeg. `can`: the codecs the web
/// view can play (`copied_codec`). `convert`: convert even what could be copied, as the web view
/// turned down the copy.
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn media_stream(
    state: State<'_, AppState>,
    src: String,
    path: String,
    size: u64,
    can: Vec<String>,
    convert: bool,
) -> Result<Opened, String> {
    let dev = state.source(Some(&src))?;
    crate::blocking(move || {
        let input = if src == "mac" {
            serve::Input::File(platform::native(&path))
        } else {
            serve::Input::Device(dev, path, size)
        };
        open(input, &can, convert)
    })
    .await
}
