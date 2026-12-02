//! The duplicates command; the search is ferry-core's (`dupes`).

pub(super) use ferry_core::dupes::*;

use super::*;

/// How far along the search is, sent as the "dupes" event.
#[derive(Clone, Serialize)]
struct DupeProgress {
    job: u32,
    text: String,
}

/// Finds files with the same content under the `folders` (source, folder) given. Stopped by
/// `cancel_transfer` with the same `job`; progress goes out as the "dupes" event.
#[tauri::command(rename_all = "snake_case")]
pub(super) async fn duplicates(
    app: AppHandle,
    state: State<'_, AppState>,
    job: u32,
    folders: Vec<(String, String)>,
    hidden: bool,
    min_size: u64,
) -> Result<Dupes, String> {
    use tauri::Emitter;
    let mut devs = vec![];
    for (src, dir) in folders {
        devs.push((state.source(Some(&src))?, dir));
    }
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    state.jobs.lock().unwrap().insert(job, stop.clone());
    let s = stop.clone();
    let r = blocking(move || {
        Ok(find_dupes(&devs, hidden, min_size, &s, |text| {
            let _ = app.emit("dupes", DupeProgress { job, text });
        }))
    })
    .await;
    state.jobs.lock().unwrap().remove(&job);
    r
}
