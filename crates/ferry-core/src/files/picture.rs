//! A picture made smaller, for scripts' `ferry.resize`: decoded, turned upright, shrunk until one
//! of its sides (the longer, the shorter, its width or its height) is at most a size, and encoded
//! again as a JPEG or PNG, all in memory, so it works on a file read from any
//! device or out of an archive.

use crate::preview::thumbs::{exif, scaled, upright};
use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, ImageError, ImageFormat};
use std::io::Cursor;

/// What a resized picture is saved as.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Format {
    Jpeg,
    Png,
}

impl Format {
    /// The format an extension names: jpg, jpeg or png, in any case.
    pub fn named(ext: &str) -> Option<Format> {
        match ext.to_ascii_lowercase().as_str() {
            "jpg" | "jpeg" => Some(Format::Jpeg),
            "png" => Some(Format::Png),
            _ => None,
        }
    }

    pub fn ext(self) -> &'static str {
        match self {
            Format::Jpeg => "jpg",
            Format::Png => "png",
        }
    }
}

/// Which of a picture's sides `shrink` makes fit.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Side {
    /// The longer one: the picture fits in a square.
    #[default]
    Longer,
    Shorter,
    Width,
    Height,
}

impl Side {
    /// The side a script names: "longer", "shorter", "width" or "height", in any case.
    pub fn named(name: &str) -> Option<Side> {
        match name.to_ascii_lowercase().as_str() {
            "longer" => Some(Side::Longer),
            "shorter" => Some(Side::Shorter),
            "width" => Some(Side::Width),
            "height" => Some(Side::Height),
            _ => None,
        }
    }

    /// That side of a `w`×`h` picture.
    fn of(self, w: u32, h: u32) -> u32 {
        match self {
            Side::Longer => w.max(h),
            Side::Shorter => w.min(h),
            Side::Width => w,
            Side::Height => h,
        }
    }

    /// The size a `w`×`h` picture is made so that this side is at most `side`, keeping its
    /// shape; None when it is already.
    pub fn fit(self, w: u32, h: u32, side: u32) -> Option<(u32, u32)> {
        let now = self.of(w, h);
        if now <= side {
            return None;
        }
        let k = side as f64 / now as f64;
        let n = |x: u32| ((x as f64 * k).round() as u32).max(1);
        Some((n(w), n(h)))
    }
}

pub struct Resized {
    pub data: Vec<u8>,
    pub format: Format,
    pub width: u32,
    pub height: u32,
}

/// `data`, a JPEG, PNG, GIF (its first picture), WebP or BMP, upright and shrunk until its `by`
/// side is `side` pixels, keeping its shape and never enlarged, as `to`: by default a JPEG stays a JPEG and a PNG a PNG, and
/// the others become a PNG when they have transparency, else a JPEG. A JPEG is made at `quality`
/// (1 to 100), transparency on white. One that fits already, is upright and keeps its format is
/// `data` itself, not encoded again (and keeps its EXIF). None when it isn't a picture this
/// decodes; an error for one too big to decode.
pub fn shrink(
    data: &[u8],
    side: u32,
    by: Side,
    to: Option<Format>,
    quality: u8,
) -> Result<Option<Resized>, String> {
    let from = match image::guess_format(data) {
        Ok(ImageFormat::Jpeg) => Some(Format::Jpeg),
        Ok(ImageFormat::Png) => Some(Format::Png),
        Ok(ImageFormat::Gif | ImageFormat::WebP | ImageFormat::Bmp) => None,
        _ => return Ok(None),
    };
    let img = match image::load_from_memory(data) {
        Ok(img) => img,
        // Over the decoder's limits (512 MB for the pixels): a plain no would hide why.
        Err(ImageError::Limits(e)) => return Err(format!("It's too big to resize: {e}")),
        Err(_) => return Ok(None),
    };
    let format = to.or(from).unwrap_or(if img.color().has_alpha() {
        Format::Png
    } else {
        Format::Jpeg
    });
    // Only a JPEG says which way up it is; the copy has no EXIF, so it's turned instead.
    let o = exif(data).map_or(1, |x| x.orientation);
    let side = side.max(1);
    let fit = by.fit(img.width(), img.height(), side);
    if o <= 1 && fit.is_none() && Some(format) == from {
        return Ok(Some(Resized {
            data: data.to_vec(),
            format,
            width: img.width(),
            height: img.height(),
        }));
    }
    let img = upright(img, o);
    let img = match by.fit(img.width(), img.height(), side) {
        Some((w, h)) => scaled(&img, w, h),
        None => img,
    };
    let (width, height) = (img.width(), img.height());
    let mut out = Vec::new();
    match format {
        Format::Png => img
            .write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
            .map_err(|e| format!("Can't make the PNG: {e}"))?,
        Format::Jpeg => JpegEncoder::new_with_quality(&mut out, quality.clamp(1, 100))
            .encode_image(&on_white(img))
            .map_err(|e| format!("Can't make the JPEG: {e}"))?,
    }
    Ok(Some(Resized {
        data: out,
        format,
        width,
        height,
    }))
}

/// `img` without transparency, for a JPEG: what shows through is white, as a viewer shows it,
/// not the colour the transparent pixels happen to hold.
pub(crate) fn on_white(img: DynamicImage) -> image::RgbImage {
    if !img.color().has_alpha() {
        return img.into_rgb8();
    }
    let rgba = img.into_rgba8();
    image::RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
        let [r, g, b, a] = rgba.get_pixel(x, y).0;
        let mix =
            |c: u8| ((u32::from(c) * u32::from(a) + 255 * (255 - u32::from(a)) + 127) / 255) as u8;
        image::Rgb([mix(r), mix(g), mix(b)])
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encoded(img: DynamicImage, f: ImageFormat) -> Vec<u8> {
        let mut out = Vec::new();
        img.write_to(&mut Cursor::new(&mut out), f).unwrap();
        out
    }

    #[test]
    fn shrinks_to_fit_never_enlarges_and_keeps_the_format() {
        let jpg = encoded(
            DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
                400,
                200,
                image::Rgb([200, 30, 40]),
            )),
            ImageFormat::Jpeg,
        );
        let r = shrink(&jpg, 100, Side::Longer, None, 80).unwrap().unwrap();
        assert_eq!((r.format, r.width, r.height), (Format::Jpeg, 100, 50));
        assert_eq!(image::guess_format(&r.data).unwrap(), ImageFormat::Jpeg);
        assert_eq!(image::load_from_memory(&r.data).unwrap().width(), 100);

        // Small enough already: the file itself.
        let same = shrink(&jpg, 1000, Side::Longer, None, 80).unwrap().unwrap();
        assert_eq!((same.width, same.height), (400, 200));
        assert_eq!(same.data, jpg);

        // Asked for as a PNG: made again, at its size.
        let png = shrink(&jpg, 1000, Side::Longer, Some(Format::Png), 80)
            .unwrap()
            .unwrap();
        assert_eq!((png.format, png.width), (Format::Png, 400));
        assert_eq!(image::guess_format(&png.data).unwrap(), ImageFormat::Png);
    }

    #[test]
    fn others_become_png_with_transparency_else_jpeg() {
        let clear = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            50,
            80,
            image::Rgba([0, 0, 0, 0]),
        ));
        let gif = encoded(clear.clone(), ImageFormat::Gif);
        let r = shrink(&gif, 40, Side::Longer, None, 80).unwrap().unwrap();
        assert_eq!((r.format, r.width, r.height), (Format::Png, 25, 40));

        let bmp = encoded(clear.to_rgb8().into(), ImageFormat::Bmp);
        assert_eq!(
            shrink(&bmp, 40, Side::Longer, None, 80)
                .unwrap()
                .unwrap()
                .format,
            Format::Jpeg
        );

        // Transparent, as a JPEG: white, not the black the pixels hold.
        let png = encoded(clear, ImageFormat::Png);
        let r = shrink(&png, 10, Side::Longer, Some(Format::Jpeg), 90)
            .unwrap()
            .unwrap();
        let px = image::load_from_memory(&r.data).unwrap().to_rgb8();
        assert!(
            px.get_pixel(2, 2).0.iter().all(|&c| c > 245),
            "{:?}",
            px.get_pixel(2, 2)
        );
    }

    #[test]
    fn the_side_named_is_the_one_made_to_fit() {
        // 400 wide, 200 high.
        let jpg = encoded(
            DynamicImage::ImageRgb8(image::RgbImage::new(400, 200)),
            ImageFormat::Jpeg,
        );
        for (by, side, want) in [
            (Side::Longer, 100, (100, 50)),
            (Side::Shorter, 100, (200, 100)),
            (Side::Width, 100, (100, 50)),
            (Side::Height, 100, (200, 100)),
            (Side::Height, 300, (400, 200)),
        ] {
            let r = shrink(&jpg, side, by, None, 80).unwrap().unwrap();
            assert_eq!((r.width, r.height), want, "{by:?} {side}");
        }
        assert_eq!(Side::named("Shorter"), Some(Side::Shorter));
        assert_eq!(Side::named("big"), None);
    }

    #[test]
    fn what_isnt_a_picture_is_none() {
        assert!(
            shrink(b"plain text", 100, Side::Longer, None, 80)
                .unwrap()
                .is_none()
        );
        // A JPEG's start, cut short.
        assert!(
            shrink(
                &[0xFF, 0xD8, 0xFF, 0xE0, 0, 16],
                100,
                Side::Longer,
                None,
                80
            )
            .unwrap()
            .is_none()
        );
    }
}
