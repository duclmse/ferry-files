//! `fsd export-index` and `fsd import-index`: the memory store's index file
//! (`index.fsid`) copied out of the data folder, and a copy put back.
//!
//! The file holds the entries and, with them, how far the index had followed
//! each watch path's changes. An index imported on the computer it came from
//! catches up from there at the next start (FSEvents or the USN journal
//! replayed, or a timestamp scan); one from another computer has other
//! volumes, and its watch paths are crawled again, keeping the entries that
//! are still there.
//!
//! A running daemon saves its index first (`IpcRequest::SaveIndex`), so the
//! export holds every change so far; it saves only to its own data folder,
//! and the copy is made here, as whoever runs the command. Importing replaces
//! what a running daemon would overwrite at its next save, so the daemon must
//! be stopped first.

use std::path::{Path, PathBuf};

use fs_protocol::ipc_client::IpcClient;
use fs_protocol::ipc_protocol::{IpcRequest, IpcResponse};

use crate::config::{Config, StoreMode};
use crate::error::AppError;
use crate::store::memory_store::{snapshot_path, MemoryStore, SNAPSHOT};

/// What `export` did.
#[derive(Debug)]
pub struct Exported {
    pub entries: usize,
    /// Whether a running daemon saved its index for it; otherwise the file
    /// is as the daemon last saved it, at its last save or stop.
    pub saved_now: bool,
    /// Why a running daemon wasn't asked to save, if it wasn't.
    pub not_saved: Option<String>,
}

/// What `import` did.
#[derive(Debug)]
pub struct Imported {
    pub entries: usize,
    /// Where the index it replaced was kept, if there was one.
    pub previous: Option<PathBuf>,
}

/// The data folder's index file, if `cfg` uses the memory store.
fn index_file(cfg: &Config) -> Result<PathBuf, AppError> {
    match cfg.store.mode.resolve(&cfg.data_dir) {
        StoreMode::Sqlite => Err(AppError::Config(
            "this config keeps its index in SQLite (store.mode), which has no index file".into(),
        )),
        _ => Ok(snapshot_path(&cfg.data_dir)),
    }
}

/// Copies the index of `cfg`'s data folder to `to`, after asking its daemon,
/// if one runs, to save it.
pub async fn export(cfg: &Config, to: &Path) -> Result<Exported, AppError> {
    let file = index_file(cfg)?;
    let mut not_saved = None;
    let saved_now = if crate::stop::is_running(&cfg.data_dir) {
        match save_now(cfg).await {
            Ok(()) => true,
            Err(why) => {
                not_saved = Some(why);
                false
            }
        }
    } else {
        false
    };
    if !file.exists() {
        return Err(AppError::Config(format!(
            "there is no index file at {}: the daemon has not saved one yet",
            file.display()
        )));
    }
    copy_whole(&file, to)?;
    // Checked as the copy, so what is said is what was written.
    let entries = MemoryStore::check_snapshot(to)?;
    Ok(Exported {
        entries,
        saved_now,
        not_saved,
    })
}

/// Asks the daemon on `cfg`'s socket to save its index.
async fn save_now(cfg: &Config) -> Result<(), String> {
    if !cfg.api.ipc_enabled {
        return Err("its local socket is off (api.ipc_enabled)".into());
    }
    let mut client = IpcClient::connect(&cfg.api.ipc_path)
        .await
        .map_err(|e| format!("cannot reach it at {}: {e}", cfg.api.ipc_path.display()))?;
    match client.request(IpcRequest::SaveIndex).await {
        Ok(IpcResponse::IndexSaved { .. }) => Ok(()),
        Ok(IpcResponse::Error { message, .. }) => Err(message),
        Ok(_) => Err("it does not know how to save its index now (an older fsd)".into()),
        Err(e) => Err(e.to_string()),
    }
}

/// Puts the index file `from` in `cfg`'s data folder, keeping the one there
/// as `index.fsid.before-import`. The daemon must be stopped.
pub fn import(cfg: &Config, from: &Path) -> Result<Imported, AppError> {
    let file = index_file(cfg)?;
    if crate::stop::is_running(&cfg.data_dir) {
        return Err(AppError::Config(
            "fsd is running with this config: stop it first (fsd stop), as it would save its own \
             index over the imported one"
                .into(),
        ));
    }
    let entries = MemoryStore::check_snapshot(from).map_err(|e| {
        AppError::Config(format!(
            "{} is not an index fsd can read: {e}",
            from.display()
        ))
    })?;
    std::fs::create_dir_all(&cfg.data_dir).map_err(AppError::Io)?;
    // `file` may be an `index.bin` from before that could not be renamed:
    // it is kept aside all the same, and the import takes the current name.
    let previous = if file.exists() {
        let kept = cfg.data_dir.join(format!("{SNAPSHOT}.before-import"));
        std::fs::rename(&file, &kept).map_err(AppError::Io)?;
        Some(kept)
    } else {
        None
    };
    let file = cfg.data_dir.join(SNAPSHOT);
    if let Err(e) = copy_whole(from, &file) {
        // Put the previous one back rather than leave none.
        if let Some(kept) = &previous {
            let _ = std::fs::rename(kept, &file);
        }
        return Err(e);
    }
    Ok(Imported { entries, previous })
}

/// Copies `from` to `to` through a temporary file beside `to`, so `to` is
/// never half written.
fn copy_whole(from: &Path, to: &Path) -> Result<(), AppError> {
    let name = to
        .file_name()
        .ok_or_else(|| AppError::Config(format!("{} is not a file name", to.display())))?;
    let mut tmp_name = name.to_os_string();
    tmp_name.push(".tmp");
    let tmp = to.with_file_name(tmp_name);
    let copied = std::fs::copy(from, &tmp)
        .and_then(|_| std::fs::File::open(&tmp)?.sync_all())
        .and_then(|()| std::fs::rename(&tmp, to));
    if let Err(e) = copied {
        let _ = std::fs::remove_file(&tmp);
        return Err(AppError::Io(e));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::FileRecord;

    fn record(path: &str, is_dir: bool) -> FileRecord {
        let name = Path::new(path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        FileRecord {
            id: None,
            path: path.into(),
            name,
            extension: None,
            size_bytes: 1,
            mtime: 1_700_000_000,
            ctime: 1_700_000_000,
            is_dir,
            is_hidden: false,
            is_symlink: false,
            attrib_bitmask: 0,
            content_indexed: false,
            tantivy_id: None,
            indexed_at: 1_700_000_000,
            archive_path: None,
        }
    }

    fn config(data_dir: &Path) -> Config {
        let dir = data_dir.to_string_lossy().replace('\\', "/");
        toml::from_str(&format!(
            "watch_paths = []\ndata_dir = \"{dir}\"\nlog_dir = \"{dir}/logs\"\n"
        ))
        .expect("config")
    }

    #[tokio::test]
    async fn an_exported_index_imports_into_another_data_folder() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let (a, b) = (tmp.path().join("a"), tmp.path().join("b"));
        std::fs::create_dir_all(&a).expect("a");
        let store = MemoryStore::new(&a).expect("store");
        store.upsert_file(&record("/w", true));
        store.upsert_file(&record("/w/one.txt", false));
        store.flush_to_disk(&a).expect("save");

        let out = tmp.path().join("copy.fsid");
        let exported = export(&config(&a), &out).await.expect("export");
        assert_eq!(exported.entries, 2);
        assert!(!exported.saved_now, "nothing runs on this data folder");

        let imported = import(&config(&b), &out).expect("import");
        assert_eq!(imported.entries, 2);
        assert!(imported.previous.is_none());
        let loaded = MemoryStore::new(&b).expect("load");
        assert!(loaded.get_by_path("/w/one.txt").expect("get").is_some());

        // A second import keeps the index it replaces.
        let again = import(&config(&b), &out).expect("import again");
        assert_eq!(
            again.previous.as_deref(),
            Some(b.join("index.fsid.before-import").as_path())
        );
    }

    #[test]
    fn a_file_that_is_not_an_index_is_refused_and_changes_nothing() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let junk = tmp.path().join("junk.fsid");
        std::fs::write(&junk, b"not an index").expect("write");
        let data = tmp.path().join("data");
        std::fs::create_dir_all(&data).expect("data");
        std::fs::write(data.join(SNAPSHOT), b"kept").expect("existing");
        assert!(import(&config(&data), &junk).is_err());
        assert_eq!(std::fs::read(data.join(SNAPSHOT)).expect("read"), b"kept");
    }
}
