//! A picture's perceptual hash (pHash) and a finer one, from its 32×32 gray pixels: pure
//! arithmetic, the same wherever it runs.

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
    for (i, _) in f.iter().enumerate().filter(|&(_, &c)| c - median > 1e-6) {
        out[i / 64] |= 1 << (i % 64);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn distance(a: u64, b: u64) -> u32 {
        (a ^ b).count_ones()
    }

    fn detail_distance(a: &[u64; 4], b: &[u64; 4]) -> u32 {
        a.iter().zip(b).map(|(x, y)| (x ^ y).count_ones()).sum()
    }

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
    }
}
