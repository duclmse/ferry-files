//! Similar pictures, the maths of it: a picture's perceptual hash (pHash) from its 32×32 gray
//! pixels, the pairs of hashes within a distance of each other (a BK-tree), and the groups those
//! pairs make. Decoding and shrinking the pictures is ferry-core's (`ferry_core::similar`).

pub mod align;

/// Side of the gray square a hash is made from.
pub const SIDE: usize = 32;

/// The perceptual hash of a picture shrunk to 32×32 gray pixels (row by row): the 8×8 lowest
/// frequencies of its 2-D DCT, each bit 1 when that frequency is above the median of the 63
/// besides the first (DC, the picture's mean brightness, which would only make the median
/// follow the brightness). The DC's own bit is almost always 1, so it carries nothing, but it
/// keeps the hash a plain 64 bits. Brightness and contrast changes, recompression and resizing
/// change few bits; another picture changes about half.
pub fn phash(gray: &[u8; SIDE * SIDE]) -> u64 {
    bits::<8>(gray)[0]
}

/// A finer hash than `phash`: the 16×16 lowest frequencies, 256 bits, the same way. Pictures of
/// one layout (pages of text, an app's screens) have the same few lowest frequencies, so `phash`
/// takes them for copies; the finer ones tell them apart, and a copy resized or recompressed
/// still keeps them, as they're well below the 32×32 copy's limit.
pub fn detail(gray: &[u8; SIDE * SIDE]) -> [u64; 4] {
    let b = bits::<16>(gray);
    [b[0], b[1], b[2], b[3]]
}

/// How many bits two `detail` hashes differ in.
pub fn detail_distance(a: &[u64; 4], b: &[u64; 4]) -> u32 {
    a.iter().zip(b).map(|(x, y)| (x ^ y).count_ones()).sum()
}

/// The K×K lowest frequencies of the picture's 2-D DCT as bits, row by row (frequency v·K + u
/// in bit v·K + u): 1 for those above the median of all but the DC.
fn bits<const K: usize>(gray: &[u8; SIDE * SIDE]) -> Vec<u64> {
    let n = SIDE as f64;
    // cos((2x + 1)·u·π / 2N), with the DCT-II's scale for each u.
    let mut cos = [[0f64; SIDE]; K];
    for (u, row) in cos.iter_mut().enumerate() {
        let a = if u == 0 {
            (1.0 / n).sqrt()
        } else {
            (2.0 / n).sqrt()
        };
        for (x, c) in row.iter_mut().enumerate() {
            *c = a * ((2 * x + 1) as f64 * u as f64 * std::f64::consts::PI / (2.0 * n)).cos();
        }
    }
    // Along the rows, then down the columns: only the K lowest of each.
    let mut rows = [[0f64; K]; SIDE];
    for (y, out) in rows.iter_mut().enumerate() {
        let px = &gray[y * SIDE..(y + 1) * SIDE];
        for (u, o) in out.iter_mut().enumerate() {
            *o = px.iter().zip(&cos[u]).map(|(&p, c)| p as f64 * c).sum();
        }
    }
    let mut f = vec![0f64; K * K];
    for v in 0..K {
        for u in 0..K {
            f[v * K + u] = (0..SIDE).map(|y| rows[y][u] * cos[v][y]).sum();
        }
    }
    let mut ac = f[1..].to_vec();
    ac.sort_by(f64::total_cmp);
    let median = ac[ac.len() / 2];
    let mut out = vec![0u64; (K * K).div_ceil(64)];
    // Above it by more than rounding: a flat picture's frequencies are all 0 give or take
    // that, which would otherwise make its bits up from noise.
    for (i, _) in f.iter().enumerate().filter(|(_, &c)| c - median > 1e-6) {
        out[i / 64] |= 1 << (i % 64);
    }
    out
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

    /// A picture with something in it: a gradient, a bright disc and a dark bar.
    fn picture() -> [u8; SIDE * SIDE] {
        let mut p = [0u8; SIDE * SIDE];
        for y in 0..SIDE {
            for x in 0..SIDE {
                let mut v = 40.0 + 4.0 * x as f64 + 2.0 * y as f64;
                let (dx, dy) = (x as f64 - 20.0, y as f64 - 11.0);
                if dx * dx + dy * dy < 36.0 {
                    v = 235.0;
                }
                if (22..27).contains(&y) && (4..18).contains(&x) {
                    v = 10.0;
                }
                p[y * SIDE + x] = v.min(255.0) as u8;
            }
        }
        p
    }

    fn map(p: &[u8; SIDE * SIDE], f: impl Fn(u8) -> u8) -> [u8; SIDE * SIDE] {
        let mut out = *p;
        out.iter_mut().for_each(|v| *v = f(*v));
        out
    }

    /// A small, fast random number source, the same each run.
    fn random(seed: &mut u64) -> u64 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        *seed
    }

    #[test]
    fn a_flat_picture_and_a_known_one() {
        // Nothing but its brightness: every frequency but the DC is 0, none above the median.
        assert_eq!(phash(&[128; SIDE * SIDE]), 1);
        // The DC is above the median, and 31 of the 63 others are, as the median splits them.
        let h = phash(&picture());
        assert_eq!(h & 1, 1);
        assert_eq!(h.count_ones(), 32);
        assert_eq!(phash(&picture()), h);
    }

    #[test]
    fn brighter_or_darker_changes_few_bits_and_inverted_nearly_all() {
        let p = picture();
        let h = phash(&p);
        let brighter = map(&p, |v| v.saturating_add(20));
        assert!(distance(h, phash(&brighter)) <= 4);
        let contrast = map(&p, |v| (v as f64 * 0.8 + 20.0) as u8);
        assert!(distance(h, phash(&contrast)) <= 4);
        // Every frequency but the DC changes its sign, and so does the median: each bit flips
        // but the DC's and the median's own.
        let inverted = map(&p, |v| 255 - v);
        assert!(
            distance(h, phash(&inverted)) >= 56,
            "{}",
            distance(h, phash(&inverted))
        );
        // A picture with nothing to do with it differs in about half.
        let mut seed = 7;
        let mut noise = [0u8; SIDE * SIDE];
        noise.iter_mut().for_each(|v| *v = random(&mut seed) as u8);
        let d = distance(h, phash(&noise));
        assert!((16..=48).contains(&d), "{d}");
    }

    /// A page of "text": rows of dark words of random lengths on white, the same layout for
    /// every seed but other words.
    fn page(seed: u64) -> [u8; SIDE * SIDE] {
        let mut s = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
        let mut p = [250u8; SIDE * SIDE];
        for y in (3..SIDE - 3).step_by(3) {
            let mut x = 3;
            while x < SIDE - 3 {
                let word = 1 + (random(&mut s) % 5) as usize;
                for i in x..(x + word).min(SIDE - 3) {
                    p[y * SIDE + i] = 60;
                }
                x += word + 1 + (random(&mut s) % 2) as usize;
            }
        }
        p
    }

    #[test]
    fn pages_of_one_layout_differ_in_their_detail() {
        let (a, b) = (page(1), page(2));
        let (pa, pb) = (phash(&a), phash(&b));
        let (da, db) = (detail(&a), detail(&b));
        let near = distance(pa, pb);
        let fine = detail_distance(&da, &db);
        // The finer hash tells them apart by far more than `regroup`'s limit of 4 per bit.
        assert!(fine > 4 * near.max(4), "pHash {near}, detail {fine}");
        // And a copy a little brighter keeps nearly all of its detail.
        let brighter = map(&a, |v| v.saturating_sub(20));
        assert!(detail_distance(&da, &detail(&brighter)) <= 8);
        // A flat picture's detail is its DC bit alone, as its hash is.
        assert_eq!(detail(&[128; SIDE * SIDE]), [1, 0, 0, 0]);
        assert!(groups_where(&[pa, pb], 64, |i, j| detail_distance(
            &[da, db][i],
            &[da, db][j]
        ) <= 16)
        .is_empty());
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
