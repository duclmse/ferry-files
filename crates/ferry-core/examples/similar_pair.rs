//! Stage 3's check (`similar::same`) of one picture against others, to tune it:
//! `FERRY_AI_MODEL=… cargo run --release -p ferry-core --features ai --example similar_pair -- A B…`
//! `-- --edits A` checks edits of A made here instead: crops, a mirror, colour, a stamp.
//! Each picture is shrunk to a short side of `same::SHORT` first, as the app reads it at that.

use ferry_core::similar::{ai, same};
use image::DynamicImage;

fn edits(img: &DynamicImage) -> Vec<(String, DynamicImage)> {
    let (w, h) = (img.width(), img.height());
    let crop = |f: f32, x: f32, y: f32| {
        let (cw, ch) = ((w as f32 * f) as u32, (h as f32 * f) as u32);
        img.crop_imm(
            ((w - cw) as f32 * x) as u32,
            ((h - ch) as f32 * y) as u32,
            cw,
            ch,
        )
    };
    let mut vivid = img.to_rgb8();
    for p in vivid.pixels_mut() {
        let m = (p[0] as f32 + p[1] as f32 + p[2] as f32) / 3.0;
        p.0 =
            p.0.map(|c| (m + (c as f32 - m) * 1.4).clamp(0.0, 255.0) as u8);
    }
    let mut stamped = img.to_rgb8();
    for y in h * 3 / 4..h * 3 / 4 + h / 12 {
        for x in w / 10..w * 7 / 10 {
            if (x / (w / 60).max(1) + y / (h / 40).max(1)) % 3 != 0 {
                stamped.put_pixel(x, y, image::Rgb([255, 255, 255]));
            }
        }
    }
    vec![
        ("original".into(), img.clone()),
        ("crop 80%".into(), crop(0.8, 0.5, 0.5)),
        ("crop 60%".into(), crop(0.6, 0.5, 0.5)),
        ("corner crop 70%".into(), crop(0.7, 0.0, 1.0)),
        ("crop 40%".into(), crop(0.4, 0.3, 0.6)),
        ("mirrored".into(), img.fliph()),
        ("mirrored crop 75%".into(), crop(0.75, 1.0, 0.2).fliph()),
        ("saturation +40%".into(), vivid.into()),
        ("stamped".into(), stamped.into()),
        ("brighter".into(), img.brighten(30)),
        ("half size, JPEG 40".into(), {
            let half = img.resize(w / 2, h / 2, image::imageops::FilterType::Triangle);
            let mut out = Vec::new();
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 40)
                .encode_image(&half.to_rgb8())
                .expect("jpeg");
            image::load_from_memory(&out).expect("jpeg")
        }),
        ("crop 85%, JPEG 50".into(), {
            let mut out = Vec::new();
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 50)
                .encode_image(&crop(0.85, 0.3, 0.7).to_rgb8())
                .expect("jpeg");
            image::load_from_memory(&out).expect("jpeg")
        }),
        (
            "rotated 3°-ish (crop + squash)".into(),
            crop(0.9, 0.5, 0.5).resize_exact(
                w * 9 / 10,
                h * 85 / 100,
                image::imageops::FilterType::Triangle,
            ),
        ),
    ]
}

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let made = (args.first().map(String::as_str) == Some("--edits")).then(|| {
        args.remove(0);
        edits(&image::open(&args[0]).expect("picture"))
    });
    let which = ferry_core::similar::Model::of_file(&ai::model_file(Default::default()))
        .expect("FERRY_AI_MODEL names a DINOv2 small or base");
    let m = ai::Embedder::load(which).expect("model");
    let pictures: Vec<(String, DynamicImage)> = match made {
        Some(e) => e,
        None => args
            .iter()
            .map(|f| (f.clone(), image::open(f).expect(f)))
            .collect(),
    };
    let files: Vec<String> = pictures.iter().map(|p| p.0.clone()).collect();
    let shots: Vec<same::Shot> = pictures
        .into_iter()
        .map(|(_, img)| {
            let s = same::SHORT as f32 / img.width().min(img.height()) as f32;
            let img = if s < 1.0 {
                img.resize(
                    (img.width() as f32 * s) as u32,
                    (img.height() as f32 * s) as u32,
                    image::imageops::FilterType::Triangle,
                )
            } else {
                img
            };
            let patches = m.patches(&[ai::whole(&img)]).expect("patches").remove(0);
            same::Shot::new(&img, patches)
        })
        .collect();
    for (f, s) in files.iter().zip(&shots).skip(1) {
        print!("{f:32} ");
        let t = std::time::Instant::now();
        let c = same::check(&shots[0], s);
        let fit = c.fit.map_or("no fit".to_string(), |f| {
            format!(
                "fit sx {:.2} sy {:.2} t ({:.2}, {:.2}) {} agree",
                f.sx, f.sy, f.tx, f.ty, f.inliers
            )
        });
        println!(
            "{:5} like {:.3}  {} of {} matches  {:?}",
            c.same(),
            c.like,
            fit,
            c.matches,
            t.elapsed()
        );
    }
}
