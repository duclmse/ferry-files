//! Similar pictures, the maths of it: the pairs of perceptual hashes within a distance of each
//! other (a BK-tree), and the groups those pairs make. The hashes themselves are made by
//! `fs_protocol::pictures`, which fsd uses too, so a hash fsd makes is the one Ferry makes.

pub mod align;

/// How many bits two `detail` hashes differ in.
pub fn detail_distance(a: &[u64; 4], b: &[u64; 4]) -> u32 {
    a.iter().zip(b).map(|(x, y)| (x ^ y).count_ones()).sum()
}

/// How many bits two hashes differ in.
pub fn distance(a: u64, b: u64) -> u32 {
    (a ^ b).count_ones()
}

/// Hashes kept for finding those near one, in fewer comparisons than all of them: each node's
/// children are filed by their distance from it, so a search within `t` of a hash only goes into
/// children whose distance is within `t` of its own (the triangle inequality).
/// A node: its hash, its index in what was added, and its children by distance.
type Node = (u64, usize, Vec<(u32, usize)>);

#[derive(Default)]
pub struct BkTree {
    nodes: Vec<Node>,
}

impl BkTree {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds `hash`, known by `id`.
    pub fn add(&mut self, hash: u64, id: usize) {
        let new = self.nodes.len();
        self.nodes.push((hash, id, Vec::new()));
        if new == 0 {
            return;
        }
        let mut at = 0;
        loop {
            let d = distance(self.nodes[at].0, hash);
            match self.nodes[at].2.iter().find(|(k, _)| *k == d) {
                Some(&(_, next)) => at = next,
                None => {
                    self.nodes[at].2.push((d, new));
                    return;
                }
            }
        }
    }

    /// The ids of the hashes within `t` bits of `hash`, with their distances.
    pub fn near(&self, hash: u64, t: u32) -> Vec<(usize, u32)> {
        let mut out = Vec::new();
        if self.nodes.is_empty() {
            return out;
        }
        let mut todo = vec![0];
        while let Some(at) = todo.pop() {
            let (h, id, kids) = &self.nodes[at];
            let d = distance(*h, hash);
            if d <= t {
                out.push((*id, d));
            }
            todo.extend(
                kids.iter()
                    .filter(|(k, _)| k.abs_diff(d) <= t)
                    .map(|&(_, n)| n),
            );
        }
        out
    }
}

/// The groups of pictures whose hashes are within `t` bits of each other, as indexes into
/// `hashes`: each of two or more, its pictures in the order given, the groups in the order of
/// their first picture.
pub fn groups(hashes: &[u64], t: u32) -> Vec<Vec<usize>> {
    groups_where(hashes, t, |_, _| true)
}

/// `groups`, of the pairs within `t` that are `alike` too (their `detail` hashes close, say).
/// A group with two pictures further apart or not alike is split (`cluster`), so each part is
/// one picture and those within `t` of it and alike.
pub fn groups_where(
    hashes: &[u64],
    t: u32,
    alike: impl Fn(usize, usize) -> bool,
) -> Vec<Vec<usize>> {
    let pairs = pairs_where(hashes, t, &alike);
    cluster(hashes.len(), &pairs, |a, b| {
        distance(hashes[a], hashes[b]) > t || !alike(a, b)
    })
}

/// The pairs `groups_where` joins, each once, the lower index first: within `t` and `alike`.
pub fn pairs_where(
    hashes: &[u64],
    t: u32,
    alike: impl Fn(usize, usize) -> bool,
) -> Vec<(usize, usize)> {
    let mut tree = BkTree::new();
    for (i, &h) in hashes.iter().enumerate() {
        tree.add(h, i);
    }
    let mut pairs = Vec::new();
    for (i, &h) in hashes.iter().enumerate() {
        pairs.extend(
            tree.near(h, t)
                .into_iter()
                .filter(|&(j, _)| j > i && alike(i, j))
                .map(|(j, _)| (i, j)),
        );
    }
    pairs
}

/// Joins `n` things into groups by the pairs found alike (union-find), then splits any group
/// with two members `far` apart: a chain of close pairs (A like B, B like C…) would otherwise
/// gather pictures that aren't alike at all. A group is split around its member with the most
/// pairs in it, which takes those it's paired with, again until none is left; so each part is
/// one picture and those like it. Groups of one are left out.
pub fn cluster(
    n: usize,
    pairs: &[(usize, usize)],
    far: impl Fn(usize, usize) -> bool,
) -> Vec<Vec<usize>> {
    let mut up: Vec<usize> = (0..n).collect();
    fn root(up: &mut [usize], mut i: usize) -> usize {
        while up[i] != i {
            up[i] = up[up[i]];
            i = up[i];
        }
        i
    }
    for &(a, b) in pairs {
        let (ra, rb) = (root(&mut up, a), root(&mut up, b));
        if ra != rb {
            up[ra.max(rb)] = ra.min(rb);
        }
    }
    let mut by_root: std::collections::BTreeMap<usize, Vec<usize>> = Default::default();
    for i in 0..n {
        let r = root(&mut up, i);
        by_root.entry(r).or_default().push(i);
    }
    let mut paired: std::collections::HashMap<usize, Vec<usize>> = Default::default();
    for &(a, b) in pairs {
        paired.entry(a).or_default().push(b);
        paired.entry(b).or_default().push(a);
    }
    let mut out = Vec::new();
    for g in by_root.into_values().filter(|g| g.len() > 1) {
        let spread = g
            .iter()
            .enumerate()
            .any(|(i, &a)| g[i + 1..].iter().any(|&b| far(a, b)));
        if !spread {
            out.push(g);
            continue;
        }
        let mut left: std::collections::BTreeSet<usize> = g.into_iter().collect();
        let mut parts = Vec::new();
        while !left.is_empty() {
            let mates = |i: usize| -> Vec<usize> {
                paired
                    .get(&i)
                    .map(|m| m.iter().copied().filter(|j| left.contains(j)).collect())
                    .unwrap_or_default()
            };
            // The most pairs, the first on a tie.
            let centre = left
                .iter()
                .copied()
                .max_by_key(|&i| (mates(i).len(), std::cmp::Reverse(i)))
                .unwrap_or(0);
            let mut part = mates(centre);
            part.push(centre);
            part.sort_unstable();
            for i in &part {
                left.remove(i);
            }
            if part.len() > 1 {
                parts.push(part);
            }
        }
        out.extend(parts);
    }
    out.sort_by_key(|g| g[0]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A small, fast random number source, the same each run.
    fn random(seed: &mut u64) -> u64 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        *seed
    }

    #[test]
    fn the_tree_finds_what_comparing_every_hash_finds() {
        let mut seed = 0x9e37_79b9_7f4a_7c15;
        // Random hashes, and near copies of some, so there's something within reach.
        let mut hashes: Vec<u64> = (0..8_000).map(|_| random(&mut seed)).collect();
        for i in 0..2_000 {
            let base = hashes[i * 3];
            let flips = (0..(i % 9)).fold(0u64, |m, _| m | 1 << (random(&mut seed) % 64));
            hashes.push(base ^ flips);
        }
        let mut tree = BkTree::new();
        for (i, &h) in hashes.iter().enumerate() {
            tree.add(h, i);
        }
        for t in [0, 4, 8] {
            for &probe in hashes.iter().step_by(97) {
                let mut got: Vec<_> = tree.near(probe, t);
                got.sort_unstable();
                let want: Vec<_> = hashes
                    .iter()
                    .enumerate()
                    .map(|(i, &h)| (i, distance(h, probe)))
                    .filter(|&(_, d)| d <= t)
                    .collect();
                assert_eq!(got, want, "t {t}");
            }
        }
    }

    #[test]
    fn pictures_within_reach_are_grouped_and_a_chain_is_split() {
        let a = 0u64;
        let b = 0b111;
        let other = !0u64;
        assert_eq!(groups(&[a, other, b], 4), vec![vec![0, 2]]);
        assert!(groups(&[a, other], 4).is_empty());
        // 0 ~ 1 ~ 2 ~ 3 ~ 4, each 3 bits from the next: 0 and 4 are 12 apart, more than 3.
        let chain: Vec<u64> = (0..5).map(|i| (1u64 << (3 * i)) - 1).collect();
        let g = groups(&chain, 3);
        assert!(g.len() >= 2, "{g:?}");
        for part in &g {
            for &x in part {
                for &y in part {
                    assert!(distance(chain[x], chain[y]) <= 6, "{g:?}");
                }
            }
        }
        // Without the split, one group of all five.
        let all: Vec<(usize, usize)> = (0..4).map(|i| (i, i + 1)).collect();
        assert_eq!(cluster(5, &all, |_, _| false), vec![vec![0, 1, 2, 3, 4]]);
    }
}
