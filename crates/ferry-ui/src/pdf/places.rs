//! Where each PDF was left, kept in `pdf-places.json` beside `ferry.settings.json`: the page, how far down
//! and across it, the zoom and the turns, to open it there next time. No GPUI here, so it's
//! tested.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// How many PDFs are remembered; the least recently read are forgotten first.
pub(super) const KEEP: usize = 200;

/// How the pages were sized.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum How {
    Width,
    Page,
    /// Pixels a point: `Place::zoom`.
    Free,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Place {
    /// Which file, as it was (`key`).
    pub key: String,
    /// The page (from 0) and where on it, as fractions of the page as shown.
    pub page: usize,
    pub down: f32,
    pub across: f32,
    pub how: How,
    pub zoom: f32,
    pub turns: u8,
}

/// A PDF's key: the device, where it is, its size and when it changed, so a PDF changed since
/// starts at the top again.
pub(super) fn key(device: &str, path: &str, size: u64, mtime: i64) -> String {
    format!("{device}\n{path}\n{size}\n{mtime}")
}

/// `p` put first among `places`, in place of the PDF's old place, and the least recently read
/// dropped past `KEEP`.
pub(super) fn remember(places: &mut Vec<Place>, p: Place) {
    places.retain(|q| q.key != p.key);
    places.insert(0, p);
    places.truncate(KEEP);
}

pub(super) fn file() -> PathBuf {
    crate::store::file().with_file_name("pdf-places.json")
}

pub(super) fn load_from(at: &Path) -> Vec<Place> {
    let mut all: Vec<Place> = std::fs::read(at)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    // The computer's PDFs were kept as "mac" before it was "pc".
    for p in &mut all {
        if let Some(rest) = p.key.strip_prefix("mac\n") {
            p.key = format!("pc\n{rest}");
        }
    }
    all
}

/// Where the PDF `key` was left, if it was.
pub(super) fn find(key: &str) -> Option<Place> {
    load_from(&file()).into_iter().find(|p| p.key == key)
}

/// One write at a time, so a place isn't lost to another written at once.
static WRITING: Mutex<()> = Mutex::new(());

pub(super) fn save_to(at: &Path, p: Place) {
    let _one = WRITING.lock().unwrap_or_else(|e| e.into_inner());
    let mut all = load_from(at);
    remember(&mut all, p);
    if let Some(dir) = at.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(text) = serde_json::to_vec(&all) {
        let part = at.with_extension("json.part");
        if std::fs::write(&part, text).is_ok() {
            let _ = std::fs::rename(&part, at);
        }
    }
}

/// Remembers `p` (slow: a file; call it off the UI thread).
pub(super) fn save(p: Place) {
    save_to(&file(), p)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(k: &str, page: usize) -> Place {
        Place {
            key: k.into(),
            page,
            down: 0.25,
            across: 0.5,
            how: How::Free,
            zoom: 1.5,
            turns: 1,
        }
    }

    #[test]
    fn a_pdf_changed_has_another_key() {
        assert_ne!(key("pc", "/a.pdf", 10, 1), key("pc", "/a.pdf", 11, 1));
        assert_ne!(key("pc", "/a.pdf", 10, 1), key("pc", "/a.pdf", 10, 2));
        assert_ne!(key("pc", "/a.pdf", 10, 1), key("usb", "/a.pdf", 10, 1));
    }

    #[test]
    fn the_newest_is_first_and_only_200_are_kept() {
        let mut all = vec![];
        for i in 0..KEEP + 20 {
            remember(&mut all, at(&i.to_string(), i));
        }
        assert_eq!(all.len(), KEEP);
        assert_eq!(all[0].key, (KEEP + 19).to_string());
        // Read again: moved to the front, not doubled.
        let old = all[KEEP - 1].key.clone();
        remember(&mut all, at(&old, 7));
        assert_eq!(all[0].page, 7);
        assert_eq!(all.iter().filter(|p| p.key == old).count(), 1);
        assert_eq!(all.len(), KEEP);
    }

    #[test]
    fn a_place_comes_back_from_the_file() {
        let dir = std::env::temp_dir().join(format!("ferry-pdf-places-{}", std::process::id()));
        let file = dir.join("pdf-places.json");
        assert!(load_from(&file).is_empty());
        save_to(&file, at("a", 3));
        save_to(&file, at("b", 4));
        save_to(&file, at("a", 5));
        let all = load_from(&file);
        assert_eq!(all.len(), 2);
        assert_eq!((all[0].key.as_str(), all[0].page), ("a", 5));
        assert_eq!(all[1], at("b", 4));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
