//! Adding and removing code folders: `[code] folders` in the config file, changed as other
//! settings are, so its comments and layout stay.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use fs_protocol::ipc_protocol::ConfigChange;

use tokio::sync::RwLock;

use super::{left_out, resolve};
use crate::config::Config;
use crate::config_edit::ConfigEditor;
use crate::indexer::exclusions::ExclusionEngine;

#[derive(Debug, thiserror::Error)]
pub enum FolderError {
    #[error("{0}")]
    Invalid(String),
    #[error(
        "{0} is in no watch path, so its changes wouldn't be seen: add it as a watch path first"
    )]
    NotWatched(String),
    #[error("{0} is left out by fsd's exclusions, so nothing in it would be indexed")]
    Excluded(String),
    #[error("not a code folder: {0}")]
    NotFound(String),
    #[error("{0}")]
    Config(String),
}

/// One change at a time: each reads the list the last one left.
static CHANGING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Adds `path` to the code folders, and says whether that changed anything. It has to be in a
/// watch path, where its changes are seen.
pub async fn add(
    config: &Arc<RwLock<Config>>,
    editor: &ConfigEditor,
    path: &str,
) -> Result<bool, FolderError> {
    let given = Path::new(path);
    if !given.is_absolute() {
        return Err(FolderError::Invalid(format!(
            "a code folder's path must be absolute: {path}"
        )));
    }
    if !given.is_dir() {
        return Err(FolderError::Invalid(format!("not a folder: {path}")));
    }
    let folder = resolve(given).map_err(|e| FolderError::Invalid(format!("{path}: {e}")))?;
    if folder.to_str().is_none() {
        return Err(FolderError::Invalid(format!(
            "the folder's name isn't text: {path}"
        )));
    }
    let _one = CHANGING.lock().await;
    let cfg = config.read().await.clone();
    if cfg.code.folders.contains(&folder) {
        return Ok(false);
    }
    let Some(root) = cfg.watch_paths.iter().find(|r| folder.starts_with(r)) else {
        return Err(FolderError::NotWatched(folder.display().to_string()));
    };
    let engine = ExclusionEngine::shared(&cfg).map_err(|e| FolderError::Config(e.to_string()))?;
    if left_out(&engine, root, &folder) {
        return Err(FolderError::Excluded(folder.display().to_string()));
    }
    let mut folders = cfg.code.folders.clone();
    folders.push(folder);
    set(editor, &folders).await?;
    Ok(true)
}

/// Removes `path`, as given or as it resolves. Its entries leave the index, but those under
/// another code folder; no file is touched.
pub async fn remove(
    config: &Arc<RwLock<Config>>,
    editor: &ConfigEditor,
    path: &str,
) -> Result<(), FolderError> {
    let given = PathBuf::from(path);
    let real = resolve(&given).unwrap_or_else(|_| given.clone());
    let _one = CHANGING.lock().await;
    let mut folders = config.read().await.code.folders.clone();
    let before = folders.len();
    folders.retain(|f| *f != given && *f != real);
    if folders.len() == before {
        return Err(FolderError::NotFound(path.to_owned()));
    }
    set(editor, &folders).await
}

async fn set(editor: &ConfigEditor, folders: &[PathBuf]) -> Result<(), FolderError> {
    let mut list = toml_edit::Array::new();
    for f in folders {
        let text = f.to_string_lossy();
        // A literal string where it can be one, as Windows paths read better.
        let value = (!text.contains(['\'', '\n', '\r']))
            .then(|| format!("'{text}'").parse::<toml_edit::Value>().ok())
            .flatten()
            .unwrap_or_else(|| toml_edit::Value::from(text.as_ref()));
        list.push_formatted(value);
    }
    editor
        .change(ConfigChange::Set {
            key: "code.folders".into(),
            value: list.to_string(),
        })
        .await
        .map(|_| ())
        .map_err(|e| FolderError::Config(e.to_string()))
}
