//! Renaming many items at once: the rules and the new names they give are ferry-logic's
//! (`ferry_logic::rename`); renaming them on a device, in an order that works, is here.

pub use ferry_logic::rename::*;

use crate::device::{basename, dirname, join, Device};

/// Renames each (path, new name) on `dev`, in an order where no item takes a name another still
/// has; items swapping names go by way of a temporary name. A folder is renamed after the items
/// in it, whose paths would be gone otherwise. Returns what was renamed as (path now, name
/// before), folders before what's in them, and the error that stopped it, if one did. The paths
/// are those at the end, in folders renamed too. Slow: on a background thread.
pub fn rename_all(
    dev: &Device,
    items: Vec<(String, String)>,
) -> (Vec<(String, String)>, Option<String>) {
    // (path now, new name, name before)
    let mut pending: Vec<(String, String, String)> = items
        .into_iter()
        .filter(|(path, new)| basename(path) != new)
        .map(|(path, new)| (path.clone(), new, basename(&path).to_string()))
        .collect();
    pending.sort_by_key(|(path, _, _)| std::cmp::Reverse(depth(path)));
    let mut done: Vec<(String, String)> = vec![];
    let mut aside = 0;
    while !pending.is_empty() {
        // The deepest ones left: only items in one folder can be in each other's way.
        let level = depth(&pending[0].0);
        let deepest = &pending[..pending.partition_point(|(path, _, _)| depth(path) == level)];
        let free = deepest.iter().position(|(path, new, _)| {
            let target = join(&dirname(path), new).to_lowercase();
            !deepest
                .iter()
                .any(|(other, _, _)| other != path && other.to_lowercase() == target)
        });
        let (i, name) = match free {
            Some(i) => (i, pending[i].1.clone()),
            None => {
                // A ring of names: one steps aside first.
                aside += 1;
                (0, format!("{}.renaming-{aside}", pending[0].2))
            }
        };
        let path = pending[i].0.clone();
        match dev.rename(&path, &name) {
            Ok(now) => {
                // What was renamed in it has gone with it.
                for (p, _) in &mut done {
                    if let Some(to) = under(p, &path, &now) {
                        *p = to;
                    }
                }
                if free.is_some() {
                    let (_, _, before) = pending.remove(i);
                    done.push((now, before));
                } else {
                    pending[i].0 = now;
                }
            }
            Err(e) => {
                let note = if basename(&path) != pending[i].2 {
                    format!(" ({} is called {} for now.)", pending[i].2, basename(&path))
                } else {
                    String::new()
                };
                return (outermost_first(done), Some(format!("{e}{note}")));
            }
        }
    }
    (outermost_first(done), None)
}

/// How many folders deep `path` is.
fn depth(path: &str) -> usize {
    path.matches('/').count()
}

fn outermost_first(mut done: Vec<(String, String)>) -> Vec<(String, String)> {
    done.sort_by_key(|(now, _)| depth(now));
    done
}

/// `path` with `old` (the item itself or a folder above it) at `new`; None when it isn't `old`
/// or in it.
fn under(path: &str, old: &str, new: &str) -> Option<String> {
    let rest = path.strip_prefix(old)?;
    (rest.is_empty() || rest.starts_with('/')).then(|| format!("{new}{rest}"))
}

/// Where the item that was at `path` is after the renames `done` (path now, name before, as
/// `rename_all` returns them), or None when none of them moved it. Each folder on the way is
/// followed once, so names that were swapped come out right.
pub fn followed(path: &str, done: &[(String, String)]) -> Option<String> {
    let mut pairs: Vec<(String, &String)> = done
        .iter()
        .map(|(now, before)| (join(&dirname(now), before), now))
        .collect();
    pairs.sort_by_key(|(_, now)| depth(now));
    follow_levels(
        path,
        pairs.iter().map(|(old, now)| (old.as_str(), now.as_str())),
    )
}

/// Where the item at `path` is once the renames `done` are taken back: `followed`, the other way.
pub fn followed_back(path: &str, done: &[(String, String)]) -> Option<String> {
    let mut pairs: Vec<(&String, String)> = done
        .iter()
        .map(|(now, before)| (now, join(&dirname(now), before)))
        .collect();
    pairs.sort_by_key(|(now, _)| std::cmp::Reverse(depth(now)));
    follow_levels(
        path,
        pairs.iter().map(|(now, old)| (now.as_str(), old.as_str())),
    )
}

/// `path` taken through the (from, to) of `pairs`, at most one of each depth.
fn follow_levels<'a>(
    path: &str,
    pairs: impl Iterator<Item = (&'a str, &'a str)>,
) -> Option<String> {
    let mut at: Option<String> = None;
    let mut level = None;
    for (from, to) in pairs {
        if level == Some(depth(from)) {
            continue;
        }
        if let Some(next) = under(at.as_deref().unwrap_or(path), from, to) {
            level = Some(depth(from));
            at = Some(next);
        }
    }
    at
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_that_swap_go_by_way_of_another() {
        let dir = std::env::temp_dir().join(format!("ferry-rename-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let top = crate::platform::app_path(&dir);
        let dev = Device::new(Box::new(crate::local::Local));
        let (a, b) = (join(&top, "a.txt"), join(&top, "b.txt"));
        std::fs::write(dir.join("a.txt"), "A").unwrap();
        std::fs::write(dir.join("b.txt"), "B").unwrap();
        let (done, err) = rename_all(
            &dev,
            vec![(a.clone(), "b.txt".into()), (b.clone(), "a.txt".into())],
        );
        assert!(err.is_none(), "{err:?}");
        assert_eq!(done.len(), 2);
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "B");
        assert_eq!(std::fs::read_to_string(dir.join("b.txt")).unwrap(), "A");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_folder_is_renamed_after_the_items_in_it() {
        let dir = std::env::temp_dir().join(format!("ferry-rename-deep-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("a/in")).unwrap();
        std::fs::create_dir_all(dir.join("b")).unwrap();
        std::fs::write(dir.join("a/in/x.txt"), "X").unwrap();
        std::fs::write(dir.join("a/in/y.txt"), "Y").unwrap();
        let top = crate::platform::app_path(&dir);
        let at = |p: &str| join(&top, p);
        let dev = Device::new(Box::new(crate::local::Local));
        // The folders swap names, as do the files in one: each by way of another name.
        let (done, err) = rename_all(
            &dev,
            vec![
                (at("a"), "b".into()),
                (at("a/in"), "inner".into()),
                (at("a/in/x.txt"), "y.txt".into()),
                (at("a/in/y.txt"), "x.txt".into()),
                (at("b"), "a".into()),
            ],
        );
        assert!(err.is_none(), "{err:?}");
        let read = |p: &str| std::fs::read_to_string(dir.join(p)).unwrap();
        assert_eq!(read("b/inner/y.txt"), "X");
        assert_eq!(read("b/inner/x.txt"), "Y");
        assert!(dir.join("a").is_dir() && !dir.join("a/in").exists());
        // Where each is at the end, folders first.
        assert_eq!(done.len(), 5);
        assert!(done.iter().all(|(now, _)| dev.stat(now).unwrap().is_some()));
        assert!(done.is_sorted_by_key(|(now, _)| depth(now)));
        // And what was at a path is found again, there and back.
        for (old, now) in [
            ("a", "b"),
            ("b", "a"),
            ("a/in/x.txt", "b/inner/y.txt"),
            ("a/in/y.txt", "b/inner/x.txt"),
            ("a/other", "b/other"),
        ] {
            assert_eq!(followed(&at(old), &done), Some(at(now)));
            assert_eq!(followed_back(&at(now), &done), Some(at(old)));
        }
        assert_eq!(followed(&at("ab"), &done), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
