//! A search's groups beside an earlier one's, for the same folders: which are new, which
//! changed, and which of the earlier ones are gone (their pictures deleted, or no longer alike).

use std::collections::{HashMap, HashSet};
use std::hash::Hash;

/// How a group found now stands to the groups found before.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    /// The same pictures as a group before.
    Same,
    /// Some of its pictures were in a group before, but not just these.
    Changed,
    /// None of its pictures were in a group before.
    New,
}

/// What changed between two searches' groups.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    /// Each group now, by its index.
    pub groups: Vec<Change>,
    /// The groups before (indexes) none of whose pictures are in a group now.
    pub gone: Vec<usize>,
}

impl Changes {
    pub fn count(&self, c: Change) -> usize {
        self.groups.iter().filter(|&&x| x == c).count()
    }
}

/// `now`'s groups beside `before`'s, their pictures named by `K` (a folder and a path, say).
pub fn changes<K: Eq + Hash>(before: &[Vec<K>], now: &[Vec<K>]) -> Changes {
    let was: HashMap<&K, usize> = before
        .iter()
        .enumerate()
        .flat_map(|(i, g)| g.iter().map(move |k| (k, i)))
        .collect();
    let groups = now
        .iter()
        .map(|g| {
            let from: HashSet<usize> = g.iter().filter_map(|k| was.get(k).copied()).collect();
            match (from.len(), from.iter().next()) {
                (0, _) => Change::New,
                (1, Some(&i)) if before[i].len() == g.len() => Change::Same,
                _ => Change::Changed,
            }
        })
        .collect();
    let in_one: HashSet<&K> = now.iter().flatten().collect();
    let gone = before
        .iter()
        .enumerate()
        .filter(|(_, g)| !g.iter().any(|k| in_one.contains(k)))
        .map(|(i, _)| i)
        .collect();
    Changes { groups, gone }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_are_new_changed_same_or_gone() {
        let before = vec![
            vec!["a", "b"],
            vec!["c", "d"],
            vec!["e", "f"],
            vec!["x", "y"],
        ];
        let now = vec![
            vec!["b", "a"],      // the same, in another order
            vec!["c", "d", "g"], // grew
            vec!["e"],           // can't be a group alone, but shrank all the same
            vec!["h", "i"],      // new
            vec!["f", "x"],      // joined two
        ];
        let now: Vec<Vec<&str>> = now.into_iter().filter(|g| g.len() > 1).collect();
        let c = changes(&before, &now);
        assert_eq!(
            c.groups,
            [Change::Same, Change::Changed, Change::New, Change::Changed]
        );
        assert_eq!(c.gone, Vec::<usize>::new());
        assert_eq!(c.count(Change::Changed), 2);

        let c = changes(&before, &[vec!["a", "b"]]);
        assert_eq!(c.groups, [Change::Same]);
        assert_eq!(c.gone, [1, 2, 3]);
    }

    #[test]
    fn a_group_that_lost_a_picture_changed() {
        let c = changes(&[vec![1, 2, 3]], &[vec![1, 2]]);
        assert_eq!(c.groups, [Change::Changed]);
        assert!(c.gone.is_empty());
    }
}
