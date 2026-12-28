//! What fills a folder of the computer: each item in it with its size, a folder's being all it
//! holds at any depth, biggest first. Folders are summed from fsd's index where it has them
//! (`settings::folder_size_indexed_or_stop`), else walked.

use crate::platform;
use rayon::prelude::*;
use std::sync::atomic::{AtomicBool, Ordering};

/// An item of the folder, and what it takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    pub name: String,
    /// Its app path.
    pub path: String,
    pub dir: bool,
    pub bytes: u64,
    /// Files it holds (1 for a file).
    pub files: u64,
    /// False while a folder isn't summed yet.
    pub done: bool,
}

/// A folder's items, biggest first.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Space {
    pub parts: Vec<Part>,
    /// The bytes of the parts summed so far.
    pub bytes: u64,
    /// Whether every part is summed.
    pub complete: bool,
}

impl Space {
    fn sorted(mut parts: Vec<Part>) -> Space {
        parts.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.name.cmp(&b.name)));
        Space {
            bytes: parts.iter().map(|p| p.bytes).sum(),
            complete: parts.iter().all(|p| p.done),
            parts,
        }
    }
}

/// The items in `dir` (an app path on the computer) and their sizes. `emit` is told the map as
/// it fills in: at once with the files and the folders not summed yet, then after each folder.
/// Links aren't followed. Stops once `stop` is set, with the parts summed by then.
pub fn map(dir: &str, stop: &AtomicBool, emit: impl Fn(&Space)) -> Result<Space, String> {
    let native = platform::native(dir);
    let read = std::fs::read_dir(&native)
        .map_err(|e| format!("Can't read {}: {e}", platform::shown(dir)))?;
    let mut parts = vec![];
    for e in read.flatten() {
        let Ok(meta) = e.path().symlink_metadata() else {
            continue;
        };
        let dir = meta.is_dir();
        parts.push(Part {
            name: e.file_name().to_string_lossy().into_owned(),
            path: platform::app_path(&e.path()),
            dir,
            bytes: if dir { 0 } else { meta.len() },
            files: u64::from(!dir),
            done: !dir,
        });
    }
    emit(&Space::sorted(parts.clone()));
    // Several folders at once: 1,600 of a few files each took 0.6 s one after another, and 0.3 s
    // together. This thread tells of each as it comes.
    let dirs: Vec<(usize, std::path::PathBuf)> = parts
        .iter()
        .enumerate()
        .filter(|(_, p)| p.dir)
        .map(|(i, p)| (i, platform::native(&p.path)))
        .collect();
    let (tell, told) = std::sync::mpsc::channel();
    std::thread::scope(|s| {
        s.spawn(move || {
            dirs.into_par_iter().for_each_with(tell, |tell, (i, at)| {
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                let size = crate::settings::folder_size_indexed_or_stop(&at, stop, |_| {});
                if let Some(size) = size {
                    let _ = tell.send((i, size));
                }
            });
        });
        for (i, (files, bytes)) in told {
            parts[i].files = files;
            parts[i].bytes = bytes;
            parts[i].done = true;
            emit(&Space::sorted(parts.clone()));
        }
    });
    Ok(Space::sorted(parts))
}

/// A part's share of `total`, 0 to 1.
pub fn share(part: u64, total: u64) -> f32 {
    if total == 0 {
        0.
    } else {
        (part as f64 / total as f64) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_biggest_comes_first_and_folders_hold_their_files() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir_all(root.join("big/deep")).unwrap();
        std::fs::write(root.join("big/deep/a.bin"), vec![0u8; 5000]).unwrap();
        std::fs::write(root.join("big/b.bin"), vec![0u8; 1000]).unwrap();
        std::fs::write(root.join("small.txt"), b"hi").unwrap();
        std::fs::create_dir(root.join("empty")).unwrap();
        let seen = std::sync::Mutex::new(0);
        let go = AtomicBool::new(false);
        let s = map(&platform::app_path(root), &go, |_| {
            *seen.lock().unwrap() += 1
        })
        .unwrap();
        assert!(s.complete);
        let names: Vec<_> = s.parts.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["big", "small.txt", "empty"]);
        assert_eq!((s.parts[0].bytes, s.parts[0].files), (6000, 2));
        assert_eq!(s.bytes, 6002);
        // At once, then after each of the two folders.
        assert_eq!(*seen.lock().unwrap(), 3);
        assert!((share(s.parts[0].bytes, s.bytes) - 0.9997).abs() < 0.001);
    }

    #[test]
    fn a_folder_that_cant_be_read_says_so() {
        let tmp = tempfile::tempdir().unwrap();
        let gone = platform::app_path(&tmp.path().join("missing"));
        let go = AtomicBool::new(false);
        assert!(
            map(&gone, &go, |_| {})
                .unwrap_err()
                .starts_with("Can't read")
        );
    }

    #[test]
    fn stopped_it_leaves_folders_unsummed() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir(tmp.path().join("a")).unwrap();
        let stop = AtomicBool::new(true);
        let s = map(&platform::app_path(tmp.path()), &stop, |_| {}).unwrap();
        assert!(!s.complete);
    }
}
