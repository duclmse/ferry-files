//! Folders of this computer listed before they're asked for, several at once: going through
//! 170,000 items one folder at a time took 2.1 s, and this way 0.6 s.

use crate::device::{Device, Entry, Result};
use rayon::prelude::*;
use std::collections::HashMap;

/// What's in the folders listed so far, by their paths. Any other is listed when it's asked for.
#[derive(Default)]
pub(super) struct Ahead(HashMap<String, Vec<Entry>>);

/// Whether folders under `dir` can be listed several at once: another device takes one thing at
/// a time, and an archive's are already in memory.
fn together(dev: &Device, dir: &str) -> bool {
    dev.kind() == "pc" && !crate::inside::is_inside(dir)
}

/// Whether the folder `e` is one to list ahead. One reached through a link isn't, as links can
/// lead round in circles, more of them at each turn.
fn goes_into(e: &Entry) -> bool {
    e.dir
        && std::fs::symlink_metadata(crate::platform::native(&e.path))
            .is_ok_and(|m| !m.is_symlink())
}

impl Ahead {
    /// `dir` and every folder under it.
    pub(super) fn under(dev: &Device, dir: &str) -> Ahead {
        let mut out = Ahead::default();
        if !together(dev, dir) {
            return out;
        }
        let mut level = vec![dir.to_string()];
        while !level.is_empty() {
            let listed: Vec<_> = level
                .into_par_iter()
                .filter_map(|d| {
                    // One that can't be listed says why when it's asked for.
                    let items = dev.listdir(&d).ok()?;
                    let next: Vec<String> = items
                        .iter()
                        .filter(|e| goes_into(e))
                        .map(|e| e.path.clone())
                        .collect();
                    Some((d, items, next))
                })
                .collect();
            level = vec![];
            for (d, items, next) in listed {
                level.extend(next);
                out.0.insert(d, items);
            }
        }
        out
    }

    /// `a_dir`, `b_dir` and the folders at the same places under both, those `shown` says.
    pub(super) fn of_both(
        a: &Device,
        a_dir: &str,
        b: &Device,
        b_dir: &str,
        shown: impl Fn(&Entry) -> bool + Sync,
    ) -> (Ahead, Ahead) {
        let mut out = (Ahead::default(), Ahead::default());
        if !(together(a, a_dir) && together(b, b_dir)) {
            return out;
        }
        let mut level = vec![(a_dir.to_string(), b_dir.to_string())];
        while !level.is_empty() {
            let listed: Vec<_> = level
                .into_par_iter()
                .filter_map(|(x, y)| {
                    let (mine, theirs) = (a.listdir(&x).ok()?, b.listdir(&y).ok()?);
                    let there: HashMap<&str, &Entry> = theirs
                        .iter()
                        .filter(|e| e.dir)
                        .map(|e| (e.name.as_str(), e))
                        .collect();
                    let next: Vec<(String, String)> = mine
                        .iter()
                        .filter(|e| e.dir && shown(e))
                        .filter_map(|e| Some((e, *there.get(e.name.as_str())?)))
                        .filter(|(e, t)| goes_into(e) && goes_into(t))
                        .map(|(e, t)| (e.path.clone(), t.path.clone()))
                        .collect();
                    Some(((x, mine), (y, theirs), next))
                })
                .collect();
            level = vec![];
            for ((x, mine), (y, theirs), next) in listed {
                level.extend(next);
                out.0.0.insert(x, mine);
                out.1.0.insert(y, theirs);
            }
        }
        out
    }

    /// What's in `dir`, once: it isn't kept after.
    pub(super) fn listdir(&mut self, dev: &Device, dir: &str) -> Result<Vec<Entry>> {
        match self.0.remove(dir) {
            Some(items) => Ok(items),
            None => dev.listdir(dir),
        }
    }
}
