//! Lining two pictures up by matched points (stage 3 of `docs/similar-pictures-plan.md`): the
//! AI model's patch vectors are matched between the two pictures, and the matches are fitted to
//! one stretch and shift per axis. A crop, a resize or a mirror (a negative stretch across) of
//! one photo fits; two photos of one thing from a moment apart fit too, so what the fit lines up
//! is then compared by its hashes.
//!
//! Points are where a patch's middle is, as a fraction of the picture's width and height.

/// How a point of the first picture maps to the second: `x' = sx·x + tx`, `y' = sy·y + ty`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fit {
    pub sx: f32,
    pub sy: f32,
    pub tx: f32,
    pub ty: f32,
    /// The matches that agree with it, within the tolerance.
    pub inliers: usize,
}

impl Fit {
    pub fn map(&self, [x, y]: [f32; 2]) -> [f32; 2] {
        [self.sx * x + self.tx, self.sy * y + self.ty]
    }

    /// The part of the first picture both show, as `[x0, y0, x1, y1]` fractions of it, and the
    /// same part of the second (with x0 > x1 when it's mirrored). None when they don't overlap.
    pub fn overlap(&self) -> Option<([f32; 4], [f32; 4])> {
        let back = |v: f32, s: f32, t: f32| (v - t) / s;
        let span = |s: f32, t: f32| {
            let (a, b) = (back(0.0, s, t), back(1.0, s, t));
            (a.min(b).max(0.0), a.max(b).min(1.0))
        };
        let (x0, x1) = span(self.sx, self.tx);
        let (y0, y1) = span(self.sy, self.ty);
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        let [bx0, by0] = self.map([x0, y0]);
        let [bx1, by1] = self.map([x1, y1]);
        Some(([x0, y0, x1, y1], [bx0, by0, bx1, by1]))
    }
}

/// The patches of `a` and `b` (`dim` numbers each, of length 1, one after another) that are each
/// other's nearest, with a likeness (cosine) of `min` or more: (index in a, index in b).
pub fn mutual_matches(a: &[f32], b: &[f32], dim: usize, min: f32) -> Vec<(usize, usize)> {
    let (na, nb) = (a.len() / dim, b.len() / dim);
    if na == 0 || nb == 0 {
        return Vec::new();
    }
    let mut best_a = vec![(0usize, f32::MIN); na];
    let mut best_b = vec![(0usize, f32::MIN); nb];
    for (i, va) in a.chunks_exact(dim).enumerate() {
        for (j, vb) in b.chunks_exact(dim).enumerate() {
            let s: f32 = va.iter().zip(vb).map(|(x, y)| x * y).sum();
            if s > best_a[i].1 {
                best_a[i] = (j, s);
            }
            if s > best_b[j].1 {
                best_b[j] = (i, s);
            }
        }
    }
    best_a
        .iter()
        .enumerate()
        .filter(|&(i, &(j, s))| s >= min && best_b[j].0 == i)
        .map(|(i, &(j, _))| (i, j))
        .collect()
}

/// The stretch and shift most of `matches` (a point of the first picture, its match in the
/// second) agree with: the first of `fits`.
pub fn fit(matches: &[([f32; 2], [f32; 2])], tol: f32) -> Option<Fit> {
    fits(matches, tol, 1).into_iter().next()
}

/// Up to `k` stretches and shifts that many of `matches` agree with, within `tol` on each axis,
/// most first, each fitted to those by least squares. Every two matches at least `2·tol` apart on
/// both axes propose one, so it's the same each time (no random samples), at n² proposals for n
/// matches. More than one, as the model's patches remember a little of where they were: a patch
/// of a cropped photo may match the one at its old place rather than the same thing, and those
/// agree with leaving the picture as it is. Leaves out a stretch past 10× either way, fits fewer
/// than 3 agree with, and one that puts the picture's corners within `2·tol` of a better one's.
pub fn fits(matches: &[([f32; 2], [f32; 2])], tol: f32, k: usize) -> Vec<Fit> {
    let ok = |s: f32| (0.1..=10.0).contains(&s.abs());
    let agrees = |f: &Fit, (a, b): &([f32; 2], [f32; 2])| {
        let [x, y] = f.map(*a);
        (x - b[0]).abs() <= tol && (y - b[1]).abs() <= tol
    };
    let agree = |f: &Fit| matches.iter().filter(|m| agrees(f, m)).count();
    let mut all = Vec::new();
    for (i, (a1, b1)) in matches.iter().enumerate() {
        for (a2, b2) in &matches[i + 1..] {
            let (dx, dy) = (a2[0] - a1[0], a2[1] - a1[1]);
            if dx.abs() < 2.0 * tol || dy.abs() < 2.0 * tol {
                continue;
            }
            let (sx, sy) = ((b2[0] - b1[0]) / dx, (b2[1] - b1[1]) / dy);
            if !ok(sx) || !ok(sy) {
                continue;
            }
            let mut f = Fit {
                sx,
                sy,
                tx: b1[0] - sx * a1[0],
                ty: b1[1] - sy * a1[1],
                inliers: 0,
            };
            f.inliers = agree(&f);
            if f.inliers >= 3 {
                all.push(f);
            }
        }
    }
    all.sort_by_key(|f| std::cmp::Reverse(f.inliers));
    let near = |f: &Fit, g: &Fit| {
        [[0.0, 0.0], [1.0, 1.0]].iter().all(|&p| {
            let ([x, y], [u, v]) = (f.map(p), g.map(p));
            (x - u).abs() <= 2.0 * tol && (y - v).abs() <= 2.0 * tol
        })
    };
    let mut out: Vec<Fit> = Vec::new();
    for rough in all {
        if out.len() == k {
            break;
        }
        if out.iter().any(|g| near(&rough, g)) {
            continue;
        }
        let inl: Vec<_> = matches.iter().filter(|m| agrees(&rough, m)).collect();
        let line = |axis: usize| {
            let n = inl.len() as f32;
            let (mut sa, mut sb, mut saa, mut sab) = (0.0, 0.0, 0.0, 0.0);
            for (a, b) in &inl {
                sa += a[axis];
                sb += b[axis];
                saa += a[axis] * a[axis];
                sab += a[axis] * b[axis];
            }
            let d = n * saa - sa * sa;
            (d.abs() > 1e-6).then(|| {
                let s = (n * sab - sa * sb) / d;
                (s, (sb - s * sa) / n)
            })
        };
        let mut f = match (line(0), line(1)) {
            (Some((sx, tx)), Some((sy, ty))) if ok(sx) && ok(sy) => Fit {
                sx,
                sy,
                tx,
                ty,
                inliers: 0,
            },
            _ => rough,
        };
        f.inliers = agree(&f);
        out.push(if f.inliers >= rough.inliers { f } else { rough });
    }
    out
}

/// A gray picture, `w` by `h`, row by row.
pub struct Plane<'a> {
    pub w: usize,
    pub h: usize,
    pub px: &'a [f32],
}

impl Plane<'_> {
    /// The gray at `x`, `y` (fractions of the width and height), between pixels by their mix.
    fn at(&self, x: f32, y: f32) -> f32 {
        let fx = (x * self.w as f32 - 0.5).clamp(0.0, (self.w - 1) as f32);
        let fy = (y * self.h as f32 - 0.5).clamp(0.0, (self.h - 1) as f32);
        let (x0, y0) = (fx as usize, fy as usize);
        let (x1, y1) = ((x0 + 1).min(self.w - 1), (y0 + 1).min(self.h - 1));
        let (dx, dy) = (fx - x0 as f32, fy - y0 as f32);
        let p = |x: usize, y: usize| self.px[y * self.w + x];
        let top = p(x0, y0) * (1.0 - dx) + p(x1, y0) * dx;
        let bottom = p(x0, y1) * (1.0 - dx) + p(x1, y1) * dx;
        top * (1.0 - dy) + bottom * dy
    }

    /// `look.side`² grays across `r` (`[x0, y0, x1, y1]`; x0 > x1 reads it mirrored), less
    /// their blur when `look.high`, less their mean, of length 1; None where it's all one gray.
    fn cut(&self, r: [f32; 4], look: Look) -> Option<Vec<f32>> {
        let side = look.side;
        let n = side as f32;
        // Each point is the mean of SUB² across its cell, so a part many pixels across isn't read
        // as a few of them.
        let sub = SUB as f32;
        let v: Vec<f32> = (0..side * side)
            .map(|k| {
                let (i, j) = ((k % side) as f32, (k / side) as f32);
                let mut t = 0.0;
                for q in 0..SUB * SUB {
                    let (u, w) = (
                        i + ((q % SUB) as f32 + 0.5) / sub,
                        j + ((q / SUB) as f32 + 0.5) / sub,
                    );
                    t += self.at(r[0] + (r[2] - r[0]) * u / n, r[1] + (r[3] - r[1]) * w / n);
                }
                t / (sub * sub)
            })
            .collect();
        unit(if look.high > 0 {
            high(&v, side, look.high)
        } else {
            v
        })
    }
}

const SUB: usize = 3;

/// How `register` and `likeness` compare two parts: as `side`² points each, less the average of
/// the `high` points around each (0: none), which leaves the edges and texture.
#[derive(Clone, Copy, Debug)]
pub struct Look {
    pub side: usize,
    pub high: usize,
}

/// `v` (`side` by `side`) less the mean of the square of `r` around each point.
fn high(v: &[f32], side: usize, r: usize) -> Vec<f32> {
    // Sums of every rectangle from the corner, so each square's sum is four reads.
    let s1 = side + 1;
    let mut sum = vec![0.0f32; s1 * s1];
    for y in 0..side {
        for x in 0..side {
            sum[(y + 1) * s1 + x + 1] =
                v[y * side + x] + sum[y * s1 + x + 1] + sum[(y + 1) * s1 + x] - sum[y * s1 + x];
        }
    }
    (0..side * side)
        .map(|k| {
            let (x, y) = (k % side, k / side);
            let (x0, y0) = (x.saturating_sub(r), y.saturating_sub(r));
            let (x1, y1) = ((x + r + 1).min(side), (y + r + 1).min(side));
            let total =
                sum[y1 * s1 + x1] - sum[y0 * s1 + x1] - sum[y1 * s1 + x0] + sum[y0 * s1 + x0];
            v[k] - total / ((x1 - x0) * (y1 - y0)) as f32
        })
        .collect()
}

/// `v` less its mean, of length 1; None where it's all one value.
fn unit(mut v: Vec<f32>) -> Option<Vec<f32>> {
    let mean = v.iter().sum::<f32>() / v.len().max(1) as f32;
    v.iter_mut().for_each(|x| *x -= mean);
    let len = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    (len > 1e-3).then(|| v.into_iter().map(|x| x / len).collect())
}

/// How alike `ra` of `a` and `rb` of `b` are, compared as `look` says: a correlation, 1 the
/// same, -1 where either is all one gray.
pub fn likeness(a: &Plane, ra: [f32; 4], b: &Plane, rb: [f32; 4], look: Look) -> f32 {
    match (a.cut(ra, look), b.cut(rb, look)) {
        (Some(va), Some(vb)) => va.iter().zip(&vb).map(|(x, y)| x * y).sum(),
        _ => -1.0,
    }
}

/// `rb`, the part of `b` a fit says shows `ra` of `a`, moved and stretched until the two are
/// most alike (`likeness`), in steps of `steps.0` of its size down to `steps.1`. Returns it and
/// that likeness.
pub fn register(
    a: &Plane,
    ra: [f32; 4],
    b: &Plane,
    rb: [f32; 4],
    look: Look,
    steps: (f32, f32),
) -> Option<([f32; 4], f32)> {
    let va = a.cut(ra, look)?;
    let score = |r: [f32; 4]| {
        b.cut(r, look).map_or(-1.0, |vb| {
            va.iter().zip(&vb).map(|(x, y)| x * y).sum::<f32>()
        })
    };
    // The middle, then the width (negative when mirrored) and height.
    let mut p = [
        (rb[0] + rb[2]) / 2.0,
        (rb[1] + rb[3]) / 2.0,
        rb[2] - rb[0],
        rb[3] - rb[1],
    ];
    let rect = |p: [f32; 4]| {
        [
            p[0] - p[2] / 2.0,
            p[1] - p[3] / 2.0,
            p[0] + p[2] / 2.0,
            p[1] + p[3] / 2.0,
        ]
    };
    let mut best = score(rect(p));
    let size = [p[2].abs(), p[3].abs(), p[2], p[3]];
    let mut step = steps.0;
    while step >= steps.1 {
        let mut moved = false;
        for k in 0..4 {
            for sign in [-1.0, 1.0] {
                let mut q = p;
                q[k] += sign * step * size[k];
                let s = score(rect(q));
                if s > best {
                    (best, p, moved) = (s, q, true);
                }
            }
        }
        if !moved {
            step /= 2.0;
        }
    }
    Some((rect(p), best))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid(n: usize) -> Vec<[f32; 2]> {
        (0..n * n)
            .map(|k| {
                [
                    ((k % n) as f32 + 0.5) / n as f32,
                    ((k / n) as f32 + 0.5) / n as f32,
                ]
            })
            .collect()
    }

    #[test]
    fn a_mirrored_crop_is_found_among_wrong_matches() {
        let truth = Fit {
            sx: -1.6,
            sy: 1.5,
            tx: 1.3,
            ty: -0.2,
            inliers: 0,
        };
        let mut m: Vec<_> = grid(16)
            .into_iter()
            .map(|a| (a, truth.map(a)))
            .filter(|(_, b)| b.iter().all(|v| (0.0..=1.0).contains(v)))
            .collect();
        let good = m.len();
        // A third as many again, matched to the wrong places.
        for k in 0..good / 3 {
            let a = [(k * 7 % 16) as f32 / 16.0, (k * 3 % 16) as f32 / 16.0];
            m.push((a, [(k * 5 % 16) as f32 / 16.0, (k * 11 % 16) as f32 / 16.0]));
        }
        let f = fit(&m, 1.0 / 16.0).unwrap();
        assert!(f.inliers >= good, "{} of {good}", f.inliers);
        assert!(
            (f.sx - truth.sx).abs() < 1e-3 && (f.ty - truth.ty).abs() < 1e-3,
            "{f:?}"
        );
        let (a, b) = f.overlap().unwrap();
        // The second picture shows 1/1.6 of the first's width and 1/1.5 of its height.
        assert!(((a[2] - a[0]) - 1.0 / 1.6).abs() < 1e-3, "{a:?}");
        assert!(((a[3] - a[1]) - 1.0 / 1.5).abs() < 1e-3, "{a:?}");
        assert!(b[0] > b[2], "mirrored: {b:?}");
        assert!(
            (b[1] - 0.0).abs() < 1e-3 && (b[3] - 1.0).abs() < 1e-3,
            "{b:?}"
        );
    }

    #[test]
    fn scattered_matches_fit_nothing_much() {
        let m: Vec<_> = (0..60)
            .map(|k| {
                let a = [(k * 7 % 16) as f32 / 16.0, (k * 3 % 16) as f32 / 16.0];
                (a, [(k * 5 % 13) as f32 / 13.0, (k * 11 % 17) as f32 / 17.0])
            })
            .collect();
        assert!(fit(&m, 1.0 / 16.0).is_none_or(|f| f.inliers < 12));
    }

    #[test]
    fn mutual_nearest_only() {
        // a0 and b1 are each other's nearest; a1's nearest is b1 too, but b1 prefers a0.
        let a = [1.0, 0.0, 0.8, 0.6];
        let b = [0.0, 1.0, 1.0, 0.0];
        assert_eq!(mutual_matches(&a, &b, 2, 0.5), vec![(0, 1)]);
        assert!(mutual_matches(&a, &b, 2, 1.1).is_empty());
    }

    #[test]
    fn register_finds_a_crop_the_fit_was_a_little_off_about() {
        let (w, h) = (120, 90);
        let px: Vec<f32> = (0..w * h)
            .map(|k| {
                let (x, y) = ((k % w) as f32, (k / w) as f32);
                (x * 0.21).sin() * (y * 0.13).cos() + (x * y * 0.002).sin()
            })
            .collect();
        let a = Plane { w, h, px: &px };
        // b is a's middle 60%, mirrored.
        let (bw, bh) = (72, 54);
        let bx: Vec<f32> = (0..bw * bh)
            .map(|k| {
                let (x, y) = ((k % bw) as f32 + 0.5, (k / bw) as f32 + 0.5);
                a.at(0.2 + 0.6 * (1.0 - x / bw as f32), 0.2 + 0.6 * y / bh as f32) * 2.0 + 5.0
            })
            .collect();
        let b = Plane {
            w: bw,
            h: bh,
            px: &bx,
        };
        // Where a is in b: x' = -(x - 0.8)/0.6, y' = (y - 0.2)/0.6. Start 5% off.
        let look = Look { side: 32, high: 0 };
        let (r, like) = register(
            &a,
            [0.2, 0.2, 0.8, 0.8],
            &b,
            [0.95, 0.05, 0.02, 1.03],
            look,
            (0.04, 0.0025),
        )
        .unwrap();
        assert!(like > 0.99, "{like}");
        for (got, want) in r.iter().zip([1.0, 0.0, 0.0, 1.0]) {
            assert!((got - want).abs() < 0.02, "{r:?}");
        }
    }
}
