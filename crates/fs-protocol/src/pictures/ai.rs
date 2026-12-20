//! Find similar pictures' AI model (feature `ai`): a picture made ready for DINOv2 (`input`) and
//! its vector (`Embedder`), for Ferry and fsd alike. A vector fsd makes for a server's picture
//! is kept beside the ones Ferry makes and compared with them, so both come from this code;
//! `Model::how` names the way, and a change here changes it.

use std::path::Path;

use candle_core::{Device, Tensor};
use image::DynamicImage;
use sha2::{Digest, Sha256};

use super::dino::{self, Dino, SIDE};
use super::Model;

/// Pictures given to the model at once.
pub const BATCH: usize = 16;
/// The short side a picture is shrunk to before its middle SIDE×SIDE is taken, as the model's
/// own preprocessing does.
const SHORT: u32 = 256;

/// Why the model couldn't be loaded; each side words it for its own users.
#[derive(Debug)]
pub enum LoadError {
    /// There's no file.
    Missing,
    /// The file isn't the model expected, and was deleted, as it would only be found wrong again.
    Damaged,
    Unreadable(std::io::Error),
    /// candle couldn't make the model of it.
    Failed(String),
    /// A model of another size.
    Other,
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LoadError::Missing => f.write_str("the model's file is missing"),
            LoadError::Damaged => f.write_str("the model's file was damaged, so it was deleted"),
            LoadError::Unreadable(e) => write!(f, "the model's file couldn't be read: {e}"),
            LoadError::Failed(e) => write!(f, "the model couldn't be loaded: {e}"),
            LoadError::Other => f.write_str("the file is another model"),
        }
    }
}

/// Lowercase hex of `bytes`.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The file's bytes, if they're those whose SHA-256 is `sha`. A file that isn't is deleted.
pub fn verified(file: &Path, sha: &str) -> Result<Vec<u8>, LoadError> {
    let bytes = std::fs::read(file).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => LoadError::Missing,
        _ => LoadError::Unreadable(e),
    })?;
    if hex(&Sha256::digest(&bytes)) != sha {
        let _ = std::fs::remove_file(file);
        return Err(LoadError::Damaged);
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
    /// Model `m` from `file`, checked against its SHA-256.
    pub fn load_from(file: &Path, m: Model) -> Result<Self, LoadError> {
        let bytes = verified(file, m.source().1)?;
        let device = dino::device();
        let model =
            Dino::load(bytes, SIDE, &device).map_err(|e| LoadError::Failed(e.to_string()))?;
        if model.dim != m.dim() {
            return Err(LoadError::Other);
        }
        Ok(Self {
            dim: model.dim,
            model,
            device,
        })
    }

    pub fn device(&self) -> &Device {
        &self.device
    }

    /// Whether it runs on the GPU.
    pub fn on_gpu(&self) -> bool {
        !self.device.is_cpu()
    }

    /// The vectors of pictures made with `input`, each of length 1.
    pub fn embed(&self, inputs: &[Vec<f32>]) -> candle_core::Result<Vec<Vec<f32>>> {
        if inputs.is_empty() {
            return Ok(Vec::new());
        }
        let xs = Tensor::from_vec(inputs.concat(), (inputs.len(), 3, SIDE, SIDE), &self.device)?;
        let out = self.model.embed(&xs)?.to_vec2::<f32>()?;
        Ok(out.into_iter().map(unit).collect())
    }

    /// The patch vectors of pictures made with `whole`: GRID² of `dim` numbers each, row by row,
    /// each of length 1.
    pub fn patches(&self, inputs: &[Vec<f32>]) -> candle_core::Result<Vec<Vec<f32>>> {
        if inputs.is_empty() {
            return Ok(Vec::new());
        }
        let xs = Tensor::from_vec(inputs.concat(), (inputs.len(), 3, SIDE, SIDE), &self.device)?;
        let t = self.model.patch_vectors(&xs)?;
        let t = t.broadcast_div(&t.sqr()?.sum_keepdim(2)?.sqrt()?.clamp(1e-6, f32::MAX)?)?;
        t.flatten_from(1)?.to_vec2::<f32>()
    }
}

/// `v` made of length 1.
pub fn unit(mut v: Vec<f32>) -> Vec<f32> {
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
    let rgb = on_white(&super::resized(img, nw, nh));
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
    let small = super::resized(img, side, side);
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

/// A vector as it's kept and sent: half floats, little-endian (two bytes a number).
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

#[cfg(test)]
mod tests {
    use super::*;

    const DIM: usize = 384;

    fn unit_vector(seed: u64) -> Vec<f32> {
        let mut x = seed;
        unit(
            (0..DIM)
                .map(|_| {
                    x ^= x << 13;
                    x ^= x >> 7;
                    x ^= x << 17;
                    (x % 2000) as f32 / 1000.0 - 1.0
                })
                .collect(),
        )
    }

    #[test]
    fn vectors_keep_their_likeness_in_half_floats() {
        let (a, b) = (unit_vector(3), unit_vector(5));
        let (a2, b2) = (
            unpack(&pack(&a), DIM).unwrap(),
            unpack(&pack(&b), DIM).unwrap(),
        );
        let dot = |x: &[f32], y: &[f32]| x.iter().zip(y).map(|(p, q)| p * q).sum::<f32>();
        assert_eq!(pack(&a).len(), 768);
        assert!((dot(&a, &b) - dot(&a2, &b2)).abs() < 1e-3);
        assert!((dot(&a, &a) - dot(&a2, &a2)).abs() < 1e-3);
        assert_eq!(unpack(&[0u8; 10], DIM), None);
        // Another model's.
        assert_eq!(unpack(&pack(&a), 768), None);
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
        let sha = Model::Small.source().1;
        assert!(matches!(verified(&f, sha), Err(LoadError::Damaged)));
        assert!(!f.exists());
        assert!(matches!(verified(&f, sha), Err(LoadError::Missing)));
        std::fs::write(&f, b"x").unwrap();
        let x = hex(&Sha256::digest(b"x"));
        assert_eq!(verified(&f, &x).unwrap(), b"x");
    }
}
