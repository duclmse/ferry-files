//! Undo: how to take back a file action, and doing it. Each undo first checks that things are still
//! as the action left them; if not, it says what changed and does nothing. Devices are named by
//! their ids in `AppState`.

use crate::device::{basename, dirname, join};
use crate::state::AppState;
use crate::transfer::{Opts, run_transfer};
use std::sync::atomic::AtomicBool;

#[derive(Clone, Debug, PartialEq)]
pub enum Undo {
    /// Renamed items: (path now, name before).
    Renames {
        src: String,
        items: Vec<(String, String)>,
    },
    /// A new, empty file or folder.
    Create {
        src: String,
        path: String,
        folder: bool,
    },
    /// Deleted items, in the order they went: (path, was a folder, backup of a file).
    Delete {
        src: String,
        items: Vec<(String, bool, Option<String>)>,
    },
    /// What went to the computer's Trash, from these places (app paths).
    Trash { items: Vec<String> },
    /// What a copy made (files, or folders with everything in them).
    Copy { to: String, made: Vec<String> },
    /// Moved items: (path now, folder they came from).
    Move {
        from: String,
        to: String,
        back: Vec<(String, String)>,
    },
}

impl Undo {
    /// The folders it changes, on which device: panes showing them list them again.
    pub fn folders(&self) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = match self {
            Undo::Renames { src, items } => items
                .iter()
                .map(|(p, _)| (src.clone(), dirname(p)))
                .collect(),
            Undo::Create { src, path, .. } => vec![(src.clone(), dirname(path))],
            Undo::Delete { src, items } => items
                .iter()
                .map(|(p, _, _)| (src.clone(), dirname(p)))
                .collect(),
            Undo::Trash { items } => items
                .iter()
                .map(|p| ("pc".to_string(), dirname(p)))
                .collect(),
            Undo::Copy { to, made } => made.iter().map(|p| (to.clone(), dirname(p))).collect(),
            Undo::Move { from, to, back } => back
                .iter()
                .flat_map(|(now, dir)| [(to.clone(), dirname(now)), (from.clone(), dir.clone())])
                .collect(),
        };
        out.sort();
        out.dedup();
        out
    }
}

/// Does the opposite of `u`; says what it did. Slow: on a background thread.
pub fn run(st: &AppState, u: &Undo) -> Result<String, String> {
    let msg = |e: crate::device::DevError| e.to_string();
    let dev = |src: &str| st.source(Some(src));
    match u {
        Undo::Renames { src, items } => {
            let d = dev(src)?;
            for (now, _) in items {
                if d.stat(now).map_err(msg)?.is_none() {
                    return Err(format!("{} isn't there any more.", basename(now)));
                }
            }
            // In an order that works again: names that were swapped, folders and items in them.
            if let (_, Some(e)) = crate::rename::rename_all(&d, items.clone()) {
                return Err(e);
            }
            Ok(match items.as_slice() {
                [(_, old)] => format!("Renamed back to {old}."),
                _ => format!("Renamed {} items back.", items.len()),
            })
        }
        Undo::Create { src, path, folder } => {
            let d = dev(src)?;
            match d.stat(path).map_err(msg)? {
                None => return Err(format!("{} isn't there any more.", basename(path))),
                Some(e) if !folder && e.size > 0 => {
                    return Err(format!(
                        "{} has been written to since. Delete it yourself if you mean to.",
                        basename(path)
                    ));
                }
                Some(_) => {}
            }
            d.remove(path).map_err(msg)?;
            Ok(format!("Removed {}.", basename(path)))
        }
        Undo::Delete { src, items } => {
            let d = dev(src)?;
            for (path, _, _) in items {
                if d.stat(path).map_err(msg)?.is_some() {
                    return Err(format!(
                        "Something called {} is there again.",
                        basename(path)
                    ));
                }
            }
            // Folders first (outermost first), then the files back into them.
            let mut dirs: Vec<&String> = items.iter().filter(|x| x.1).map(|x| &x.0).collect();
            dirs.sort_by_key(|d| d.matches('/').count());
            for p in dirs {
                d.mkdir(p).map_err(msg)?;
            }
            for (path, _, backup) in items.iter().filter(|x| !x.1) {
                let Some(file) = backup else {
                    return Err(format!("There's no backup of {}.", basename(path)));
                };
                crate::safety::restore(&d, src == "pc", file, path, &st.dbs)?;
            }
            Ok(match items.as_slice() {
                [(path, _, _)] => format!("Put {} back.", basename(path)),
                _ => format!("Put {} items back.", items.len()),
            })
        }
        Undo::Trash { items } => {
            // Last in, first out: a folder trashed after what was in it comes back first.
            for path in items.iter().rev() {
                crate::platform::put_back(&crate::platform::native(path))?;
            }
            Ok(match items.as_slice() {
                [path] => format!("Put {} back.", basename(path)),
                _ => format!("Put {} items back.", items.len()),
            })
        }
        Undo::Copy { to, made } => {
            let d = dev(to)?;
            for path in made {
                if d.stat(path).map_err(msg)?.is_none() {
                    return Err(format!("{} isn't there any more.", basename(path)));
                }
            }
            for path in made {
                crate::files::remove_all(&d, path)?;
            }
            Ok(format!(
                "Removed the copies. Their files are in Backups on {}.",
                crate::platform::COMPUTER
            ))
        }
        Undo::Move { from, to, back } => {
            let (a, b) = (dev(to)?, dev(from)?);
            for (now, _) in back {
                if a.stat(now).map_err(msg)?.is_none() {
                    return Err(format!("{} isn't there any more.", basename(now)));
                }
            }
            // One move back per folder they came from.
            let mut groups: Vec<(String, Vec<String>)> = vec![];
            for (now, dir) in back {
                match groups.iter_mut().find(|g| g.0 == *dir) {
                    Some(g) => g.1.push(now.clone()),
                    None => groups.push((dir.clone(), vec![now.clone()])),
                }
            }
            let stop = AtomicBool::new(false);
            let opts = Opts {
                moving: true,
                ..Opts::default()
            };
            let mut moved = 0;
            for (dir, items) in groups {
                let r = run_transfer(&a, &b, from == to, 0, &items, &dir, opts, &stop, |_| {})?;
                moved += r.copied + r.moved;
                if let Some((name, why)) = r.skipped.first() {
                    return Err(format!("Moved {moved} back, then {name}: {why}"));
                }
            }
            Ok(format!("Moved {moved} back."))
        }
    }
}

/// Where a renamed item is now: `path`'s folder, with `name`.
pub fn renamed(path: &str, name: &str) -> String {
    join(&dirname(path), name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::Device;

    #[test]
    fn a_rename_and_a_new_folder_are_taken_back() {
        let dir = std::env::temp_dir().join(format!("ferry-undo-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let st = AppState::default();
        let mac: &Device = &st.pc;
        let top = crate::platform::app_path(&dir);
        let a = join(&top, "a.txt");
        mac.write(&a, b"hi", None, true).unwrap();
        let b = mac.rename(&a, "b.txt").unwrap();
        let u = Undo::Renames {
            src: "pc".into(),
            items: vec![(b.clone(), "a.txt".into())],
        };
        assert_eq!(run(&st, &u).unwrap(), "Renamed back to a.txt.");
        assert!(mac.stat(&a).unwrap().is_some());
        // Not again: it isn't there to rename any more.
        assert!(run(&st, &u).is_err());
        let made = join(&top, "made");
        mac.mkdir(&made).unwrap();
        let u = Undo::Create {
            src: "pc".into(),
            path: made.clone(),
            folder: true,
        };
        run(&st, &u).unwrap();
        assert!(mac.stat(&made).unwrap().is_none());
        assert_eq!(renamed(&a, "c.txt"), join(&top, "c.txt"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn renames_in_a_renamed_folder_and_swapped_names_are_taken_back() {
        let dir = std::env::temp_dir().join(format!("ferry-undo-deep-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("a")).unwrap();
        for n in ["1", "2", "3", "4"] {
            std::fs::write(dir.join("a").join(n), n).unwrap();
        }
        let st = AppState::default();
        let top = crate::platform::app_path(&dir);
        let at = |p: &str| join(&top, p);
        // 1 and 2 swap; 3 takes the name 4 had.
        let (items, err) = crate::rename::rename_all(
            &st.pc,
            vec![
                (at("a"), "b".into()),
                (at("a/1"), "2".into()),
                (at("a/2"), "1".into()),
                (at("a/3"), "4".into()),
                (at("a/4"), "5".into()),
            ],
        );
        assert!(err.is_none(), "{err:?}");
        let read = |p: &str| std::fs::read_to_string(dir.join(p)).unwrap();
        assert_eq!((read("b/2"), read("b/4")), ("1".into(), "3".into()));
        let u = Undo::Renames {
            src: "pc".into(),
            items,
        };
        assert_eq!(run(&st, &u).unwrap(), "Renamed 5 items back.");
        for n in ["1", "2", "3", "4"] {
            assert_eq!(read(&format!("a/{n}")), n);
        }
        assert!(!dir.join("b").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
