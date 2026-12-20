//! Find similar pictures with an AI model too (feature `ai`): each picture's vector from DINOv2
//! small or base (`dino`, `super::Model`), and the pairs whose vectors point nearly the same way. It finds what the
//! hashes can't: a crop, a mirrored copy, a picture with its colours changed or text stamped on
//! it (`docs/similar-pictures-plan.md`, stage 2).
//!
//! The model is downloaded when the user asks for it, from Hugging Face at a fixed revision,
//! and checked against its SHA-256 each time it's loaded.

use super::dino::{self, Dino, SIDE};
use super::{Look, Model};
use crate::preview::thumbs;
use candle_core::{Device, Tensor};
use image::DynamicImage;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// Where each model is downloaded from, `facebook/dinov2-*` (Apache-2.0) at the revision checked,
/// and its SHA-256.
fn source(m: Model) -> (&'static str, &'static str) {
    match m {
        Model::Small => (
            "https://huggingface.co/facebook/dinov2-small/resolve/ed25f3a31f01632728cabb09d1542f84ab7b0056/model.safetensors",
            "ae1e99fcefd534ed978cdeb8326f08030c96e28b7a81ffcbc98a857c84d14be1",
        ),
        Model::Base => (
            "https://huggingface.co/facebook/dinov2-base/resolve/f9e44c814b77203eaa57a6bdbbd535f21ede1415/model.safetensors",
            "d73036b56966966d07975d696bde331762f37297e2f095de8cea0040c3aa0841",
        ),
    }
}
/// Pictures given to the model at once.
pub const BATCH: usize = 16;
/// The short side a picture is shrunk to before its middle SIDE×SIDE is taken, as the model's
/// own preprocessing does.
const SHORT: u32 = 256;
/// Pictures compared at once when looking for pairs: a TILE×TILE block of likenesses.
const TILE: usize = 2048;

/// Where a downloaded model is kept: with the app's data, not its cache, so a cache cleanup
/// doesn't cost another download. `FERRY_AI_MODEL` names another file (tests and examples),
/// which is the model its size says (`Model::of_file`).
pub fn model_file(m: Model) -> PathBuf {
    if let Some(f) = std::env::var_os("FERRY_AI_MODEL") {
        return f.into();
    }
    dirs::data_local_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("ferry-files")
        .join("models")
        .join(format!("dinov2-{}.safetensors", m.key()))
}

/// Whether the model has been downloaded (it's checked when loaded).
pub fn have_model(m: Model) -> bool {
    model_file(m).metadata().is_ok_and(|f| f.len() == m.bytes())
}

/// Deletes the downloaded model.
pub fn remove_model(m: Model) -> std::io::Result<()> {
    match std::fs::remove_file(model_file(m)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Downloads the model, telling `progress` the bytes so far and in all. It's written beside its
/// place and moved there only once its SHA-256 is the one expected.
pub fn download(
    m: Model,
    stop: &AtomicBool,
    progress: impl Fn(u64, u64),
) -> Result<PathBuf, String> {
    let to = model_file(m);
    let (url, sha) = source(m);
    download_to(&to, url, sha, m.bytes(), stop, progress)?;
    Ok(to)
}

fn download_to(
    to: &Path,
    url: &str,
    sha: &str,
    bytes: u64,
    stop: &AtomicBool,
    progress: impl Fn(u64, u64),
) -> Result<(), String> {
    let failed = |e: &dyn std::fmt::Display| {
        format!("Couldn't download the AI model: {e}. Check the connection and try again.")
    };
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir).map_err(|e| failed(&e))?;
    }
    let part = to.with_extension("part");
    let res = ureq::get(url).call().map_err(|e| failed(&e))?;
    let total = res
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok()?.parse().ok())
        .unwrap_or(bytes);
    let mut body = res.into_body().into_reader();
    let mut file = std::fs::File::create(&part).map_err(|e| failed(&e))?;
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; 256 << 10];
    let mut got = 0u64;
    let result = loop {
        if stop.load(Ordering::Relaxed) {
            break Err("Stopped the download.".to_string());
        }
        match body.read(&mut buf) {
            Ok(0) => break Ok(()),
            Ok(n) => {
                hash.update(&buf[..n]);
                if let Err(e) = file.write_all(&buf[..n]) {
                    break Err(failed(&e));
                }
                got += n as u64;
                progress(got, total.max(got));
            }
            Err(e) => break Err(failed(&e)),
        }
    };
    drop(file);
    let result = result.and_then(|()| {
        if hex::encode(hash.finalize()) == sha {
            std::fs::rename(&part, to).map_err(|e| failed(&e))
        } else {
            Err(
                "The AI model downloaded isn't the one expected, so it was deleted. Try again later."
                    .into(),
            )
        }
    });
    if result.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    result
}

/// The model file's bytes, if they're the ones expected. A file that isn't is deleted, as it
/// would only be found wrong again.
fn verified(file: &Path, sha: &str) -> Result<Vec<u8>, String> {
    let bytes = std::fs::read(file).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => {
            "The AI model isn't downloaded. Download it in Settings > Media.".to_string()
        }
        _ => format!("Couldn't read the AI model: {e}."),
    })?;
    if hex::encode(Sha256::digest(&bytes)) != sha {
        let _ = std::fs::remove_file(file);
        return Err(
            "The AI model's file was damaged, so it was deleted. Download it again in Settings > Media."
                .into(),
        );
    }
    Ok(bytes)
}

/// The model, loaded, on the GPU when there is one.
pub struct Embedder {
    model: Dino,
    device: Device,
    /// The numbers in its vectors.
    pub dim: usize,
}

impl Embedder {
    pub fn load(m: Model) -> Result<Self, String> {
        Self::load_from(&model_file(m), m)
    }

    pub fn load_from(file: &Path, m: Model) -> Result<Self, String> {
        let bytes = verified(file, source(m).1)?;
        let device = dino::device();
        let model = Dino::load(bytes, SIDE, &device)
            .map_err(|e| format!("Couldn't load the AI model: {e}."))?;
        if model.dim != m.dim() {
            return Err(format!("The AI model's file isn't {}'s.", m.name()));
        }
        Ok(Self {
            dim: model.dim,
            model,
            device,
        })
    }

    /// Whether it runs on the GPU.
    pub fn on_gpu(&self) -> bool {
        !self.device.is_cpu()
    }

    /// The vectors of pictures made with `input`, each of length 1.
    pub fn embed(&self, inputs: &[Vec<f32>]) -> Result<Vec<Vec<f32>>, String> {
        if inputs.is_empty() {
            return Ok(Vec::new());
        }
        let run = || -> candle_core::Result<Vec<Vec<f32>>> {
            let xs =
                Tensor::from_vec(inputs.concat(), (inputs.len(), 3, SIDE, SIDE), &self.device)?;
            self.model.embed(&xs)?.to_vec2::<f32>()
        };
        let out = run().map_err(|e| format!("The AI model failed: {e}."))?;
        Ok(out.into_iter().map(unit).collect())
    }

    /// The patch vectors of pictures made with `whole`: GRID² of `dim` numbers each, row by row,
    /// each of length 1.
    pub fn patches(&self, inputs: &[Vec<f32>]) -> Result<Vec<Vec<f32>>, String> {
        if inputs.is_empty() {
            return Ok(Vec::new());
        }
        let run = || -> candle_core::Result<Vec<Vec<f32>>> {
            let xs =
                Tensor::from_vec(inputs.concat(), (inputs.len(), 3, SIDE, SIDE), &self.device)?;
            let t = self.model.patch_vectors(&xs)?;
            let t = t.broadcast_div(&t.sqr()?.sum_keepdim(2)?.sqrt()?.clamp(1e-6, f32::MAX)?)?;
            t.flatten_from(1)?.to_vec2::<f32>()
        };
        run().map_err(|e| format!("The AI model failed: {e}."))
    }

    /// `pairs`, on the model's device.
    pub fn pairs(&self, vectors: &[f32], min: f32) -> Result<Vec<Look>, String> {
        pairs(&self.device, vectors, self.dim, min)
            .map_err(|e| format!("Comparing pictures failed: {e}."))
    }
}

fn unit(mut v: Vec<f32>) -> Vec<f32> {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if n > 0.0 {
        v.iter_mut().for_each(|x| *x /= n);
    }
    v
}

/// A picture as the model takes it: its short side shrunk (or grown) to SHORT, the middle
/// SIDE×SIDE of that, on white where it's transparent, normalised (`dino::pixels`).
pub fn input(img: &DynamicImage) -> Vec<f32> {
    let (w, h) = (img.width().max(1), img.height().max(1));
    let s = SHORT as f64 / w.min(h) as f64;
    let side = SIDE as u32;
    let (nw, nh) = (
        ((w as f64 * s).round() as u32).max(side),
        ((h as f64 * s).round() as u32).max(side),
    );
    let rgb = on_white(&thumbs::resized(img, nw, nh));
    let crop = image::imageops::crop_imm(&rgb, (nw - side) / 2, (nh - side) / 2, side, side);
    dino::pixels(crop.to_image().as_raw(), SIDE)
}

/// Patches across and down in `whole`'s input.
pub const GRID: usize = SIDE / dino::PATCH;

/// Where patch `k` of `Embedder::patches` is, as fractions of its picture's width and height.
pub fn point(k: usize) -> [f32; 2] {
    let g = GRID as f32;
    [((k % GRID) as f32 + 0.5) / g, ((k / GRID) as f32 + 0.5) / g]
}

/// The whole picture as the model takes it for its patches: stretched to SIDE×SIDE, so every
/// part of it has patches, on white where it's transparent.
pub fn whole(img: &DynamicImage) -> Vec<f32> {
    let side = SIDE as u32;
    let small = thumbs::resized(img, side, side);
    let small = if small.width() != side || small.height() != side {
        small.resize_exact(side, side, image::imageops::FilterType::Triangle)
    } else {
        small
    };
    dino::pixels(on_white(&small).as_raw(), SIDE)
}

fn on_white(img: &DynamicImage) -> image::RgbImage {
    if !img.color().has_alpha() {
        return img.to_rgb8();
    }
    let mut rgb = image::RgbImage::new(img.width(), img.height());
    for (o, p) in rgb.pixels_mut().zip(img.to_rgba8().pixels()) {
        let a = p[3] as u32;
        o.0 = [0, 1, 2].map(|c| ((p[c] as u32 * a + 255 * (255 - a)) / 255) as u8);
    }
    rgb
}

/// A vector as the cache keeps it: half floats, little-endian (two bytes a number).
pub fn pack(v: &[f32]) -> Vec<u8> {
    v.iter()
        .flat_map(|&x| half::f16::from_f32(x).to_le_bytes())
        .collect()
}

/// A vector `pack` made of `dim` numbers; None for one of another model.
pub fn unpack(b: &[u8], dim: usize) -> Option<Vec<f32>> {
    let (halves, []) = b.as_chunks::<2>() else {
        return None;
    };
    (halves.len() == dim).then(|| {
        halves
            .iter()
            .map(|h| half::f16::from_le_bytes(*h).to_f32())
            .collect()
    })
}

/// Every pair of `vectors` (`dim` numbers each, of length 1, one after another) whose likeness
/// (cosine) is `min` or more, the lower index first. A TILE×TILE block of likenesses is made at
/// a time, and only the blocks on or above the diagonal.
pub fn pairs(
    device: &Device,
    vectors: &[f32],
    dim: usize,
    min: f32,
) -> candle_core::Result<Vec<Look>> {
    pairs_in(device, vectors, dim, min, TILE)
}

/// `pairs`, `tile` pictures at a time. A block's likenesses stay where they're made (on the GPU):
/// only each row's best comes back, and then the rows with a pair in them. Pairs are few, so most
/// blocks send back `tile` numbers, not `tile`²; 2,000,000 pictures sent back 7.6 TB before.
fn pairs_in(
    device: &Device,
    vectors: &[f32],
    dim: usize,
    min: f32,
    tile: usize,
) -> candle_core::Result<Vec<Look>> {
    let n = vectors.len() / dim;
    let mut out = Vec::new();
    if n < 2 {
        return Ok(out);
    }
    let all = Tensor::from_slice(&vectors[..n * dim], (n, dim), device)?;
    // 1 above the diagonal, 0 on and below it: a block on the diagonal times this keeps only
    // pairs of two pictures, each once, so each picture's likeness to itself doesn't bring every
    // row back. Only when `min` is above 0, or a 0 would pass for a pair.
    let side = tile.min(n);
    let upper = (min > 0.0)
        .then(|| {
            let m: Vec<f32> = (0..side * side)
                .map(|k| f32::from(k % side > k / side))
                .collect();
            Tensor::from_vec(m, (side, side), device)
        })
        .transpose()?;
    for i0 in (0..n).step_by(tile) {
        let rows = tile.min(n - i0);
        let a = all.narrow(0, i0, rows)?;
        for j0 in (i0..n).step_by(tile) {
            let cols = tile.min(n - j0);
            let b = all.narrow(0, j0, cols)?.t()?.contiguous()?;
            let mut s = a.matmul(&b)?;
            if let (true, Some(u)) = (i0 == j0, &upper) {
                s = s.mul(&u.narrow(0, 0, rows)?.narrow(1, 0, cols)?)?;
            }
            let best: Vec<f32> = s.max(1)?.to_vec1()?;
            let hit: Vec<u32> = (0..rows as u32)
                .filter(|&r| best[r as usize] >= min)
                .collect();
            if hit.is_empty() {
                continue;
            }
            let picked = if hit.len() == rows {
                s
            } else {
                s.index_select(&Tensor::from_slice(&hit, hit.len(), device)?, 0)?
            };
            let v: Vec<f32> = picked.flatten_all()?.to_vec1()?;
            for (k, &r) in hit.iter().enumerate() {
                let i = i0 + r as usize;
                for (c, &l) in v[k * cols..(k + 1) * cols].iter().enumerate() {
                    let j = j0 + c;
                    if l >= min && j > i {
                        out.push((i as u32, j as u32, l));
                    }
                }
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIM: usize = 384;

    fn vectors(n: usize, seed: u64) -> Vec<f32> {
        let mut x = seed;
        let mut next = move || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x % 2000) as f32 / 1000.0 - 1.0
        };
        let mut out = Vec::new();
        for i in 0..n {
            // Some near copies of the one before, so there are pairs to find.
            let v: Vec<f32> = if i % 3 == 1 {
                out[(i - 1) * DIM..i * DIM]
                    .iter()
                    .map(|&a: &f32| a + next() * 0.02)
                    .collect()
            } else {
                (0..DIM).map(|_| next()).collect()
            };
            out.extend(unit(v));
        }
        out
    }

    /// The pairs of `v` at `min` or more, comparing each two.
    fn one_by_one(v: &[f32], min: f32) -> Vec<(u32, u32)> {
        let n = v.len() / DIM;
        let dot =
            |i: usize, j: usize| -> f32 { (0..DIM).map(|k| v[i * DIM + k] * v[j * DIM + k]).sum() };
        let mut want = Vec::new();
        for i in 0..n {
            for j in i + 1..n {
                if dot(i, j) >= min {
                    want.push((i as u32, j as u32));
                }
            }
        }
        want
    }

    fn found(device: &Device, v: &[f32], min: f32, tile: usize) -> Vec<(u32, u32)> {
        let mut got: Vec<(u32, u32)> = pairs_in(device, v, DIM, min, tile)
            .unwrap()
            .into_iter()
            .map(|(i, j, _)| (i, j))
            .collect();
        got.sort_unstable();
        got
    }

    #[test]
    fn pairs_in_blocks_are_those_found_one_by_one() {
        let n = TILE + 300;
        let v = vectors(n, 7);
        let want = one_by_one(&v, 0.9);
        assert_eq!(found(&Device::Cpu, &v, 0.9, TILE), want);
        assert!(want.len() >= n / 3 - 1, "{}", want.len());
    }

    /// Small blocks, so pairs fall in blocks on the diagonal, off it, in only some rows, in every
    /// row and in none; and with a `min` of 0 or less, where the diagonal isn't masked.
    #[test]
    fn small_blocks_find_the_same_pairs() {
        let n = 200;
        let mut v = vectors(n, 11);
        // A copy of picture 3 at the end, so a pair crosses blocks far off the diagonal.
        let three = v[3 * DIM..4 * DIM].to_vec();
        v.extend(three);
        for min in [0.9, 0.0, -1.0] {
            let want = one_by_one(&v, min);
            assert!(want.contains(&(3, n as u32)));
            for tile in [1, 7, 64, n + 1, 4 * n] {
                assert_eq!(found(&Device::Cpu, &v, min, tile), want, "{min} {tile}");
            }
        }
    }

    /// The same on the Mac's GPU, when there is one.
    #[cfg(target_os = "macos")]
    #[test]
    fn pairs_on_the_gpu_are_those_on_the_cpu() {
        let Ok(gpu) = Device::new_metal(0) else {
            return;
        };
        let v = vectors(TILE + 300, 5);
        for min in [0.9, 0.0] {
            assert_eq!(
                found(&gpu, &v, min, 512),
                found(&Device::Cpu, &v, min, 512),
                "{min}"
            );
        }
    }

    #[test]
    fn vectors_keep_their_likeness_in_half_floats() {
        let v = vectors(2, 3);
        let (a, b) = (&v[..DIM], &v[DIM..]);
        let (a2, b2) = (
            unpack(&pack(a), DIM).unwrap(),
            unpack(&pack(b), DIM).unwrap(),
        );
        let dot = |x: &[f32], y: &[f32]| x.iter().zip(y).map(|(p, q)| p * q).sum::<f32>();
        assert_eq!(pack(a).len(), 768);
        assert!((dot(a, b) - dot(&a2, &b2)).abs() < 1e-3);
        assert!((dot(a, a) - dot(&a2, &a2)).abs() < 1e-3);
        assert_eq!(unpack(&[0u8; 10], DIM), None);
        // Another model's.
        assert_eq!(unpack(&pack(a), 768), None);
    }

    #[test]
    fn a_picture_becomes_its_middle_square_normalised() {
        // 600×300, left third red, the rest blue: shrunk to 512×256, the middle 224 is all
        // blue but for the red left of x = 171 - 144 = 27 or so.
        let img = image::RgbImage::from_fn(600, 300, |x, _| {
            image::Rgb(if x < 200 { [255, 0, 0] } else { [0, 0, 255] })
        });
        let px = input(&DynamicImage::ImageRgb8(img));
        assert_eq!(px.len(), 3 * SIDE * SIDE);
        let red = |x: usize, y: usize| px[y * SIDE + x];
        let blue = |x: usize, y: usize| px[2 * SIDE * SIDE + y * SIDE + x];
        assert!(red(5, 100) > 2.0 && blue(5, 100) < -1.5);
        assert!(red(200, 100) < -1.5 && blue(200, 100) > 2.0);
        // Transparent is white.
        let clear = image::RgbaImage::from_pixel(300, 300, image::Rgba([0, 0, 0, 0]));
        let px = input(&DynamicImage::ImageRgba8(clear));
        assert!(px.iter().all(|&v| v > 1.5), "{:?}", &px[..3]);
    }

    #[test]
    fn a_damaged_model_is_deleted_not_used() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("m.safetensors");
        std::fs::write(&f, b"not the model").unwrap();
        let sha = source(Model::Small).1;
        let e = verified(&f, sha).unwrap_err();
        assert!(e.contains("damaged"), "{e}");
        assert!(!f.exists());
        let e = verified(&f, sha).unwrap_err();
        assert!(e.contains("isn't downloaded"), "{e}");
        std::fs::write(&f, b"x").unwrap();
        let x = hex::encode(Sha256::digest(b"x"));
        assert_eq!(verified(&f, &x).unwrap(), b"x");
    }
}
