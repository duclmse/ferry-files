//! File access that REST's `/fs/*` and gRPC's file calls share: which paths are taken, which are
//! off limits, and the steps that don't depend on the protocol.

use std::borrow::Cow;
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

use tokio::sync::RwLock;

use crate::config::Config;

pub mod drives;
#[cfg(feature = "ai")]
pub mod embedding;
#[cfg(feature = "grpc")]
pub mod hash_store;
#[cfg(feature = "grpc")]
pub mod hashing;
pub mod no_replace;
pub mod thumbnail;
pub mod trash;

/// `raw`, or the root of the drive it names: fsd's page calls a drive "G:", which Windows takes
/// for the current folder there. Only for reading: a change to "G:" stays refused.
pub fn drive_root(raw: &str) -> Cow<'_, str> {
    match raw.as_bytes() {
        [letter, b':'] if cfg!(windows) && letter.is_ascii_alphabetic() => {
            Cow::Owned(format!("{raw}\\"))
        }
        _ => Cow::Borrowed(raw),
    }
}

/// Reject empty, relative, and `..`-containing paths.
pub fn validate_path(raw: &str) -> Result<PathBuf, String> {
    if raw.is_empty() {
        return Err("path must not be empty".into());
    }
    let p = PathBuf::from(raw);
    if p.is_relative() {
        return Err("path must be absolute".into());
    }
    for c in p.components() {
        if c == Component::ParentDir {
            return Err("path must not contain '..' components".into());
        }
    }
    Ok(p)
}

/// The first of `targets` a change must not touch, if any: one that could plant code the daemon
/// would later execute.
///
/// The config file, which names the extensions folder and turns the web page's terminal on, and
/// that folder stay off limits; file permissions cannot do this, since the API runs as the
/// daemon's own user.
pub async fn protected_target(
    config: &RwLock<Config>,
    targets: &[&Path],
) -> Result<Option<PathBuf>, String> {
    let protected: Vec<PathBuf> = {
        let cfg = config.read().await;
        cfg.extensions_dir
            .iter()
            .chain(&cfg.source_path)
            .cloned()
            .collect()
    };
    if protected.is_empty() {
        return Ok(None);
    }
    let targets: Vec<PathBuf> = targets.iter().map(|p| p.to_path_buf()).collect();
    tokio::task::spawn_blocking(move || {
        let protected: Vec<PathBuf> = protected.iter().map(|p| resolve(p)).collect();
        targets
            .into_iter()
            .find(|t| overlaps(&resolve(t), &protected))
    })
    .await
    .map_err(|e| e.to_string())
}

// Resolves symlinks through the deepest part that exists, because the final
// components of a write target usually do not exist yet.
fn resolve(path: &Path) -> PathBuf {
    let mut existing = path.to_path_buf();
    let mut missing = Vec::new();
    loop {
        if let Ok(canonical) = existing.canonicalize() {
            return missing.iter().rev().fold(canonical, |p, c| p.join(c));
        }
        match (
            existing.file_name().map(|n| n.to_os_string()),
            existing.parent(),
        ) {
            (Some(name), Some(parent)) => {
                missing.push(name);
                existing = parent.to_path_buf();
            }
            _ => return path.to_path_buf(),
        }
    }
}

// Ancestors count too: moving or deleting a parent removes the protected path.
fn overlaps(target: &Path, protected: &[PathBuf]) -> bool {
    protected
        .iter()
        .any(|p| target.starts_with(p) || p.starts_with(target))
}

/// What a listing or a stat says of an item.
pub struct Meta {
    pub size: u64,
    pub mtime_secs: u64,
    pub is_dir: bool,
    /// Unix permission bits in octal, or Windows attributes in hex.
    pub mode_str: String,
}

pub fn meta_of(meta: &std::fs::Metadata) -> Meta {
    let mtime_secs = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);

    #[cfg(unix)]
    let mode_str = {
        use std::os::unix::fs::MetadataExt;
        format!("{:o}", meta.mode())
    };
    #[cfg(windows)]
    let mode_str = {
        use std::os::windows::fs::MetadataExt;
        format!("0x{:08X}", meta.file_attributes())
    };
    #[cfg(not(any(unix, windows)))]
    let mode_str = String::new();

    Meta {
        size: meta.len(),
        mtime_secs,
        is_dir: meta.is_dir(),
        mode_str,
    }
}

/// One item of a folder.
pub struct Listed {
    pub name: String,
    pub path: String,
    pub meta: Meta,
}

/// The items in folder `path`; one that can't be looked at (gone meanwhile) is left out.
pub async fn list_dir(path: &Path) -> std::io::Result<Vec<Listed>> {
    let mut rd = tokio::fs::read_dir(path).await?;
    let mut out = Vec::new();
    while let Some(entry) = rd.next_entry().await? {
        let Ok(meta) = entry.metadata().await else {
            continue;
        };
        out.push(Listed {
            name: entry.file_name().to_string_lossy().into_owned(),
            path: entry.path().to_string_lossy().into_owned(),
            meta: meta_of(&meta),
        });
    }
    Ok(out)
}

/// Writes a file that isn't there yet: `ErrorKind::AlreadyExists` when one is.
pub async fn write_new(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use tokio::io::AsyncWriteExt as _;
    let mut f = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .await?;
    f.write_all(bytes).await?;
    f.flush().await
}

/// Copies a file, or a folder and everything in it. Blocking.
pub fn copy_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    let meta = std::fs::metadata(src).map_err(|e| format!("cannot read source: {e}"))?;
    if meta.is_file() {
        if let Some(p) = dst.parent() {
            std::fs::create_dir_all(p)
                .map_err(|e| format!("cannot create destination directory: {e}"))?;
        }
        std::fs::copy(src, dst)
            .map(|_| ())
            .map_err(|e| format!("copy failed: {e}"))
    } else if meta.is_dir() {
        std::fs::create_dir_all(dst)
            .map_err(|e| format!("cannot create destination directory: {e}"))?;
        for entry in std::fs::read_dir(src).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            copy_recursive(&entry.path(), &dst.join(entry.file_name()))?;
        }
        Ok(())
    } else {
        Err("source is neither a file nor a directory".into())
    }
}
