//! Disks fsd indexed that aren't connected now: listed in the sidebar, and their folders shown
//! from fsd's index (what was there when fsd last saw them) in place of an error.

use ferry_core::device::Entry;

/// A disk that isn't connected: the watch path it was at (an app path), and how many of its
/// files and folders fsd keeps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offline {
    pub path: String,
    pub entries: u64,
}

impl Offline {
    /// What the disk is called: its folder's name, as the computer named it when mounted.
    pub fn name(&self) -> String {
        let n = ferry_core::device::basename(&self.path);
        if n.is_empty() {
            self.path.clone()
        } else {
            n.to_string()
        }
    }
}

/// The disks last found not connected, for what's drawn anywhere (a search's results on one).
#[derive(Default)]
pub struct Known(pub Vec<Offline>);

impl gpui::Global for Known {}

/// The name of the disk not connected that `path` (an app path on the computer) is on.
pub fn disk_of(path: &str, cx: &gpui::App) -> Option<String> {
    let known = cx.try_global::<Known>()?;
    holding(&known.0, path).map(Offline::name)
}

/// The disks fsd keeps entries of that aren't connected. Blocks: off the UI thread.
#[cfg(feature = "fsd")]
pub fn disks() -> Vec<Offline> {
    ferry_core::fsd::offline_disks()
        .into_iter()
        .map(|d| Offline {
            path: d.path,
            entries: d.entries,
        })
        .collect()
}

#[cfg(not(feature = "fsd"))]
pub fn disks() -> Vec<Offline> {
    vec![]
}

/// What's directly in `dir` (an app path on the computer) from fsd's index, when `dir` is on a
/// disk that isn't connected, with the disk's name. Blocks: off the UI thread.
#[cfg(feature = "fsd")]
pub fn folder(dir: &str) -> Option<(String, Vec<Entry>)> {
    ferry_core::fsd::offline_folder(dir).map(|(d, es)| {
        let d = Offline {
            path: d.path,
            entries: d.entries,
        };
        (d.name(), es)
    })
}

#[cfg(not(feature = "fsd"))]
pub fn folder(_: &str) -> Option<(String, Vec<Entry>)> {
    None
}

/// The disk of `disks` that `path` is on, if any.
pub fn holding<'a>(disks: &'a [Offline], path: &str) -> Option<&'a Offline> {
    disks.iter().find(|d| {
        let root = d.path.trim_end_matches('/');
        path == root || path.starts_with(&format!("{root}/")) || root.is_empty()
    })
}

/// What a pane says while it shows an offline disk's folder from the index.
pub fn notice(disk: &str) -> String {
    format!(
        "{disk} isn't connected: these are its files as Ferry Service last saw them. Connect it to open or change them."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_on_the_disk_whose_folder_holds_it() {
        let disks = vec![Offline {
            path: "/Volumes/Photos".into(),
            entries: 3,
        }];
        assert_eq!(
            holding(&disks, "/Volumes/Photos").map(|d| d.name()),
            Some("Photos".into())
        );
        assert!(holding(&disks, "/Volumes/Photos/2024").is_some());
        assert!(holding(&disks, "/Volumes/Photos 2").is_none());
        assert!(holding(&disks, "/Users").is_none());
    }
}
