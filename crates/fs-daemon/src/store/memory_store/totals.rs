//! A folder's totals, summed from the index (`IpcRequest::FolderSize`).

use super::state::Reach;
use super::{MemoryStore, RecordView};

/// What the index holds under one folder.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct FolderTotals {
    pub files: u64,
    pub folders: u64,
    pub bytes: u64,
    /// Folders under it with nothing indexed inside: empty, or their
    /// contents left out by the exclusions, which the caller tells apart.
    pub bare: Vec<String>,
    /// Whether the folder is in the index, or anything under it is.
    pub indexed: bool,
}

impl MemoryStore {
    /// Sums the live entries under `dir`, at any depth, archive members
    /// left out (they are counted in their archive's size). ASCII case is
    /// ignored, as `under:` does.
    pub fn folder_totals(&self, dir: &str) -> FolderTotals {
        let st = self.read_state();
        let dir = dir.trim_end_matches(['/', '\\']);
        let mut t = FolderTotals::default();
        // `subtree` takes a folder by its name; the root has none, and holds
        // everything.
        let found: Vec<u32> = if dir.is_empty() {
            st.iter().map(|e| e.index()).collect()
        } else {
            st.subtree(dir, Reach::Descendants, usize::MAX)
                .unwrap_or_default()
        };
        t.indexed = !found.is_empty() || dir.is_empty() || st.find(dir).is_some();
        // A gather over entries scattered through memory: summing in lanes
        // gains nothing on what fetching them costs.
        for i in found {
            let e = st.view(i);
            if e.is_archive() {
                continue;
            }
            if e.is_dir() {
                t.folders += 1;
                if !st.has_live_child(i) {
                    t.bare.push(e.with_path(str::to_owned));
                }
            } else {
                t.files += 1;
                t.bytes += e.size_bytes();
            }
        }
        t
    }
}
