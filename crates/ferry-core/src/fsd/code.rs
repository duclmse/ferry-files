//! fsd's code index: the folders it has the pieces of text files for, and what it says of one
//! when Find in folder looks there.

use super::*;
use crate::platform;
use fs_protocol::code::{CodeAnswer, CodeFolder};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

/// How long a search waits for the index before reading the files itself.
const ASK: Duration = Duration::from_secs(3);
/// How long fsd has to say what its code folders are, and to change them.
const LIST: Duration = Duration::from_secs(5);
const CHANGE: Duration = Duration::from_secs(30);

/// What fsd says of `folder` (the computer's path) for a search. None when there's no fsd to
/// ask, it's too old, it didn't answer in time, or `stop` was set.
pub(crate) fn files(
    folder: String,
    all_of: Vec<String>,
    any_of: Vec<Vec<String>>,
    hidden: bool,
    stop: &AtomicBool,
) -> Option<CodeAnswer> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?;
    rt.block_on(async {
        let ask = async {
            let mut fsd = IpcClient::connect(&ipc_path()).await.ok()?;
            fsd.code_files(folder, all_of, any_of, hidden).await.ok()
        };
        let mut ask = std::pin::pin!(ask);
        let started = Instant::now();
        while started.elapsed() < ASK && !stop.load(Ordering::Relaxed) {
            if let Ok(answer) = tokio::time::timeout(Duration::from_millis(50), &mut ask).await {
                return answer;
            }
        }
        None
    })
}

fn in_time<T>(time: Duration, ask: impl Future<Output = Result<T, String>>) -> Result<T, String> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    rt.block_on(async { tokio::time::timeout(time, ask).await })
        .map_err(|_| "Ferry Service took too long to answer.".to_string())?
}

/// The code folders (app paths) after `request`, one of the three that answer with them.
async fn ask_folders(fsd: &mut Client, request: Request) -> Result<Vec<CodeFolder>, String> {
    match fsd.request(request).await? {
        Response::CodeFolders(mut folders) => {
            for f in &mut folders {
                f.path = app_path(Path::new(&f.path));
            }
            Ok(folders)
        }
        _ => Err("Ferry Service answered something else.".into()),
    }
}

/// The code folders. Ok(None) without an fsd that has them: none is running, or it's an older
/// one.
pub fn folders() -> Result<Option<Vec<CodeFolder>>, String> {
    in_time(LIST, async {
        let Ok(mut fsd) = Client::connect().await else {
            return Ok(None);
        };
        match fsd.0.request(Request::CodeFolders).await {
            Ok(Response::CodeFolders(mut folders)) => {
                for f in &mut folders {
                    f.path = app_path(Path::new(&f.path));
                }
                Ok(Some(folders))
            }
            Err(IpcClientError::Decode(DecodeError::VersionMismatch(_))) => Ok(None),
            Ok(_) => Err("Ferry Service answered something else.".into()),
            Err(e) => Err(said(e)),
        }
    })
}

/// How a folder stands with the code index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodeOf {
    /// The code folder it is, or is in.
    pub folder: Option<CodeFolder>,
    /// The folder asked about is that code folder itself.
    pub own: bool,
    /// It's in a watch path, so adding it changes no watch path.
    pub watched: bool,
}

/// `dir` (an app path) as fsd has it: resolved, in the computer's way.
fn resolved(dir: &str) -> Option<String> {
    let real = std::fs::canonicalize(platform::native(dir)).ok()?;
    Some(
        platform::native(&app_path(&real))
            .to_string_lossy()
            .into_owned(),
    )
}

/// How the computer's folder `dir` (an app path) stands. None when it can't have an index:
/// it's no folder of the computer's, or there's no fsd that has them.
pub fn of(dir: &str) -> Option<CodeOf> {
    if crate::inside::is_inside(dir) || !platform::native(dir).is_dir() {
        return None;
    }
    let dir = resolved(dir)?;
    let folders = folders().ok()??;
    let folder = folders
        .into_iter()
        .filter(|f| covers(&platform::native(&f.path).to_string_lossy(), &dir))
        .max_by_key(|f| f.path.len());
    let watched = in_time(LIST, async {
        let mut fsd = Client::connect().await.map_err(said)?;
        match fsd.request(Request::Roots).await? {
            Response::Roots(r) => Ok(r.roots.iter().any(|root| covers(root, &dir))),
            _ => Err("Ferry Service answered something else.".into()),
        }
    })
    .ok()?;
    let own = folder
        .as_ref()
        .is_some_and(|f| platform::native(&f.path).to_string_lossy() == dir);
    Some(CodeOf {
        folder,
        own,
        watched,
    })
}

/// Has fsd index the code in `dir` (an app path). With `watch`, a folder in no watch path is
/// made one first, so ask the user before that. A system service takes both from an
/// administrator alone, and says so.
pub fn add(dir: &str, watch: bool) -> Result<Vec<CodeFolder>, String> {
    let path = resolved(dir)
        .ok_or_else(|| format!("{} isn't a folder to index.", platform::shown(dir)))?;
    let done = in_time(CHANGE, async {
        let mut fsd = Client::connect().await.map_err(said)?;
        if watch {
            let watched = match fsd.request(Request::Roots).await? {
                Response::Roots(r) => r.roots.iter().any(|root| covers(root, &path)),
                _ => false,
            };
            if !watched {
                fsd.request(Request::WatchAdd { path: path.clone() })
                    .await?;
            }
        }
        ask_folders(&mut fsd, Request::CodeAdd { path: path.clone() }).await
    });
    as_administrator(done, &path, true, watch)
}

/// What came of a change asked over IPC. A service of the whole computer's refuses one from
/// anyone but an administrator: where it's Ferry's, it's made as Settings changes its folders,
/// in the file, and the service restarted as an administrator.
fn as_administrator(
    done: Result<Vec<CodeFolder>, String>,
    path: &str,
    add: bool,
    watch: bool,
) -> Result<Vec<CodeFolder>, String> {
    let Err(e) = done else { return done };
    if !e.ends_with("(NOT_ALLOWED)") || !crate::fsd_service::code_folder_in_file(path, add, watch)?
    {
        return Err(e);
    }
    // Starting again, it takes a moment to answer.
    let started = Instant::now();
    loop {
        match folders() {
            Ok(Some(all)) => return Ok(all),
            other if started.elapsed() > LIST => {
                return Err(other.err().unwrap_or_else(|| {
                    "Saved, but Ferry Service hasn't answered since it restarted.".into()
                }));
            }
            _ => std::thread::sleep(Duration::from_millis(200)),
        }
    }
}

/// Has fsd forget the code index of the code folder `dir` (an app path, as `folders` gives it).
/// No file is touched.
pub fn remove(dir: &str) -> Result<Vec<CodeFolder>, String> {
    let path = platform::native(dir).to_string_lossy().into_owned();
    let done = in_time(CHANGE, async {
        let mut fsd = Client::connect().await.map_err(said)?;
        ask_folders(&mut fsd, Request::CodeRemove { path: path.clone() }).await
    });
    as_administrator(done, &path, false, false)
}
