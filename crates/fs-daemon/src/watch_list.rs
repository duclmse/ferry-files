//! Adding and removing watch paths while the daemon runs, for the IPC, REST
//! and gRPC APIs. A change goes to the config file, so it outlasts a restart,
//! and to the shared config, which `daemon::follow_watch_paths` follows:
//! it crawls an added path and starts watching it, and stops watching a
//! removed one (forgetting its entries when asked to).
//!
//! The file is edited in place, keeping its comments and layout, as
//! `config_edit` edits it, and under the same lock.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use fs_protocol::ipc_protocol::ConfigChange;
use tokio::sync::RwLock;

use crate::config::{Config, without_verbatim};
use crate::config_edit::ConfigEditor;
use crate::indexer::exclusions::disk_kept_out;

#[derive(Debug, thiserror::Error)]
pub enum WatchListError {
    #[error("{0}")]
    Invalid(String),
    #[error("not a watch path: {0}")]
    NotFound(String),
    /// The system keeps fsd out of the disk: the user has to let it in.
    #[error(
        "macOS doesn't let fsd read {0}: turn on Removable Volumes for it in System Settings > \
         Privacy & Security > Files & Folders, or give it Full Disk Access"
    )]
    KeptOut(String),
    #[error("cannot update the config: {0}")]
    Config(String),
}

/// What a change did: the watch paths after it, and whether they changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub watch_paths: Vec<PathBuf>,
    pub changed: bool,
    /// Watch paths an added one contains, which it replaced.
    pub absorbed: Vec<PathBuf>,
}

/// The daemon's watch paths, as the APIs change them. One per daemon,
/// shared by the APIs and `daemon::follow_watch_paths`.
pub struct WatchList {
    config: Arc<RwLock<Config>>,
    /// The rest of the config; its lock keeps one change at a time.
    editor: Arc<ConfigEditor>,
    /// Removed roots whose entries are to go, for `follow_watch_paths`.
    forget: std::sync::Mutex<Vec<PathBuf>>,
    /// The same for disks taken off `[disks] allowed`.
    forget_disks: std::sync::Mutex<Vec<PathBuf>>,
    /// One change to `[disks] allowed` at a time.
    allowing: tokio::sync::Mutex<()>,
}

impl WatchList {
    /// With a config editor that knows no extensions.
    pub fn new(config: Arc<RwLock<Config>>) -> Arc<Self> {
        let editor = ConfigEditor::new(Arc::clone(&config), Arc::default());
        Self::with_editor(config, editor)
    }

    pub fn with_editor(config: Arc<RwLock<Config>>, editor: Arc<ConfigEditor>) -> Arc<Self> {
        Arc::new(Self {
            config,
            editor,
            forget: std::sync::Mutex::new(Vec::new()),
            forget_disks: std::sync::Mutex::new(Vec::new()),
            allowing: tokio::sync::Mutex::new(()),
        })
    }

    /// Reads and changes the rest of the config.
    pub fn config(&self) -> &ConfigEditor {
        &self.editor
    }

    pub async fn paths(&self) -> Vec<PathBuf> {
        self.config.read().await.watch_paths.clone()
    }

    /// Adds `path`, which must be an absolute path to a folder. A path that
    /// is already watched, or lies inside one that is, changes nothing.
    /// Watch paths inside `path` are replaced by it: kept, each would be
    /// crawled twice and report each change twice.
    ///
    /// An external disk inside a watch path that fsd stays out of
    /// (`exclusions::disk_kept_out`) goes in `[disks] allowed` instead, which
    /// lets the watch path's crawl and watcher into it. macOS may ask the user
    /// first, and this waits for the answer.
    pub async fn add(&self, path: &str) -> Result<Outcome, WatchListError> {
        let path = folder(path)?;
        let cfg = self.config.read().await.clone();
        if let Some(disk) = disk_kept_out(&cfg, &path) {
            // Before the lock: the user may take their time to answer.
            let on = path.clone();
            let refused = tokio::task::spawn_blocking(move || {
                std::fs::read_dir(&on)
                    .is_err_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied)
            })
            .await
            .unwrap_or(false);
            if refused {
                return Err(WatchListError::KeptOut(disk.display().to_string()));
            }
            if cfg.watch_paths.iter().any(|r| path.starts_with(r)) {
                if path != disk {
                    return Err(WatchListError::Invalid(format!(
                        "{} is on the disk {}, which isn't indexed: add the disk itself",
                        path.display(),
                        disk.display()
                    )));
                }
                self.change_allowed(|a| a.push(disk)).await?;
                return Ok(Outcome {
                    watch_paths: self.paths().await,
                    changed: true,
                    absorbed: Vec::new(),
                });
            }
        }
        let _one = self.editor.lock().await;
        let (mut paths, source) = self.current().await;
        if let Some(outer) = paths.iter().find(|p| path.starts_with(p)) {
            if *outer != path {
                return Err(WatchListError::Invalid(format!(
                    "{} is already watched as part of {}",
                    path.display(),
                    outer.display()
                )));
            }
            return Ok(Outcome {
                watch_paths: paths,
                changed: false,
                absorbed: Vec::new(),
            });
        }
        let absorbed: Vec<PathBuf> = paths
            .iter()
            .filter(|p| p.starts_with(&path))
            .cloned()
            .collect();
        paths.retain(|p| !absorbed.contains(p));
        paths.push(path.clone());
        if let Some(file) = source {
            let gone = absorbed.clone();
            // The children's tables stay: inside the new path they keep
            // their folders' settings.
            let tables = Vec::new();
            edit_file(
                file,
                move |entries| {
                    entries.retain(|e| !gone.contains(&resolved(Path::new(e))));
                    entries.push(path.to_string_lossy().into_owned());
                },
                tables,
            )
            .await?;
        }
        let mut outcome = self.store(paths).await;
        outcome.absorbed = absorbed;
        drop(_one);
        // A disk that was a watch path was asked for: fsd would stay out of it
        // now that it's only inside one.
        let cfg = self.config.read().await.clone();
        let disks: Vec<PathBuf> = outcome
            .absorbed
            .iter()
            .filter(|p| disk_kept_out(&cfg, p).as_ref() == Some(*p))
            .cloned()
            .collect();
        if !disks.is_empty() {
            self.change_allowed(|a| a.extend(disks)).await?;
        }
        Ok(outcome)
    }

    /// Changes `[disks] allowed`, in the file and the running config.
    async fn change_allowed(
        &self,
        change: impl FnOnce(&mut Vec<PathBuf>),
    ) -> Result<(), WatchListError> {
        let _one = self.allowing.lock().await;
        let mut allowed = self.config.read().await.disks.allowed.clone();
        change(&mut allowed);
        let mut seen = std::collections::HashSet::new();
        allowed.retain(|p| seen.insert(p.clone()));
        let mut array = toml_edit::Array::new();
        for p in &allowed {
            array.push_formatted(literal(&p.to_string_lossy()));
        }
        self.editor
            .change(ConfigChange::Set {
                key: "disks.allowed".into(),
                value: array.to_string(),
            })
            .await
            .map(|_| ())
            .map_err(|e| WatchListError::Config(e.to_string()))
    }

    /// Removes `path`, as given or as it resolves. With `forget`, its
    /// entries leave the index too; otherwise they stay. A disk in `[disks]
    /// allowed` is taken off that list.
    pub async fn remove(&self, path: &str, forget: bool) -> Result<Outcome, WatchListError> {
        let disk = resolved(Path::new(path));
        let (allowed, root) = {
            let c = self.config.read().await;
            (
                c.disks.allowed.contains(&disk),
                c.watch_paths.contains(&disk),
            )
        };
        if allowed {
            self.change_allowed(|a| a.retain(|p| *p != disk)).await?;
            if !root {
                if forget && let Ok(mut f) = self.forget_disks.lock() {
                    f.push(disk);
                }
                return Ok(Outcome {
                    watch_paths: self.paths().await,
                    changed: true,
                    absorbed: Vec::new(),
                });
            }
        }
        let _one = self.editor.lock().await;
        let target = resolved(Path::new(path));
        let (mut paths, source) = self.current().await;
        let Some(at) = paths.iter().position(|p| resolved(p) == target) else {
            return Err(WatchListError::NotFound(path.to_owned()));
        };
        let gone = paths.remove(at);
        if let Some(file) = source {
            let tables = vec![target.clone()];
            edit_file(
                file,
                move |entries| {
                    entries.retain(|e| resolved(Path::new(e)) != target);
                },
                tables,
            )
            .await?;
        }
        if forget && let Ok(mut f) = self.forget.lock() {
            f.push(gone);
        }
        Ok(self.store(paths).await)
    }

    /// The removed roots to forget, once: `follow_watch_paths` takes them
    /// when it sees the removal.
    pub fn take_forgotten(&self) -> Vec<PathBuf> {
        self.forget
            .lock()
            .map(|mut f| std::mem::take(&mut *f))
            .unwrap_or_default()
    }

    /// The disks taken off `[disks] allowed` to forget, once.
    pub fn take_forgotten_disks(&self) -> Vec<PathBuf> {
        self.forget_disks
            .lock()
            .map(|mut f| std::mem::take(&mut *f))
            .unwrap_or_default()
    }

    async fn current(&self) -> (Vec<PathBuf>, Option<PathBuf>) {
        let c = self.config.read().await;
        (c.watch_paths.clone(), c.source_path.clone())
    }

    async fn store(&self, paths: Vec<PathBuf>) -> Outcome {
        let mut cfg = self.config.write().await;
        cfg.watch
            .retain(|r| paths.iter().any(|p| r.path.starts_with(p)));
        cfg.watch_paths = paths.clone();
        drop(cfg);
        Outcome {
            watch_paths: paths,
            changed: true,
            absorbed: Vec::new(),
        }
    }
}

/// The path as `config::load` keeps a watch path: resolved where it exists.
fn resolved(p: &Path) -> PathBuf {
    match p.canonicalize() {
        Ok(c) if cfg!(windows) => without_verbatim(c),
        Ok(c) => c,
        Err(_) => p.to_path_buf(),
    }
}

fn folder(path: &str) -> Result<PathBuf, WatchListError> {
    let p = Path::new(path);
    if !p.is_absolute() {
        return Err(WatchListError::Invalid(format!(
            "watch path must be absolute: {path}"
        )));
    }
    if !p.is_dir() {
        return Err(WatchListError::Invalid(format!("not a folder: {path}")));
    }
    Ok(resolved(p))
}

/// Rewrites `watch_paths` in `file` with `change`, and drops the `[[watch]]`
/// tables of `drop_tables`, leaving the rest as it is.
async fn edit_file(
    file: PathBuf,
    change: impl FnOnce(&mut Vec<String>) + Send + 'static,
    drop_tables: Vec<PathBuf>,
) -> Result<(), WatchListError> {
    tokio::task::spawn_blocking(move || {
        let text = std::fs::read_to_string(&file).map_err(|e| err(&file, e))?;
        let edited = edit_text(&text, change, &drop_tables).map_err(|e| err(&file, e))?;
        std::fs::write(&file, edited).map_err(|e| err(&file, e))
    })
    .await
    .map_err(|e| WatchListError::Config(e.to_string()))?
}

fn err(file: &Path, e: impl std::fmt::Display) -> WatchListError {
    WatchListError::Config(format!("{}: {e}", file.display()))
}

fn edit_text(
    text: &str,
    change: impl FnOnce(&mut Vec<String>),
    drop_tables: &[PathBuf],
) -> Result<String, String> {
    let mut doc: toml_edit::DocumentMut = text.parse().map_err(|e| format!("{e}"))?;
    if let Some(tables) = doc
        .get_mut("watch")
        .and_then(|i| i.as_array_of_tables_mut())
    {
        tables.retain(|t| {
            let path = t.get("path").and_then(|v| v.as_str());
            // A table inside a removed path goes with it: left, it would
            // become a watch path of its own.
            !path.is_some_and(|p| {
                let p = resolved(Path::new(p));
                drop_tables.iter().any(|d| p.starts_with(d))
            })
        });
    }
    let mut entries: Vec<String> = match doc.get("watch_paths") {
        None => Vec::new(),
        Some(item) => item
            .as_array()
            .ok_or("watch_paths is not a list")?
            .iter()
            .map(|v| {
                v.as_str()
                    .map(str::to_owned)
                    .ok_or("watch_paths holds a non-string")
            })
            .collect::<Result<_, _>>()?,
    };
    change(&mut entries);
    let kept = doc.get("watch_paths").and_then(|i| i.as_array());
    let mut array = toml_edit::Array::new();
    for e in &entries {
        // Entries already there keep their own spelling and quoting.
        let same = kept.and_then(|a| a.iter().find(|v| v.as_str() == Some(e.as_str())));
        array.push_formatted(match same {
            Some(v) => v.clone(),
            None => literal(e),
        });
    }
    if entries.len() > 1 {
        for v in array.iter_mut() {
            v.decor_mut().set_prefix("\n    ");
        }
        array.set_trailing("\n");
        array.set_trailing_comma(true);
    } else if let Some(v) = array.iter_mut().next() {
        v.decor_mut().set_prefix("");
    }
    match doc.get_mut("watch_paths").and_then(|i| i.as_value_mut()) {
        Some(value) => {
            let decor = value.decor().clone();
            *value = toml_edit::Value::Array(array);
            *value.decor_mut() = decor;
        }
        None => {
            doc.insert("watch_paths", toml_edit::value(array));
        }
    }
    Ok(doc.to_string())
}

/// A TOML string for `s`: a literal one, so Windows backslashes stay as
/// they are, unless `s` holds a quote.
fn literal(s: &str) -> toml_edit::Value {
    if !s.contains(['\'', '\n', '\r'])
        && let Ok(v) = format!("'{s}'").parse()
    {
        return v;
    }
    toml_edit::Value::from(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shared(dir: &Path, text: &str) -> (Arc<RwLock<Config>>, Arc<WatchList>, PathBuf) {
        let file = dir.join("config.toml");
        std::fs::write(&file, text).unwrap();
        let cfg = Arc::new(RwLock::new(crate::config::load(&file).unwrap()));
        (Arc::clone(&cfg), WatchList::new(cfg), file)
    }

    #[test]
    fn the_edit_keeps_the_rest_of_the_file() {
        let text = "# top\nwatch_paths = ['/a'] # mine\ndata_dir = \"d\"\n\n[api]\n# port\nrest_port = 1\n";
        let out = edit_text(text, |e| e.push(r"C:\x y".into()), &[]).unwrap();
        assert_eq!(
            out,
            "# top\nwatch_paths = [\n    '/a',\n    'C:\\x y',\n] # mine\ndata_dir = \"d\"\n\n[api]\n# port\nrest_port = 1\n"
        );
        let back = edit_text(&out, |e| e.retain(|p| p == "/a"), &[]).unwrap();
        assert_eq!(
            back,
            "# top\nwatch_paths = ['/a'] # mine\ndata_dir = \"d\"\n\n[api]\n# port\nrest_port = 1\n"
        );
        let parsed: toml::Table = toml::from_str(&out).unwrap();
        assert_eq!(parsed["watch_paths"][1].as_str(), Some(r"C:\x y"));
    }

    #[test]
    fn a_file_without_watch_paths_gets_them() {
        let out = edit_text(
            "data_dir = \"d\"\n[api]\nrest_port = 1\n",
            |e| e.push("/w".into()),
            &[],
        )
        .unwrap();
        let parsed: toml::Table = toml::from_str(&out).unwrap();
        assert_eq!(parsed["watch_paths"][0].as_str(), Some("/w"));
        assert_eq!(parsed["api"]["rest_port"].as_integer(), Some(1));
    }

    #[test]
    fn removing_a_path_drops_its_watch_tables() {
        let text = "watch_paths = []\n\n[[watch]]\npath = '/nas'\nmode = 'poll'\n\n\
                    [[watch]]\npath = '/nas/sub'\ncontent = false\n\n[[watch]]\npath = '/usb'\n";
        let out = edit_text(text, |_| {}, &[PathBuf::from("/nas")]).unwrap();
        assert_eq!(out, "watch_paths = []\n\n[[watch]]\npath = '/usb'\n");
    }

    #[tokio::test]
    async fn a_parent_keeps_the_settings_of_a_child_it_takes_in() {
        let dir = tempfile::tempdir().unwrap();
        let child = dir.path().join("child");
        std::fs::create_dir(&child).unwrap();
        let fwd = |p: &Path| p.to_string_lossy().replace('\\', "/");
        let (cfg, list, file) = shared(
            dir.path(),
            &format!(
                "data_dir = \"{d}\"\nlog_dir = \"{d}\"\n\n[[watch]]\npath = \"{c}\"\ncontent = false\n",
                c = fwd(&child),
                d = fwd(&dir.path().join("d")),
            ),
        );
        let added = list.add(&dir.path().to_string_lossy()).await.unwrap();
        assert_eq!(added.absorbed, [resolved(&child)]);
        let reread = crate::config::load(&file).unwrap();
        assert_eq!(reread.watch_paths, [resolved(dir.path())]);
        assert!(!reread.content_under(&resolved(&child).join("x.txt")));
        assert!(
            !cfg.read()
                .await
                .content_under(&resolved(&child).join("x.txt"))
        );

        list.remove(&dir.path().to_string_lossy(), false)
            .await
            .unwrap();
        let reread = crate::config::load(&file).unwrap();
        assert!(reread.watch_paths.is_empty(), "{:?}", reread.watch_paths);
        assert!(reread.watch.is_empty());
    }

    #[tokio::test]
    async fn a_disk_fsd_stays_out_of_is_let_in_and_taken_off_again() {
        let dir = tempfile::tempdir().unwrap();
        let root = resolved(dir.path());
        // `mounts_kept_out` counts the disks in /Volumes alone.
        let volume = PathBuf::from("/Volumes/Ferry test disk that is not there");
        let fwd = |p: &Path| p.to_string_lossy().replace('\\', "/");
        let (cfg, list, file) = shared(
            dir.path(),
            &format!(
                "watch_paths = [\"{r}\"]\ndata_dir = \"{r}/d\"\nlog_dir = \"{r}/l\"\n\n[disks]\n# mine\nwatch_new = false\n",
                r = fwd(&root)
            ),
        );
        list.change_allowed(|a| a.extend([volume.clone(), volume.clone()]))
            .await
            .unwrap();
        assert_eq!(
            cfg.read().await.disks.allowed,
            std::slice::from_ref(&volume)
        );
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("# mine\nwatch_new = false"), "{text}");
        assert_eq!(
            crate::config::load(&file).unwrap().disks.allowed,
            std::slice::from_ref(&volume)
        );

        let name = volume.to_string_lossy().into_owned();
        let out = list.remove(&name, true).await.unwrap();
        assert_eq!(out.watch_paths, [root]);
        assert!(cfg.read().await.disks.allowed.is_empty());
        assert_eq!(list.take_forgotten_disks(), [volume]);
        assert!(list.take_forgotten().is_empty());
        assert!(matches!(
            list.remove(&name, true).await,
            Err(WatchListError::NotFound(_))
        ));
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn adding_a_disk_inside_a_watch_path_lets_fsd_in() {
        use crate::indexer::exclusions::tests::disks_plugged_in;
        // Stands in for a disk: it's there on every Mac.
        let disk = Path::new("/Volumes");
        disks_plugged_in(&[disk]);
        let dir = tempfile::tempdir().unwrap();
        let (cfg, list, _) = shared(
            dir.path(),
            &format!(
                "watch_paths = [\"/\"]\ndata_dir = \"{d}/d\"\nlog_dir = \"{d}/l\"\n",
                d = dir.path().display()
            ),
        );
        let out = list.add("/Volumes").await.unwrap();
        assert!(out.changed);
        assert_eq!(out.watch_paths, [PathBuf::from("/")]);
        assert_eq!(cfg.read().await.disks.allowed, [disk.to_path_buf()]);
        // Let in, it's a folder like any other.
        assert!(matches!(
            list.add("/Volumes").await,
            Err(WatchListError::Invalid(_))
        ));
    }

    #[tokio::test]
    async fn add_and_remove_reach_the_config_and_its_file() {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("first");
        let second = dir.path().join("second");
        std::fs::create_dir_all(first.join("inner")).unwrap();
        std::fs::create_dir(&second).unwrap();
        let fwd = |p: &Path| p.to_string_lossy().replace('\\', "/");
        let (cfg, list, file) = shared(
            dir.path(),
            &format!(
                "watch_paths = [\"{}\"]\ndata_dir = \"{}\"\nlog_dir = \"{}\"\n",
                fwd(&first),
                fwd(&dir.path().join("d")),
                fwd(&dir.path().join("l"))
            ),
        );
        let second_s = second.to_string_lossy().into_owned();

        let added = list.add(&second_s).await.unwrap();
        assert!(added.changed);
        assert_eq!(added.watch_paths.len(), 2);
        assert_eq!(cfg.read().await.watch_paths, added.watch_paths);
        assert_eq!(
            crate::config::load(&file).unwrap().watch_paths,
            added.watch_paths
        );

        assert!(!list.add(&second_s).await.unwrap().changed);
        let inner = first.join("inner").to_string_lossy().into_owned();
        assert!(matches!(
            list.add(&inner).await,
            Err(WatchListError::Invalid(_))
        ));
        assert!(matches!(
            list.add("relative").await,
            Err(WatchListError::Invalid(_))
        ));

        // The parent of both takes their place.
        let both = list.add(&dir.path().to_string_lossy()).await.unwrap();
        assert_eq!(both.watch_paths, [resolved(dir.path())]);
        let mut absorbed = both.absorbed.clone();
        absorbed.sort();
        assert_eq!(absorbed, [resolved(&first), resolved(&second)]);
        assert_eq!(
            crate::config::load(&file).unwrap().watch_paths,
            both.watch_paths
        );
        list.remove(&dir.path().to_string_lossy(), false)
            .await
            .unwrap();
        list.add(&first.to_string_lossy()).await.unwrap();
        list.add(&second_s).await.unwrap();

        let removed = list.remove(&first.to_string_lossy(), true).await.unwrap();
        assert_eq!(removed.watch_paths, [resolved(&second)]);
        assert_eq!(list.take_forgotten(), [resolved(&first)]);
        assert!(list.take_forgotten().is_empty());
        assert_eq!(
            crate::config::load(&file).unwrap().watch_paths,
            removed.watch_paths
        );
        assert!(matches!(
            list.remove(&first.to_string_lossy(), false).await,
            Err(WatchListError::NotFound(_))
        ));
    }
}
