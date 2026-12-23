//! DINOv2 (`facebook/dinov2-small`, Apache-2.0) on candle: a picture of SIDE×SIDE pixels in, its
//! CLS vector out, 384 numbers for small (`docs/similar-pictures-plan.md`, stage 2).
//!
//! It reads the weights as Hugging Face publishes them (transformers' names: separate query,
//! key and value, no classifier). candle-transformers' own `dinov2` wants the original
//! repository's names and a classifier head, takes the norms' epsilon as 1e-5 rather than the
//! model's 1e-6, uses the tanh GELU rather than the exact one, and stretches the position table
//! with nearest neighbours rather than bicubic, so it's written here: the model is short.

use candle_core::{DType, Device, Module, Result, Tensor};
use candle_nn::{LayerNorm, Linear, VarBuilder, layer_norm, linear};

/// The side of the square a picture is given at: 16×16 patches of 14.
pub const SIDE: usize = 224;
pub const PATCH: usize = 14;
/// The model's own (config.json's `layer_norm_eps`).
const EPS: f64 = 1e-6;
/// Every DINOv2 size has heads of 64.
const HEAD_DIM: usize = 64;

struct Attention {
    query: Linear,
    key: Linear,
    value: Linear,
    out: Linear,
    heads: usize,
}

impl Attention {
    fn forward(&self, xs: &Tensor) -> Result<Tensor> {
        let (b, n, c) = xs.dims3()?;
        let split = |l: &Linear| -> Result<Tensor> {
            l.forward(xs)?
                .reshape((b, n, self.heads, HEAD_DIM))?
                .transpose(1, 2)?
                .contiguous()
        };
        let q = (split(&self.query)? * (1.0 / (HEAD_DIM as f64).sqrt()))?;
        let (k, v) = (split(&self.key)?, split(&self.value)?);
        let att = candle_nn::ops::softmax_last_dim(&q.matmul(&k.t()?.contiguous()?)?)?;
        let ys = att.matmul(&v)?.transpose(1, 2)?.reshape((b, n, c))?;
        self.out.forward(&ys)
    }
}

struct Layer {
    norm1: LayerNorm,
    attention: Attention,
    scale1: Tensor,
    norm2: LayerNorm,
    fc1: Linear,
    fc2: Linear,
    scale2: Tensor,
}

impl Layer {
    fn load(vb: VarBuilder, dim: usize) -> Result<Self> {
        let att = vb.pp("attention");
        Ok(Self {
            norm1: layer_norm(dim, EPS, vb.pp("norm1"))?,
            attention: Attention {
                query: linear(dim, dim, att.pp("attention.query"))?,
                key: linear(dim, dim, att.pp("attention.key"))?,
                value: linear(dim, dim, att.pp("attention.value"))?,
                out: linear(dim, dim, att.pp("output.dense"))?,
                heads: dim / HEAD_DIM,
            },
            scale1: vb.get(dim, "layer_scale1.lambda1")?,
            norm2: layer_norm(dim, EPS, vb.pp("norm2"))?,
            fc1: linear(dim, dim * 4, vb.pp("mlp.fc1"))?,
            fc2: linear(dim * 4, dim, vb.pp("mlp.fc2"))?,
            scale2: vb.get(dim, "layer_scale2.lambda1")?,
        })
    }

    fn forward(&self, xs: &Tensor) -> Result<Tensor> {
        let a = self.attention.forward(&self.norm1.forward(xs)?)?;
        let xs = (xs + a.broadcast_mul(&self.scale1)?)?;
        let m = self.fc1.forward(&self.norm2.forward(&xs)?)?.gelu_erf()?;
        let m = self.fc2.forward(&m)?;
        xs + m.broadcast_mul(&self.scale2)?
    }
}

pub struct Dino {
    patches: candle_nn::Conv2d,
    cls: Tensor,
    /// The position table for `side`, the CLS's first.
    positions: Tensor,
    layers: Vec<Layer>,
    norm: LayerNorm,
    side: usize,
    pub dim: usize,
}

impl Dino {
    /// The model from a safetensors file as Hugging Face publishes it, for pictures of `side`
    /// pixels (a multiple of 14; SIDE but in tests).
    pub fn load(weights: Vec<u8>, side: usize, device: &Device) -> Result<Self> {
        let vb = VarBuilder::from_buffered_safetensors(weights, DType::F32, device)?;
        let e = vb.pp("embeddings");
        let cls = e.get_unchecked("cls_token")?;
        let dim = cls.dim(2)?;
        let table = e.get_unchecked("position_embeddings")?;
        let patches = candle_nn::conv2d(
            3,
            dim,
            PATCH,
            candle_nn::Conv2dConfig {
                stride: PATCH,
                ..Default::default()
            },
            e.pp("patch_embeddings.projection"),
        )?;
        let enc = vb.pp("encoder.layer");
        let mut layers = Vec::new();
        while enc.contains_tensor(&format!("{}.norm1.weight", layers.len())) {
            layers.push(Layer::load(enc.pp(layers.len().to_string()), dim)?);
        }
        if layers.is_empty() {
            candle_core::bail!("no layers in the model's file");
        }
        Ok(Self {
            positions: positions_for(&table, side / PATCH)?,
            patches,
            cls,
            layers,
            norm: layer_norm(dim, EPS, vb.pp("layernorm"))?,
            side,
            dim,
        })
    }

    /// The CLS vectors of a batch of pictures, (n, 3, side, side) normalised as `pixels` makes
    /// them: (n, dim).
    pub fn embed(&self, xs: &Tensor) -> Result<Tensor> {
        self.tokens(xs)?.narrow(1, 0, 1)?.squeeze(1)
    }

    /// The patches' vectors of a batch of pictures, row by row: (n, (side/14)², dim).
    pub fn patch_vectors(&self, xs: &Tensor) -> Result<Tensor> {
        let t = self.tokens(xs)?;
        let n = t.dim(1)? - 1;
        t.narrow(1, 1, n)
    }

    /// Every token after the last layer and its norm: CLS, then the patches.
    fn tokens(&self, xs: &Tensor) -> Result<Tensor> {
        let (b, _, h, w) = xs.dims4()?;
        if h != self.side || w != self.side {
            candle_core::bail!("pictures of {w}×{h}, not {0}×{0}", self.side);
        }
        let p = self.patches.forward(xs)?.flatten_from(2)?.transpose(1, 2)?;
        let cls = self.cls.broadcast_as((b, 1, self.dim))?;
        let mut x = Tensor::cat(&[&cls, &p], 1)?.broadcast_add(&self.positions)?;
        for l in &self.layers {
            x = l.forward(&x)?;
        }
        self.norm.forward(&x)
    }
}

/// The position table for a grid of `n`×`n` patches from the model's own (37×37, for 518
/// pixels), stretched with bicubic interpolation as the original does (PyTorch's, its
/// coefficient -0.75, half-pixel centres, no antialiasing). The table is (1, 1 + n², dim).
fn positions_for(table: &Tensor, n: usize) -> Result<Tensor> {
    let (_, len, dim) = table.dims3()?;
    let m = ((len - 1) as f64).sqrt() as usize;
    if m * m + 1 != len {
        candle_core::bail!("a position table of {len} isn't a square and one");
    }
    if m == n {
        return Ok(table.clone());
    }
    let device = table.device().clone();
    let t: Vec<f32> = table.flatten_all()?.to_dtype(DType::F32)?.to_vec1()?;
    let at = |y: usize, x: usize, c: usize| t[(1 + y * m + x) * dim + c] as f64;
    let taps = |i: usize| -> ([usize; 4], [f64; 4]) {
        let src = (i as f64 + 0.5) * m as f64 / n as f64 - 0.5;
        let base = src.floor();
        let f = src - base;
        let k = cubic(f);
        let idx = [-1, 0, 1, 2].map(|d| (base as i64 + d).clamp(0, m as i64 - 1) as usize);
        (idx, k)
    };
    let mut out = Vec::with_capacity((1 + n * n) * dim);
    out.extend_from_slice(&t[..dim]);
    for y in 0..n {
        let (ys, ky) = taps(y);
        for x in 0..n {
            let (xs, kx) = taps(x);
            for c in 0..dim {
                let mut v = 0.0;
                for (yy, wy) in ys.iter().zip(ky) {
                    for (xx, wx) in xs.iter().zip(kx) {
                        v += wy * wx * at(*yy, *xx, c);
                    }
                }
                out.push(v as f32);
            }
        }
    }
    Tensor::from_vec(out, (1, 1 + n * n, dim), &device)
}

/// The four weights of a cubic convolution (Keys, a = -0.75) at `t` past the second tap.
fn cubic(t: f64) -> [f64; 4] {
    const A: f64 = -0.75;
    let near = |x: f64| ((A + 2.0) * x - (A + 3.0)) * x * x + 1.0;
    let far = |x: f64| ((A * x - 5.0 * A) * x + 8.0 * A) * x - 4.0 * A;
    [far(t + 1.0), near(t), near(1.0 - t), far(2.0 - t)]
}

/// ImageNet's mean and spread of each colour, as DINOv2 was trained with.
const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
const STD: [f32; 3] = [0.229, 0.224, 0.225];

/// A picture's pixels for the model: `rgb` is side×side, row by row; out are its three planes,
/// each colour less the mean over the spread.
pub fn pixels(rgb: &[u8], side: usize) -> Vec<f32> {
    let n = side * side;
    let mut out = vec![0f32; 3 * n];
    for (i, px) in rgb.as_chunks::<3>().0.iter().take(n).enumerate() {
        for c in 0..3 {
            out[c * n + i] = (px[c] as f32 / 255.0 - MEAN[c]) / STD[c];
        }
    }
    out
}

/// The device the model runs on: the Mac's GPU with Metal, or with the `cuda` feature the first
/// NVIDIA GPU, else the CPU.
pub fn device() -> Device {
    #[cfg(target_os = "macos")]
    if let Ok(d) = Device::new_metal(0) {
        return d;
    }
    #[cfg(feature = "cuda")]
    if let Some(d) = cuda() {
        return d;
    }
    Device::Cpu
}

/// CUDA's libraries the model uses, as candle-core's `cuda` feature names them for cudarc.
pub const CUDA_LIBRARIES: [&str; 5] = ["driver", "cublas", "cublasLt", "curand", "nvrtc"];

/// Those of `CUDA_LIBRARIES` that `present` says this computer lacks.
pub fn cuda_missing(present: impl Fn(&str) -> bool) -> Vec<&'static str> {
    CUDA_LIBRARIES.into_iter().filter(|l| !present(l)).collect()
}

/// The first NVIDIA GPU, or `None` where the driver or one of CUDA's libraries is missing, or the
/// driver is too old to run the kernels.
///
/// cudarc loads the libraries when first used (`dynamic-loading`, patched into candle-core in
/// `vendor/`), so a program built with CUDA starts without them; but a call into one that is
/// missing panics, so every one is looked for before the GPU is opened.
#[cfg(feature = "cuda")]
fn cuda() -> Option<Device> {
    // SAFETY: each only opens its library with libloading, which runs the library's
    // initialisers: the libraries named are NVIDIA's own.
    let missing = cuda_missing(|l| unsafe {
        match l {
            "driver" => cudarc::driver::sys::is_culib_present(),
            "cublas" => cudarc::cublas::sys::is_culib_present(),
            "cublasLt" => cudarc::cublaslt::sys::is_culib_present(),
            "curand" => cudarc::curand::sys::is_culib_present(),
            "nvrtc" => cudarc::nvrtc::sys::is_culib_present(),
            _ => false,
        }
    });
    if !missing.is_empty() {
        return None;
    }
    // A library of another CUDA version can still lack a function, which panics too. And a
    // driver older than the toolkit fsd was built with opens the GPU but can't run candle's
    // kernels (CUDA_ERROR_UNSUPPORTED_PTX_VERSION): one small one is run first.
    std::panic::catch_unwind(|| {
        let d = Device::new_cuda(0).ok()?;
        let runs = candle_core::Tensor::ones(4, candle_core::DType::F32, &d)
            .and_then(|t| t.affine(2.0, 1.0))
            .and_then(|t| t.to_vec1::<f32>());
        runs.ok().map(|_| d)
    })
    .ok()
    .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_one_of_cudas_libraries_the_model_keeps_to_the_cpu() {
        assert!(cuda_missing(|_| true).is_empty());
        assert_eq!(cuda_missing(|l| l != "cublasLt"), ["cublasLt"]);
        assert_eq!(cuda_missing(|_| false), CUDA_LIBRARIES);
    }

    #[test]
    fn cubic_weights_add_to_one_and_hit_the_samples() {
        for t in [0.0, 0.25, 0.5, 0.9] {
            let k = cubic(t);
            assert!((k.iter().sum::<f64>() - 1.0).abs() < 1e-12, "{t}");
        }
        assert_eq!(cubic(0.0), [0.0, 1.0, 0.0, 0.0]);
    }

    #[test]
    fn a_table_stretched_to_its_own_size_or_from_a_flat_one_stays() {
        let dev = Device::Cpu;
        // 3×3 patches and a CLS, 2 numbers each; every position the same.
        let mut v: Vec<f32> = [1.5, -2.0].repeat(10);
        v[0] = 9.0;
        let t = Tensor::from_vec(v, (1, 10, 2), &dev).unwrap();
        assert_eq!(
            positions_for(&t, 3)
                .unwrap()
                .flatten_all()
                .unwrap()
                .to_vec1::<f32>()
                .unwrap()[0],
            9.0
        );
        let big = positions_for(&t, 5).unwrap();
        assert_eq!(big.dims3().unwrap(), (1, 26, 2));
        let got: Vec<f32> = big.flatten_all().unwrap().to_vec1().unwrap();
        assert_eq!(got[..2], [9.0, -2.0]);
        for p in got[2..].chunks(2) {
            assert!(
                (p[0] - 1.5).abs() < 1e-5 && (p[1] + 2.0).abs() < 1e-5,
                "{p:?}"
            );
        }
    }

    #[test]
    fn pixels_are_planes_less_the_mean_over_the_spread() {
        let rgb = [255u8, 0, 128, 0, 255, 0];
        let p = pixels(&rgb, 1);
        assert_eq!(p.len(), 3);
        assert!((p[0] - (1.0 - 0.485) / 0.229).abs() < 1e-6);
        assert!((p[1] - (0.0 - 0.456) / 0.224).abs() < 1e-6);
    }
}
