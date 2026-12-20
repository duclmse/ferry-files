//! Pictures made small, for REST's `/fs/thumb` and gRPC's `Thumbnail`: JPEG, or PNG when the
//! picture has transparency. Pictures are decoded a few at a time (a grid asks for dozens at
//! once), each with a cap on what decoding it may take, so a huge or broken one can't take the
//! daemon's memory.

use std::sync::LazyLock;

use tokio::sync::Semaphore;

/// The longest side when none is asked for.
pub const SIZE: u32 = 256;
/// What decoding one picture may take: a 100-megapixel photo fits.
const MOST_BYTES: u64 = 512 * 1024 * 1024;
/// Files larger than this aren't decoded.
pub const MOST_FILE: u64 = 200 * 1024 * 1024;

/// Pictures decoded at once: half the cores, at least one.
pub static DECODING: LazyLock<Semaphore> = LazyLock::new(|| {
    let n = std::thread::available_parallelism().map_or(2, |n| n.get());
    Semaphore::new((n / 2).max(1))
});

/// The longest side gRPC asks for, kept from 16 to 1024: `SIZE` for 0, proto3's "not given".
pub fn side(asked: u32) -> u32 {
    if asked == 0 {
        SIZE
    } else {
        asked.clamp(16, 1024)
    }
}

/// A picture made small.
pub struct Thumb {
    /// Encoded, as `mime` says.
    pub bytes: Vec<u8>,
    pub mime: &'static str,
    /// The picture's own size, upright.
    pub width: u32,
    pub height: u32,
}

/// The picture at `path`, turned upright as its EXIF says, with its longest side at most `size`.
pub fn make(path: &std::path::Path, size: u32) -> Result<Thumb, String> {
    use image::ImageDecoder;
    let mut reader = image::ImageReader::open(path)
        .map_err(|e| e.to_string())?
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MOST_BYTES);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(|e| e.to_string())?;
    // The thumbnail is encoded again without the EXIF, so it's turned here.
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut img = image::DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
    img.apply_orientation(orientation);
    let (width, height) = (img.width(), img.height());
    let small = if width > size || height > size {
        img.thumbnail(size, size)
    } else {
        img
    };
    let mut out = std::io::Cursor::new(Vec::new());
    let mime = if small.color().has_alpha() {
        small
            .write_to(&mut out, image::ImageFormat::Png)
            .map_err(|e| e.to_string())?;
        "image/png"
    } else {
        let rgb = small.into_rgb8();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 82)
            .encode_image(&rgb)
            .map_err(|e| e.to_string())?;
        "image/jpeg"
    };
    Ok(Thumb {
        bytes: out.into_inner(),
        mime,
        width,
        height,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_is_made_small_and_one_with_transparency_stays_png() {
        let dir = std::env::temp_dir().join(format!("fsd-thumb-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let photo = dir.join("photo.png");
        image::RgbImage::from_pixel(1200, 600, image::Rgb([200, 30, 30]))
            .save(&photo)
            .unwrap();
        let t = make(&photo, 256).unwrap();
        assert_eq!((t.mime, t.width, t.height), ("image/jpeg", 1200, 600));
        let back = image::load_from_memory(&t.bytes).unwrap();
        assert_eq!((back.width(), back.height()), (256, 128));

        let icon = dir.join("icon.png");
        image::RgbaImage::from_pixel(64, 64, image::Rgba([0, 0, 0, 0]))
            .save(&icon)
            .unwrap();
        let t = make(&icon, 256).unwrap();
        assert_eq!(t.mime, "image/png");
        let back = image::load_from_memory(&t.bytes).unwrap();
        assert_eq!((back.width(), back.height()), (64, 64));

        let text = dir.join("not.png");
        std::fs::write(&text, b"not a picture").unwrap();
        assert!(make(&text, 256).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
