//! Decoding a picture for its hash: a JPEG at down to 1/8 of its size in the decoder, which is
//! plenty for 32×32, and every picture turned upright by its EXIF.

use image::{DynamicImage, GrayImage, RgbImage, metadata::Orientation};

use super::hash::{SIDE, detail, phash};

/// The hash's version, kept with every hash: what `gray`, `phash` and `detail` make. Changing
/// any of them (the resize filter included) changes this, so hashes made before aren't mixed in.
pub const HOW: &str = "phash-3";

/// A picture's hashes and its whole size in pixels, upright.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hashed {
    pub phash: u64,
    pub detail: [u64; 4],
    pub width: u32,
    pub height: u32,
}

/// The hashes of `img`, a picture whose whole upright size is `width`×`height`.
pub fn hashed(img: &DynamicImage, width: u32, height: u32) -> Hashed {
    let g = gray(img);
    Hashed {
        phash: phash(&g),
        detail: detail(&g),
        width,
        height,
    }
}

/// Turned (or flipped) the way EXIF orientation `o` says the camera was held.
pub fn upright(mut img: DynamicImage, o: u8) -> DynamicImage {
    if let Some(o) = Orientation::from_exif(o) {
        img.apply_orientation(o);
    }
    img
}

/// `img` made exactly `w`×`h`, larger or smaller, its sides stretched apart if their ratio
/// differs, with Lanczos3. fast_image_resize does it with SIMD.
pub fn resized(img: &DynamicImage, w: u32, h: u32) -> DynamicImage {
    use fast_image_resize::{FilterType as Filter, ResizeAlg, ResizeOptions, Resizer};
    let (w, h) = (w.max(1), h.max(1));
    if (img.width(), img.height()) == (w, h) {
        return img.clone();
    }
    let mut out = DynamicImage::new(w, h, img.color());
    let how = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(Filter::Lanczos3));
    match Resizer::new().resize(img, &mut out, &how) {
        Ok(()) => out,
        // A pixel type it doesn't take.
        Err(_) => img.resize_exact(w, h, image::imageops::FilterType::Lanczos3),
    }
}

/// `img` as SIDE×SIDE gray pixels: stretched to a square, as the hash is made from one, and on
/// white where it's transparent. Without the white, icons' transparent pixels (black, mostly)
/// would be all their hashes saw.
pub fn gray(img: &DynamicImage) -> [u8; SIDE * SIDE] {
    let small = resized(img, SIDE as u32, SIDE as u32);
    let mut out = [0u8; SIDE * SIDE];
    if small.color().has_alpha() {
        let la = small.to_luma_alpha8();
        for (o, px) in out.iter_mut().zip(la.pixels()) {
            let [v, a] = px.0;
            *o = ((v as u32 * a as u32 + 255 * (255 - a as u32)) / 255) as u8;
        }
    } else {
        out.copy_from_slice(small.to_luma8().as_raw());
    }
    out
}

/// A JPEG decoded at the smallest of 1/8, 1/4, 1/2 or whole that is still `at` pixels across,
/// and its whole size. None for what jpeg-decoder can't read, which the image crate then tries.
pub fn jpeg_small(data: &[u8], at: u16) -> Option<(DynamicImage, u32, u32)> {
    use jpeg_decoder::{Decoder, PixelFormat};
    let mut d = Decoder::new(data);
    d.read_info().ok()?;
    let whole = d.info()?;
    let (w, h) = (whole.width as u32, whole.height as u32);
    d.scale(at, at).ok()?;
    let px = d.decode().ok()?;
    let info = d.info()?;
    let (sw, sh) = (info.width as u32, info.height as u32);
    let img = match info.pixel_format {
        PixelFormat::RGB24 => DynamicImage::ImageRgb8(RgbImage::from_raw(sw, sh, px)?),
        PixelFormat::L8 => DynamicImage::ImageLuma8(GrayImage::from_raw(sw, sh, px)?),
        // Adobe's CMYK JPEGs store it inverted; the hash only needs the gray, so leave those
        // (and 16-bit gray) to the image crate.
        PixelFormat::CMYK32 | PixelFormat::L16 => return None,
    };
    Some((img, w, h))
}

/// A JPEG decoded small (`jpeg_small`), else whole by the image crate, as it's stored.
pub fn jpeg_any(data: &[u8], at: u16) -> Option<(DynamicImage, u32, u32)> {
    // jpeg-decoder has panicked on damaged files; one bad photo mustn't end a search.
    if let Some(x) = std::panic::catch_unwind(|| jpeg_small(data, at))
        .ok()
        .flatten()
    {
        return Some(x);
    }
    let img = image::load_from_memory(data).ok()?;
    let (w, h) = (img.width(), img.height());
    Some((img, w, h))
}

/// The picture in `data`, a file with extension `ext` (lower case): decoded, a JPEG at down to
/// `at` pixels across, and upright, with its whole size, upright too. Not HEIF, which needs
/// ffmpeg.
pub fn decode(ext: &str, data: &[u8], at: u16) -> Option<(DynamicImage, u32, u32)> {
    let o = super::exif::orientation(data);
    let (img, w, h) = if matches!(ext, "jpg" | "jpeg") {
        jpeg_any(data, at)?
    } else {
        let img = image::load_from_memory(data).ok()?;
        let (w, h) = (img.width(), img.height());
        (img, w, h)
    };
    let (w, h) = if o >= 5 { (h, w) } else { (w, h) };
    Some((upright(img, o), w, h))
}

/// A RAW file's embedded JPEG decoded as `decode` does one, turned by `o` (`raw::turn`), with
/// the preview's upright size.
pub fn raw_image(jpeg: &[u8], o: u8, at: u16) -> Option<(DynamicImage, u32, u32)> {
    let (img, w, h) = jpeg_any(jpeg, at)?;
    let (w, h) = if o >= 5 { (h, w) } else { (w, h) };
    Some((upright(img, o), w, h))
}
