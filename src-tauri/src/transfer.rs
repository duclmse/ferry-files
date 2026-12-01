//! The commands that copy, move, compare and sync files; the work is ferry-core's (`transfer`),
//! which reports progress here to be sent on as "transfer" events.

pub(crate) use ferry_core::transfer::*;

use crate::*;

/// Copies (or moves) files and folders, folders with everything in them, into `to_dir`. A folder
/// that already exists there is merged into; a file that already exists is skipped, never
/// replaced. Moving copies each file, then removes the original (backed up, like any delete), then
/// removes the folders it emptied. Sends "transfer" events; `cancel_transfer(job)` stops it after
/// the current file.
#[tauri::command(rename_all = "snake_case")]
#[allow(clippy::too_many_arguments)]
pub(super) async fn transfer(
    app: AppHandle,
    state: State<'_, AppState>,
    job: u32,
    from_src: String,
    paths: Vec<String>,
    to_src: String,
    to_dir: String,
    mode: String,
    resume: Option<bool>,
    verify: Option<bool>,
) -> Result<TransferReport, String> {
    use tauri::Emitter;
    let (a, b) = (state.source(Some(&from_src))?, state.source(Some(&to_src))?);
    let opts = Opts {
        moving: mode == "move",
        resume: resume.unwrap_or(false),
        verify: verify.unwrap_or(false),
        replace: mode == "replace",
    };
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    state.jobs.lock().unwrap().insert(job, stop.clone());
    let same = from_src == to_src;
    let r = blocking(move || {
        run_transfer(&a, &b, same, job, &paths, &to_dir, opts, &stop, |p| {
            let _ = app.emit("transfer", p);
        })
    })
    .await;
    state.jobs.lock().unwrap().remove(&job);
    r
}

/// Marks for the items of two folders against each other (see `Marks`). Files are compared by
/// size, and with `content` by their bytes too; folders by what's in them, by size.
#[tauri::command(rename_all = "snake_case")]
pub(super) async fn compare_marks(
    state: State<'_, AppState>,
    a_src: String,
    a_dir: String,
    b_src: String,
    b_dir: String,
    hidden: bool,
    content: bool,
) -> Result<Marks, String> {
    let (a, b) = (state.source(Some(&a_src))?, state.source(Some(&b_src))?);
    refuse_nested(a_src == b_src, &a_dir, &b_dir)?;
    blocking(move || mark_dirs(&a, &a_dir, &b, &b_dir, hidden, content)).await
}

/// What `sync` would copy from `from_dir` to `to_dir`, and what differs.
#[tauri::command(rename_all = "snake_case")]
pub(super) async fn compare(
    state: State<'_, AppState>,
    from_src: String,
    from_dir: String,
    to_src: String,
    to_dir: String,
    hidden: bool,
) -> Result<CompareReport, String> {
    let (a, b) = (state.source(Some(&from_src))?, state.source(Some(&to_src))?);
    refuse_nested(from_src == to_src, &from_dir, &to_dir)?;
    blocking(move || compare_report(&a, &from_dir, &b, &to_dir, hidden)).await
}

/// Syncs `to_dir` from `from_dir`, at any depth: copies what's missing; with mode "update" also
/// replaces files that differ; with "mirror" also removes the `remove` items found only in the
/// target. Whatever is replaced or removed is backed up first. Sends "transfer" events like
/// `transfer`.
#[tauri::command(rename_all = "snake_case")]
#[allow(clippy::too_many_arguments)]
pub(super) async fn sync(
    app: AppHandle,
    state: State<'_, AppState>,
    job: u32,
    from_src: String,
    from_dir: String,
    to_src: String,
    to_dir: String,
    hidden: bool,
    verify: Option<bool>,
    mode: Option<String>,
    remove: Option<Vec<String>>,
) -> Result<TransferReport, String> {
    use tauri::Emitter;
    let mode = match mode.as_deref() {
        None | Some("copy") => SyncMode::Copy,
        Some("update") => SyncMode::Update,
        Some("mirror") => SyncMode::Mirror,
        Some(m) => return Err(format!("Unknown sync mode: {m}")),
    };
    let (a, b) = (state.source(Some(&from_src))?, state.source(Some(&to_src))?);
    refuse_nested(from_src == to_src, &from_dir, &to_dir)?;
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    state.jobs.lock().unwrap().insert(job, stop.clone());
    let r = blocking(move || {
        let opts = Opts {
            verify: verify.unwrap_or(false),
            ..Opts::default()
        };
        run_sync(
            &a,
            &b,
            &from_dir,
            &to_dir,
            hidden,
            mode,
            &remove.unwrap_or_default(),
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

#[tauri::command(rename_all = "snake_case")]
pub(super) fn cancel_transfer(state: State<'_, AppState>, job: u32) {
    if let Some(stop) = state.jobs.lock().unwrap().get(&job) {
        stop.store(true, Ordering::Relaxed);
    }
}
