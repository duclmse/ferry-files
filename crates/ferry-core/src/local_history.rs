//! Local history, as VS Code keeps it: each save of a text file from the editor is kept as an
//! entry of that file's history, so an earlier save can be put back. Apart from the backups
//! (`safety`), which keep what a save replaced and are cleared together: these keep what was
//! saved, per file, newest first, and the oldest go past `Limits::entries`.
//!
//! On disk, as VS Code's `User/History`: a folder per file (named by the BLAKE3 hash of where
//! the file is) holding `entries.json` and a file per entry. Saves within `Limits::merge` of
//! the last one replace it, so saving every few seconds doesn't fill the history.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// How much is kept, from Settings.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Entries kept for a file; the oldest go.
    pub entries: usize,
    /// Larger saves aren't kept.
    pub max_bytes: u64,
    /// A save this soon after the last one replaces it (seconds).
    pub merge: i64,
}

impl Default for Limits {
    /// VS Code's defaults: 50 entries, 256 KB, 10 seconds.
    fn default() -> Self {
        Limits {
            entries: 50,
            max_bytes: 256 * 1024,
            merge: 10,
        }
    }
}

/// Which file: where it is ("mac", "adb:Pixel 7"), which device that is (`Device::ident`), and
/// its path there.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Resource {
    pub place: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ident: Option<String>,
    pub path: String,
}

impl Resource {
    pub fn new(place: &str, ident: Option<&str>, path: &str) -> Self {
        Resource {
            place: place.into(),
            ident: ident.map(Into::into),
            path: path.into(),
        }
    }

    /// Kept by the device's serial number, not its name, so a renamed phone keeps its history; one
    /// begun when the name counted too stays in its folder.
    fn folder(&self, root: &Path) -> PathBuf {
        let at = |place: &str| {
            let ident = self.ident.as_deref().unwrap_or("");
            let key = format!("{place}\n{ident}\n{}", self.path);
            let hash = blake3::hash(key.as_bytes()).to_hex();
            root.join(&hash.as_str()[..16])
        };
        let named = at(&self.place);
        let kind = self.place.split(':').next().unwrap_or("");
        match &self.ident {
            Some(id) if crate::device::lasting(kind, id) && !named.is_dir() => at(kind),
            _ => named,
        }
    }
}

/// One kept save.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// Its file in the history's folder.
    pub id: String,
    /// When it was saved (seconds).
    pub time: i64,
    /// What made it: "Saved", "Restored".
    pub source: String,
    pub size: u64,
}

#[derive(Serialize, Deserialize)]
struct Index {
    resource: Resource,
    entries: Vec<Entry>,
}

/// Held while a history's index is read and written: two saves at once would lose one.
static LOCK: Mutex<()> = Mutex::new(());

/// Where the histories are kept: with the app's data, as the backups are.
pub fn root() -> PathBuf {
    if crate::platform::TESTING {
        return std::env::temp_dir().join(format!("ferry-test-history-{}", std::process::id()));
    }
    dirs::data_local_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("ferry-files")
        .join("history")
}

fn read_index(dir: &Path, r: &Resource) -> Index {
    std::fs::read(dir.join("entries.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<Index>(&b).ok())
        // A hash shared by two files (as unlikely as it is) isn't mixed up with this one's.
        .filter(|i| i.resource == *r)
        .unwrap_or(Index {
            resource: r.clone(),
            entries: vec![],
        })
}

fn write_index(dir: &Path, i: &Index) -> std::io::Result<()> {
    let part = dir.join(".entries.json.partial");
    std::fs::write(
        &part,
        serde_json::to_vec_pretty(i).map_err(std::io::Error::other)?,
    )?;
    std::fs::rename(part, dir.join("entries.json"))
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// A new entry's file name: the time and a counter, then the file's own extension, so it opens
/// as what it is.
fn entry_id(dir: &Path, path: &str) -> String {
    let ext = path
        .rsplit('/')
        .next()
        .and_then(|n| n.rsplit_once('.'))
        .map(|(_, e)| format!(".{e}"))
        .filter(|e| e.len() <= 12 && !e.contains(['\\', ':']))
        .unwrap_or_default();
    let stamp = chrono::Utc::now().timestamp_millis();
    (0..)
        .map(|n| format!("{stamp:x}-{n}{ext}"))
        .find(|id| !dir.join(id).exists())
        .unwrap_or_default()
}

/// Keeps `text`, just saved as `r`, as the newest entry of its history (`source` says why:
/// "Saved"). Nothing is kept when it's larger than `limits.max_bytes` or the same as the newest
/// entry; within `limits.merge` seconds of the newest, it replaces that one.
pub fn record(r: &Resource, text: &[u8], source: &str, limits: Limits) -> std::io::Result<()> {
    record_in(&root(), r, text, source, limits, now())
}

fn record_in(
    root: &Path,
    r: &Resource,
    text: &[u8],
    source: &str,
    limits: Limits,
    at: i64,
) -> std::io::Result<()> {
    if text.len() as u64 > limits.max_bytes || limits.entries == 0 {
        return Ok(());
    }
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = r.folder(root);
    std::fs::create_dir_all(&dir)?;
    let mut index = read_index(&dir, r);
    if let Some(last) = index.entries.last() {
        if std::fs::read(dir.join(&last.id)).is_ok_and(|b| b == text) {
            return Ok(());
        }
    }
    let merge = index
        .entries
        .last()
        .is_some_and(|l| l.source == source && (0..limits.merge).contains(&(at - l.time)));
    let id = entry_id(&dir, &r.path);
    std::fs::write(dir.join(&id), text)?;
    let entry = Entry {
        id,
        time: at,
        source: source.into(),
        size: text.len() as u64,
    };
    if merge {
        if let Some(old) = index.entries.pop() {
            let _ = std::fs::remove_file(dir.join(old.id));
        }
    }
    index.entries.push(entry);
    let over = index.entries.len().saturating_sub(limits.entries);
    for old in index.entries.drain(..over) {
        let _ = std::fs::remove_file(dir.join(old.id));
    }
    write_index(&dir, &index)
}

/// The file's kept saves, newest first.
pub fn entries(r: &Resource) -> Vec<Entry> {
    entries_in(&root(), r)
}

fn entries_in(root: &Path, r: &Resource) -> Vec<Entry> {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = r.folder(root);
    let mut list: Vec<Entry> = read_index(&dir, r)
        .entries
        .into_iter()
        .filter(|e| dir.join(&e.id).is_file())
        .collect();
    list.reverse();
    list
}

/// An entry's text.
pub fn read(r: &Resource, e: &Entry) -> Result<String, String> {
    read_in(&root(), r, e)
}

fn read_in(root: &Path, r: &Resource, e: &Entry) -> Result<String, String> {
    if e.id.contains(['/', '\\']) || e.id.starts_with('.') {
        return Err("That isn't an entry of the history.".into());
    }
    let bytes = std::fs::read(r.folder(root).join(&e.id))
        .map_err(|err| format!("Couldn't read that save: {err}"))?;
    String::from_utf8(bytes).map_err(|_| "That save isn't text.".into())
}

/// Forgets one entry.
pub fn remove(r: &Resource, e: &Entry) -> std::io::Result<()> {
    remove_in(&root(), r, e)
}

fn remove_in(root: &Path, r: &Resource, e: &Entry) -> std::io::Result<()> {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = r.folder(root);
    let mut index = read_index(&dir, r);
    index.entries.retain(|x| x.id != e.id);
    if !e.id.contains(['/', '\\']) {
        let _ = std::fs::remove_file(dir.join(&e.id));
    }
    if index.entries.is_empty() {
        return std::fs::remove_dir_all(&dir).or_else(|err| match err.kind() {
            std::io::ErrorKind::NotFound => Ok(()),
            _ => Err(err),
        });
    }
    write_index(&dir, &index)
}

/// The file moved or was renamed to `to` (on the same device): its history goes with it. A
/// history there already (of a file that was deleted) is replaced.
pub fn moved(from: &Resource, to: &Resource) -> std::io::Result<()> {
    moved_in(&root(), from, to)
}

fn moved_in(root: &Path, from: &Resource, to: &Resource) -> std::io::Result<()> {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (old, new) = (from.folder(root), to.folder(root));
    if !old.is_dir() || old == new {
        return Ok(());
    }
    let mut index = read_index(&old, from);
    if index.entries.is_empty() {
        return Ok(());
    }
    let _ = std::fs::remove_dir_all(&new);
    std::fs::rename(&old, &new)?;
    index.resource = to.clone();
    write_index(&new, &index)
}

/// Every history's folder to the Trash: Settings' Clear.
pub fn clear() -> Result<(), String> {
    let dir = root();
    if !dir.exists() {
        return Ok(());
    }
    crate::platform::trash_context()
        .delete(&dir)
        .map_err(|e| format!("Couldn't move the local history to the Trash: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ferry-history-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn saves_are_kept_newest_first_merged_and_capped() {
        let root = scratch("keep");
        let r = Resource::new("mac", None, "/a/notes.md");
        let l = Limits {
            entries: 3,
            max_bytes: 100,
            merge: 10,
        };
        record_in(&root, &r, b"one", "Saved", l, 1000).unwrap();
        // The same text again isn't kept twice.
        record_in(&root, &r, b"one", "Saved", l, 1100).unwrap();
        record_in(&root, &r, b"two", "Saved", l, 1200).unwrap();
        // Within the merge window: replaces "two".
        record_in(&root, &r, b"three", "Saved", l, 1205).unwrap();
        let got = entries_in(&root, &r);
        let texts: Vec<String> = got.iter().map(|e| read_in(&root, &r, e).unwrap()).collect();
        assert_eq!(texts, ["three", "one"]);
        assert!(got[0].id.ends_with(".md"));
        // Too big isn't kept.
        record_in(&root, &r, &[b'x'; 101], "Saved", l, 2000).unwrap();
        assert_eq!(entries_in(&root, &r).len(), 2);
        // Past the cap, the oldest go, file and all.
        for (i, t) in ["four", "five", "six"].iter().enumerate() {
            record_in(&root, &r, t.as_bytes(), "Saved", l, 3000 + 100 * i as i64).unwrap();
        }
        let got = entries_in(&root, &r);
        assert_eq!(got.len(), 3);
        assert_eq!(read_in(&root, &r, &got[2]).unwrap(), "four");
        let files = std::fs::read_dir(r.folder(&root)).unwrap().count();
        assert_eq!(files, 4, "three entries and the index");

        // Another device's file of the same path has its own history.
        let other = Resource::new("adb:Pixel 7", Some("SERIAL"), "/a/notes.md");
        assert!(entries_in(&root, &other).is_empty());

        // Removing one, then moving the rest with the file.
        remove_in(&root, &r, &got[0]).unwrap();
        let to = Resource::new("mac", None, "/b/renamed.md");
        moved_in(&root, &r, &to).unwrap();
        assert!(entries_in(&root, &r).is_empty());
        let texts: Vec<String> = entries_in(&root, &to)
            .iter()
            .map(|e| read_in(&root, &to, e).unwrap())
            .collect();
        assert_eq!(texts, ["five", "four"]);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
