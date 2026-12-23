//! Whether two pictures the AI model sees alike are one photo (stage 3 of
//! `docs/similar-pictures-plan.md`): their patches are matched and lined up
//! (`ferry_logic::similar::align`), and the part both show is compared, pixel for pixel, on its
//! edges and texture. A crop, a mirror, a smaller copy or a colour change of one photo passes;
//! two photos of one thing a moment apart, or two renders of one product, line up too but
//! differ there.

use super::ai;
use super::{Model, Picture, picture};
use crate::device::Device;
use ferry_logic::similar::align::{self, Fit, Look, Plane};
use image::DynamicImage;
use rayon::prelude::*;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Two patches count as a match at this likeness or more.
const MATCH: f32 = 0.5;
/// How far a match may be from where the fit puts it, as a fraction of the picture: one patch.
const TOL: f32 = 1.0 / ai::GRID as f32;
/// Fewest matches agreeing with a fit.
const MIN_INLIERS: usize = 12;
/// How many of the fits the matches agree with most are tried: the model's patches lean towards
/// "no change", so the right fit isn't always the first (`align::fits`).
const FITS: usize = 4;
/// Smallest part of either picture the other may show.
const MIN_AREA: f32 = 0.1;
/// The share of each side left out of the parts compared: a fit is only as good as a patch, so
/// its part of one picture may reach past what the other shows.
const INSET: f32 = 0.08;
/// How the parts are first lined up, on their shapes, then lined up finer and compared, on
/// their edges and texture (the gray less its blur). Texture is what tells two renders of one
/// product, or two shots a moment apart, from one photo.
const COARSE: Look = Look { side: 32, high: 0 };
const FINE: Look = Look { side: 64, high: 2 };
/// The likeness (`Check::like`) of one photo. Measured (`examples/similar_pair.rs`): crops to
/// 60% of the picture, mirrors, colour and brightness changes and smaller JPEG copies came to
/// 0.994 or more; a table in wood and in metal, rendered alike, to 0.89; one app's screenshot
/// in two languages to 0.94–0.97. A crop to 40%, or a caption stamped across it, came to
/// 0.4–0.94: not one photo by this.
pub const SAME: f32 = 0.98;
/// The long side of the gray copy parts are compared on.
const PLANE: u32 = 512;
/// The short side pictures are read at for the check.
pub const SHORT: u16 = 640;
/// Pictures read and given to the model at a time.
const LOAD: usize = 32;

/// A picture as the check needs it.
pub struct Shot {
    /// Its size as read.
    w: u32,
    h: u32,
    /// Its gray, PLANE on the long side.
    gray: (usize, usize, Vec<f32>),
    /// Its patches' vectors (`ai::Embedder::patches` of `ai::whole`).
    patches: Vec<f32>,
}

impl Shot {
    pub fn new(img: &DynamicImage, patches: Vec<f32>) -> Shot {
        let g = img
            .resize(PLANE, PLANE, image::imageops::FilterType::Triangle)
            .to_luma32f();
        Shot {
            w: img.width(),
            h: img.height(),
            gray: (g.width() as usize, g.height() as usize, g.into_raw()),
            patches,
        }
    }

    fn plane(&self) -> Plane<'_> {
        Plane {
            w: self.gray.0,
            h: self.gray.1,
            px: &self.gray.2,
        }
    }
}

/// What the check found.
#[derive(Clone, Copy, Debug)]
pub struct Check {
    /// How the first picture maps to the second, for the best `like`.
    pub fit: Option<Fit>,
    /// The patches matched.
    pub matches: usize,
    /// How alike the part both show is, lined up (`align::register`): 1 the same, -1 when no
    /// fit left enough of both.
    pub like: f32,
}

impl Check {
    pub fn same(&self) -> bool {
        self.like >= SAME
    }
}

/// Checks `a` against `b`.
pub fn check(a: &Shot, b: &Shot) -> Check {
    let dim = a.patches.len() / (ai::GRID * ai::GRID);
    let pairs = align::mutual_matches(&a.patches, &b.patches, dim, MATCH);
    let points: Vec<_> = pairs
        .iter()
        .map(|&(i, j)| (ai::point(i), ai::point(j)))
        .collect();
    let mut out = Check {
        fit: None,
        matches: points.len(),
        like: -1.0,
    };
    for fit in align::fits(&points, TOL, FITS) {
        if fit.inliers < MIN_INLIERS {
            break;
        }
        if let Some(like) = compare(a, b, &fit) {
            if like > out.like {
                (out.fit, out.like) = (Some(fit), like);
            }
        }
    }
    out
}

/// How alike what `fit` says both show is, lined up on its pixels; None when the fit changes
/// the pictures' shape or leaves too little of either.
fn compare(a: &Shot, b: &Shot, fit: &Fit) -> Option<f32> {
    // Both keep their shape: the stretch across and down, in pixels, nearly the same.
    let (px, py) = (
        fit.sx.abs() * b.w as f32 / a.w as f32,
        fit.sy * b.h as f32 / a.h as f32,
    );
    if fit.sy <= 0.0 || !(0.9..=1.1).contains(&(px / py)) {
        return None;
    }
    let (ra, rb) = fit.overlap()?;
    let area = |r: [f32; 4]| ((r[2] - r[0]) * (r[3] - r[1])).abs();
    if area(ra) < MIN_AREA || area(rb) < MIN_AREA {
        return None;
    }
    let inset = |r: [f32; 4]| {
        let (dx, dy) = ((r[2] - r[0]) * INSET, (r[3] - r[1]) * INSET);
        [r[0] + dx, r[1] + dy, r[2] - dx, r[3] - dy]
    };
    let (ra, rb) = (inset(ra), inset(rb));
    let (pa, pb) = (a.plane(), b.plane());
    // The fit's stretch leans towards none too: start from a few.
    let (rb, _) = [0.8, 0.9, 1.0, 1.12, 1.25]
        .into_iter()
        .filter_map(|k| {
            let (cx, cy) = ((rb[0] + rb[2]) / 2.0, (rb[1] + rb[3]) / 2.0);
            let (w, h) = ((rb[2] - rb[0]) * k / 2.0, (rb[3] - rb[1]) * k / 2.0);
            let r = [cx - w, cy - h, cx + w, cy + h];
            align::register(&pa, ra, &pb, r, COARSE, (0.08, 0.0025))
        })
        .max_by(|x, y| x.1.total_cmp(&y.1))?;
    align::register(&pa, ra, &pb, rb, FINE, (0.01, 0.001)).map(|r| r.1)
}

/// Which of `pairs` (indexes into `pictures`, found under `devs`) are one photo, by `check`,
/// each smaller index first. Each picture is read once, and let go after its last pair. Says
/// how far it is through `emit`; when stopped, returns the pairs found so far and false.
pub fn confirm(
    devs: &[(Arc<Device>, String)],
    pictures: &[Picture],
    pairs: &[(usize, usize)],
    which: Model,
    stop: &AtomicBool,
    emit: impl Fn(String),
) -> Result<(Vec<(usize, usize)>, bool), String> {
    let mut order: Vec<(usize, usize)> = pairs
        .iter()
        .map(|&(a, b)| (a.min(b), a.max(b)))
        .filter(|&(a, b)| a != b && b < pictures.len())
        .collect();
    order.sort_unstable();
    order.dedup();
    if order.is_empty() {
        return Ok((Vec::new(), true));
    }
    emit("Loading the AI model…".into());
    let model = ai::Embedder::load(which)?;
    let mut left: HashMap<usize, usize> = HashMap::new();
    for &(a, b) in &order {
        *left.entry(a).or_default() += 1;
        *left.entry(b).or_default() += 1;
    }
    // None: a picture that couldn't be read.
    let mut shots: HashMap<usize, Option<Shot>> = HashMap::new();
    let mut same = Vec::new();
    let mut k = 0;
    while k < order.len() {
        if stop.load(Ordering::Relaxed) {
            return Ok((same, false));
        }
        emit(format!(
            "Checking for the same photo: {k} of {} pairs…",
            order.len()
        ));
        // The next pairs, up to LOAD pictures not yet read.
        let mut need: Vec<usize> = Vec::new();
        let mut end = k;
        while end < order.len() {
            let (a, b) = order[end];
            let mut new: Vec<usize> = [a, b]
                .into_iter()
                .filter(|i| !shots.contains_key(i) && !need.contains(i))
                .collect();
            new.dedup();
            if need.len() + new.len() > LOAD && end > k {
                break;
            }
            need.extend(new);
            end += 1;
        }
        let read: Vec<Option<DynamicImage>> = need
            .par_iter()
            .map(|&i| {
                let p = &pictures[i];
                picture(&devs.get(p.at)?.0, p, SHORT)
            })
            .collect();
        let inputs: Vec<Vec<f32>> = read.iter().flatten().map(ai::whole).collect();
        let mut vectors = Vec::with_capacity(inputs.len());
        for chunk in inputs.chunks(ai::BATCH) {
            if stop.load(Ordering::Relaxed) {
                return Ok((same, false));
            }
            vectors.extend(model.patches(chunk)?);
        }
        drop(inputs);
        let mut vectors = vectors.into_iter();
        for (&i, img) in need.iter().zip(&read) {
            let shot = img
                .as_ref()
                .and_then(|img| Some(Shot::new(img, vectors.next()?)));
            shots.insert(i, shot);
        }
        drop(read);
        let found: Vec<(usize, usize)> = order[k..end]
            .par_iter()
            .filter(|(a, b)| match (&shots[a], &shots[b]) {
                (Some(x), Some(y)) => check(x, y).same(),
                _ => false,
            })
            .copied()
            .collect();
        same.extend(found);
        for &(a, b) in &order[k..end] {
            for i in [a, b] {
                if let Some(n) = left.get_mut(&i) {
                    *n -= 1;
                    if *n == 0 {
                        shots.remove(&i);
                    }
                }
            }
        }
        k = end;
    }
    Ok((same, true))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIM: usize = 384;

    fn photo(w: u32, h: u32) -> DynamicImage {
        // Shapes and texture enough to line up on: rings, ripples and a gradient.
        let img = image::RgbImage::from_fn(w, h, |x, y| {
            let (fx, fy) = (x as f32 / w as f32, y as f32 / h as f32);
            let r = ((fx - 0.3).hypot(fy - 0.6) * 40.0).sin();
            let s = (fx * 23.0 + fy * 7.0).sin() * (fy * 17.0).cos() * 0.5;
            let v = ((r + s) * 60.0 + 128.0 + fx * 40.0).clamp(0.0, 255.0) as u8;
            image::Rgb([v, (v as u32 * 3 / 4) as u8, 255 - v])
        });
        DynamicImage::ImageRgb8(img)
    }

    /// A `Shot` with made-up patch vectors: each says where in the photo its patch shows, as the
    /// model's say what it shows. `at` maps a place in this picture to one in the photo.
    fn shot(img: &DynamicImage, at: impl Fn([f32; 2]) -> [f32; 2]) -> Shot {
        let mut patches = Vec::with_capacity(ai::GRID * ai::GRID * DIM);
        for k in 0..ai::GRID * ai::GRID {
            let [x, y] = at(ai::point(k));
            // A bump around the place, so near places are alike and far ones aren't.
            let v: Vec<f32> = (0..DIM)
                .map(|d| {
                    let (cx, cy) = ((d % 20) as f32 / 19.0, (d / 20) as f32 / 18.0);
                    (-((x - cx).powi(2) + (y - cy).powi(2)) * 200.0).exp()
                })
                .collect();
            let len = v.iter().map(|e| e * e).sum::<f32>().sqrt().max(1e-6);
            patches.extend(v.into_iter().map(|e| e / len));
        }
        Shot::new(img, patches)
    }

    #[test]
    fn a_mirrored_crop_is_one_photo_and_another_picture_is_not() {
        let whole = photo(800, 600);
        let a = shot(&whole, |p| p);
        // The middle 70%, mirrored, at another size.
        let crop = whole.crop_imm(120, 90, 560, 420).fliph().resize(
            500,
            375,
            image::imageops::FilterType::Triangle,
        );
        let into = |[x, y]: [f32; 2]| [0.15 + 0.7 * (1.0 - x), 0.15 + 0.7 * y];
        let b = shot(&crop, into);
        let c = check(&a, &b);
        assert!(c.same(), "{c:?}");
        assert!(c.fit.is_some_and(|f| f.sx < 0.0), "{c:?}");

        // The same patches over another picture: they line up, the pixels don't.
        let other = DynamicImage::ImageRgb8(image::RgbImage::from_fn(500, 375, |x, y| {
            let v = (((x * 7) ^ (y * 13)) % 256) as u8;
            image::Rgb([v, v / 2, 255 - v])
        }));
        let c = check(&a, &shot(&other, into));
        assert!(c.fit.is_some() && !c.same(), "{c:?}");
    }
}
