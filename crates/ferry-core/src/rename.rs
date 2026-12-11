//! Renaming many items at once: the rules and the new names they give are ferry-logic's
//! (`ferry_logic::rename`); renaming them on a device, in an order that works, is here.

pub use ferry_logic::rename::*;

use crate::device::{basename, dirname, join, Device};

/// Renames each (path, new name) on `dev`, in an order where no item takes a name another still
/// has; items swapping names go by way of a temporary name. Returns what was renamed as (path
/// now, name before), and the error that stopped it, if one did. Slow: on a background thread.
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
    let mut done = vec![];
    let mut aside = 0;
    while !pending.is_empty() {
        let free = pending.iter().position(|(path, new, _)| {
            let target = join(&dirname(path), new).to_lowercase();
            !pending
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
            Ok(now) if free.is_some() => {
                let (_, _, before) = pending.remove(i);
                done.push((now, before));
            }
            Ok(now) => pending[i].0 = now,
            Err(e) => {
                let note = if basename(&path) != pending[i].2 {
                    format!(" ({} is called {} for now.)", pending[i].2, basename(&path))
                } else {
                    String::new()
                };
                return (done, Some(format!("{e}{note}")));
            }
        }
    }
    (done, None)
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
}
