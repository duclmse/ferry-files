//! Similar pictures, the maths of it: the pairs of perceptual hashes within a distance of each
//! other (`Near`), and the groups those pairs make. The hashes themselves are made by
//! `fs_protocol::pictures`, which fsd uses too, so a hash fsd makes is the one Ferry makes.

pub mod align;
pub mod changes;

/// How many bits two `detail` hashes differ in.
pub fn detail_distance(a: &[u64; 4], b: &[u64; 4]) -> u32 {
    a.iter().zip(b).map(|(x, y)| (x ^ y).count_ones()).sum()
}

/// How many bits two hashes differ in.
pub fn distance(a: u64, b: u64) -> u32 {
    (a ^ b).count_ones()
}

/// Hashes filed so that those within `t` bits of one are found without comparing it to every
/// other (a multi-index). The 64 bits are cut into `m` blocks: two hashes within `t` bits have a
/// block within `t / m` bits of each other, for were every block further apart they'd differ in
/// at least `m × (t / m + 1)`, more than `t`. Each block's values are filed in a table, so a hash
/// looks only at those near it in some block. A BK-tree did this before, but with 64-bit hashes
/// most pairs are about 32 bits apart, so its searches went into most of it: 52,500 pictures took
/// 3 s to group, 210,000 a minute.
pub struct Near {
    hashes: Vec<u64>,
    t: u32,
    /// How far apart in one block two hashes within `t` may be, at most.
    r: u32,
    blocks: Vec<Block>,
}

/// One block of bits and the hashes by its value: those with value `v` are
/// `ids[start[v]..start[v + 1]]`.
struct Block {
    shift: u32,
    bits: u32,
    start: Vec<u32>,
    ids: Vec<u32>,
}

impl Block {
    fn of(&self, h: u64) -> usize {
        ((h >> self.shift) & ((1u64 << self.bits) - 1)) as usize
    }
}

impl Near {
    pub fn new(hashes: &[u64], t: u32) -> Self {
        Self::in_blocks(hashes, t, blocks_for(hashes.len(), t))
    }

    /// `new` with `m` blocks.
    fn in_blocks(hashes: &[u64], t: u32, m: u32) -> Self {
        let mut blocks = Vec::with_capacity(m as usize);
        let mut shift = 0;
        for k in 0..m {
            // The bits shared out as evenly as they go: 64 / m, the first ones a bit more.
            let bits = 64 / m + u32::from(k < 64 % m);
            let mut b = Block {
                shift,
                bits,
                start: vec![0; (1 << bits) + 1],
                ids: vec![0; hashes.len()],
            };
            for &h in hashes {
                let v = b.of(h);
                b.start[v + 1] += 1;
            }
            for v in 1..b.start.len() {
                b.start[v] += b.start[v - 1];
            }
            let mut at = b.start.clone();
            for (i, &h) in hashes.iter().enumerate() {
                let v = b.of(h);
                b.ids[at[v] as usize] = i as u32;
                at[v] += 1;
            }
            blocks.push(b);
            shift += bits;
        }
        Near {
            hashes: hashes.to_vec(),
            t,
            r: t / m,
            blocks,
        }
    }

    /// Gives `found` the index and distance of each hash within `t` bits of `hash`, once each.
    pub fn each(&self, hash: u64, mut found: impl FnMut(usize, u32)) {
        for (k, b) in self.blocks.iter().enumerate() {
            within(b.of(hash) as u32, b.bits, self.r, &mut |v| {
                let v = v as usize;
                for &j in &b.ids[b.start[v] as usize..b.start[v + 1] as usize] {
                    let x = hash ^ self.hashes[j as usize];
                    // Found already in an earlier block it's near in.
                    if self.blocks[..k]
                        .iter()
                        .any(|e| (e.of(x) as u64).count_ones() <= self.r)
                    {
                        continue;
                    }
                    let d = x.count_ones();
                    if d <= self.t {
                        found(j as usize, d);
                    }
                }
            });
        }
    }

    /// The indexes of the hashes within `t` bits of `hash`, with their distances, by index.
    pub fn near(&self, hash: u64) -> Vec<(usize, u32)> {
        let mut out = Vec::new();
        self.each(hash, |j, d| out.push((j, d)));
        out.sort_unstable();
        out
    }
}

/// How many blocks `Near` cuts `n` hashes into for `t`: the least work, as estimated for hashes
/// spread evenly. Fewer, wider blocks are rarer to share but take more values to try within
/// reach, and a bigger table to fill: worth it for many hashes (2,000,000 pictures share a
/// 16-bit block value thirty at a time, 21 bits' about once). 22 bits at most keeps a table at
/// 16 MB. Trying a value costs about six comparisons (`LOOKUP`), as measured.
fn blocks_for(n: usize, t: u32) -> u32 {
    // Measured with drive_bench on random hashes: it picks the fastest of 3, 4 and 5 blocks at
    // 210,000 and 2,000,000 hashes for closeness 2 to 12, but 4 for 12 at 2,000,000 (3 is 40%
    // faster there, and both take minutes).
    const LOOKUP: f64 = 6.0;
    let n = n.max(1) as f64;
    let cost = |m: u32| {
        let bits = 64 / m;
        let values = (1u64 << bits) as f64;
        let tried: f64 = (0..=(t / m).min(bits)).map(|k| choose(bits, k)).sum();
        n * m as f64 * tried * (LOOKUP + n / values) + m as f64 * values
    };
    (3..=16)
        .min_by(|&a, &b| cost(a).total_cmp(&cost(b)))
        .unwrap_or(4)
}

fn choose(n: u32, k: u32) -> f64 {
    (0..k).fold(1.0, |c, i| c * (n - i) as f64 / (i + 1) as f64)
}

/// Gives `f` every value of `bits` bits within `r` bits of `v`, each once.
fn within(v: u32, bits: u32, r: u32, f: &mut impl FnMut(u32)) {
    fn go(v: u32, from: u32, bits: u32, left: u32, f: &mut impl FnMut(u32)) {
        f(v);
        if left == 0 {
            return;
        }
        for p in from..bits {
            go(v ^ 1 << p, p + 1, bits, left - 1, f);
        }
    }
    go(v, 0, bits, r, f)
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
    let near = Near::new(hashes, t);
    let mut pairs = Vec::new();
    for (i, &h) in hashes.iter().enumerate() {
        near.each(h, |j, _| {
            if j > i && alike(i, j) {
                pairs.push((i, j));
            }
        });
    }
    pairs.sort_unstable();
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
    fn the_index_finds_what_comparing_every_hash_finds() {
        let mut seed = 0x9e37_79b9_7f4a_7c15;
        // Random hashes, and near copies of some, so there's something within reach.
        let mut hashes: Vec<u64> = (0..8_000).map(|_| random(&mut seed)).collect();
        for i in 0..2_000 {
            let base = hashes[i * 3];
            let flips = (0..(i % 9)).fold(0u64, |m, _| m | 1 << (random(&mut seed) % 64));
            hashes.push(base ^ flips);
        }
        // As chosen, and the widest and narrowest blocks it may choose.
        let chosen = |t| blocks_for(hashes.len(), t);
        for (t, m) in [0, 2, 4, 8, 12, 20]
            .into_iter()
            .flat_map(|t| [(t, chosen(t)), (t, 3), (t, 16)])
        {
            let near = Near::in_blocks(&hashes, t, m);
            for &probe in hashes.iter().step_by(97) {
                let got = near.near(probe);
                let want: Vec<_> = hashes
                    .iter()
                    .enumerate()
                    .map(|(i, &h)| (i, distance(h, probe)))
                    .filter(|&(_, d)| d <= t)
                    .collect();
                assert_eq!(got, want, "t {t}, {m} blocks");
            }
        }
    }

    #[test]
    fn many_hashes_take_wider_blocks() {
        // Few: narrow blocks, small tables. Two million at closeness 4: three blocks of 21 or
        // 22 bits, so a block's value is shared by about one hash, not thirty.
        assert!(blocks_for(1_000, 4) >= 4);
        assert_eq!(blocks_for(210_000, 4), 5);
        assert_eq!(blocks_for(2_000_000, 4), 3);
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
