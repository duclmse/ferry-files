//! The photo import command; the work is ferry-core's (`import`).

pub(super) use ferry_core::import::*;

use super::*;
use crate::transfer::{Opts, TransferReport};

/// Copies (or, with `moving`, moves: originals backed up) the photos and videos under `from_dir`
/// into folders under `to_dir` by the date each was taken (see `folder_for`). Sends "transfer"
/// events like `transfer`; stopped by `cancel_transfer`.
#[tauri::command(rename_all = "snake_case")]
#[allow(clippy::too_many_arguments)]
pub(super) async fn import_photos(
    app: AppHandle,
    state: State<'_, AppState>,
    job: u32,
    from_src: String,
    from_dir: String,
    to_src: String,
    to_dir: String,
    pattern: String,
    hidden: bool,
    moving: bool,
    verify: Option<bool>,
) -> Result<TransferReport, String> {
    use tauri::Emitter;
    let (a, b) = (state.source(Some(&from_src))?, state.source(Some(&to_src))?);
    crate::transfer::refuse_nested(from_src == to_src, &from_dir, &to_dir)?;
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    state.jobs.lock().unwrap().insert(job, stop.clone());
    let r = blocking(move || {
        let opts = Opts {
            moving,
            verify: verify.unwrap_or(false),
            ..Opts::default()
        };
        run_import(
            &a,
            &b,
            &from_dir,
            &to_dir,
            &pattern,
            hidden,
            job,
            opts,
            &stop,
            |p| {
                let _ = app.emit("transfer", p);
            },
        )
    })
    .await;
    state.jobs.lock().unwrap().remove(&job);
    r
}
