//! Pictures converted to another type, several at once: each goes beside the one it's made from,
//! never over a file. They keep their colour profile, and their EXIF block when asked to.

pub mod media;

use crate::device::{self, Device, Entry};
use crate::preview::photo::{self, Carried};
use crate::preview::thumbs::{self, PREVIEW_MAX, orientation, shrunk, upright};
use image::{DynamicImage, ImageFormat, ImageReader};
use std::io::Cursor;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex};

/// The types a picture can become.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum To {
    Jpeg,
    Png,
    /// Lossless.
    WebP,
}

impl To {
    pub const ALL: [To; 3] = [To::Jpeg, To::Png, To::WebP];

    pub fn name(self) -> &'static str {
        match self {
            To::Jpeg => "JPEG",
            To::Png => "PNG",
            To::WebP => "WebP",
        }
    }

    fn ext(self) -> &'static str {
        match self {
            To::Jpeg => "jpg",
            To::Png => "png",
            To::WebP => "webp",
        }
    }

    fn format(self) -> ImageFormat {
        match self {
            To::Jpeg => ImageFormat::Jpeg,
            To::Png => ImageFormat::Png,
            To::WebP => ImageFormat::WebP,
        }
    }
}

/// What's kept of a photo's EXIF block: camera, date, place...
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Details {
    All,
    /// All but where it was taken.
    NoPlace,
    None,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Want {
    pub to: To,
    /// A JPEG's, 1 to 100.
    pub quality: u8,
    /// The longest side at most; smaller pictures stay as they are.
    pub side: Option<u32>,
    pub details: Details,
}

/// What came of converting several.
#[derive(Default, Debug, PartialEq)]
pub struct Converted {
    /// The files made, in the order of what they were made from.
    pub made: Vec<String>,
    /// The names of those that couldn't be, and why.
    pub failed: Vec<(String, String)>,
    pub stopped: bool,
    /// How many videos had subtitles the new type can't hold.
    pub without_subtitles: usize,
}

/// How many pixels are worked on at once: about 1.2 GB decoded. A bigger picture goes alone.
const PIXELS: usize = 150_000_000;
/// What a picture is counted as when its size can't be told first (HEIC): an iPhone's biggest.
const UNKNOWN: usize = 48_000_000;

/// Whether a file of this name can be converted.
pub fn can(name: &str) -> bool {
    crate::similar::is_picture(name)
}

/// Pixels being worked on, so many pictures at once don't fill the memory.
struct Room {
    used: Mutex<usize>,
    freed: Condvar,
}

struct Held<'a>(&'a Room, usize);

impl Room {
    fn take(&self, pixels: usize) -> Held<'_> {
        let used = self.used.lock().unwrap_or_else(|p| p.into_inner());
        let full = |used: &mut usize| *used > 0 && used.saturating_add(pixels) > PIXELS;
        let mut used = (self.freed.wait_while(used, full)).unwrap_or_else(|p| p.into_inner());
        *used = used.saturating_add(pixels);
        Held(self, pixels)
    }
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        let mut used = self.0.used.lock().unwrap_or_else(|p| p.into_inner());
        *used = used.saturating_sub(self.1);
        self.0.freed.notify_all();
    }
}

/// Converts `files`, calling `done` after each. A file that can't be is told of and the others
/// go on; after `stop` no new one is started, and those made stay.
pub fn all(
    dev: &Device,
    files: &[Entry],
    want: Want,
    done: &(dyn Fn() + Sync),
    stop: &AtomicBool,
) -> Converted {
    let next = AtomicUsize::new(0);
    let room = Room {
        used: Mutex::new(0),
        freed: Condvar::new(),
    };
    let naming = Mutex::new(());
    let out = Mutex::new(vec![]);
    let cores = std::thread::available_parallelism().map_or(2, |n| n.get());
    std::thread::scope(|s| {
        for _ in 0..cores.min(6).min(files.len()) {
            s.spawn(|| {
                while !stop.load(Ordering::Relaxed) {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(e) = files.get(i) else {
                        return;
                    };
                    let made = one(dev, e, want, &room, &naming, stop);
                    if let Some(made) = made.transpose() {
                        let mut out = out.lock().unwrap_or_else(|p| p.into_inner());
                        out.push((i, made));
                    }
                    done();
                }
            });
        }
    });
    let mut out = out.into_inner().unwrap_or_else(|p| p.into_inner());
    out.sort_by_key(|o| o.0);
    let mut all = Converted {
        stopped: stop.load(Ordering::Relaxed) && out.len() < files.len(),
        ..Converted::default()
    };
    for (i, made) in out {
        match made {
            Ok(path) => all.made.push(path),
            Err(why) => all.failed.push((files[i].name.clone(), why)),
        }
    }
    all
}

/// Converts the picture `e`; its new path, or None when stopped before it was written.
fn one(
    dev: &Device,
    e: &Entry,
    want: Want,
    room: &Room,
    naming: &Mutex<()>,
    stop: &AtomicBool,
) -> Result<Option<String>, String> {
    if e.dir || !can(&e.name) {
        return Err("It isn't a picture Ferry can read.".into());
    }
    if e.size > PREVIEW_MAX && !crate::raw::is_raw(&e.name) {
        return Err("It's too big to convert.".into());
    }
    let made = {
        let (data, o) = match crate::raw::is_raw(&e.name) {
            true => thumbs::raw_jpeg(dev, &e.path, e.size)
                .map(|(jpeg, o)| (jpeg, Some(o)))
                .ok_or("There's no picture in it that Ferry can read.")?,
            false => (dev.read(&e.path).map_err(|e| e.to_string())?.0, None),
        };
        let _held = room.take(pixels(&data));
        if stop.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let native = (dev.kind() == "pc" && !crate::inside::is_inside(&e.path))
            .then(|| crate::platform::native(&e.path));
        converted(&e.name, &data, native.as_deref(), o, want)?
    };
    if stop.load(Ordering::Relaxed) {
        return Ok(None);
    }
    // Two pictures can want one name ("a.png" and "a.heic").
    let _one = naming.lock().unwrap_or_else(|p| p.into_inner());
    let path = beside(dev, e, want.to.ext())?;
    // `create`: never over a file made there meanwhile.
    dev.write(&path, &made, None, true)
        .map_err(|e| e.to_string())?;
    Ok(Some(path))
}

/// Where a file made from `e` goes: beside it, by its name with `ext`, or a free one like it.
fn beside(dev: &Device, e: &Entry, ext: &str) -> Result<String, String> {
    let dir = device::dirname(&e.path);
    let stem = e.name.rsplit_once('.').map_or(&*e.name, |(s, _)| s);
    let name = format!("{stem}.{ext}");
    let taken = dev.stat(&device::join(&dir, &name));
    let name = match taken.map_err(|e| e.to_string())? {
        Some(_) => crate::transfer::free_name(dev, &dir, &name)?,
        None => name,
    };
    Ok(device::join(&dir, &name))
}

fn pixels(data: &[u8]) -> usize {
    let r = ImageReader::new(Cursor::new(data)).with_guessed_format();
    let dims = r.ok().and_then(|r| r.into_dimensions().ok());
    dims.map_or(UNKNOWN, |(w, h)| (w as usize).saturating_mul(h as usize))
}

/// The picture in `data`, a file called `name` (at `native` when it's on the computer), as
/// `want` says. `o` is its orientation when that isn't in `data` (a RAW file's).
fn converted(
    name: &str,
    data: &[u8],
    native: Option<&std::path::Path>,
    o: Option<u8>,
    want: Want,
) -> Result<Vec<u8>, String> {
    let (img, mut carried) = if crate::similar::is_heif(name) {
        let photo = match native {
            Some(p) => thumbs::Photo::File(p),
            None => thumbs::Photo::Bytes(data),
        };
        // Upright already.
        let bmp = thumbs::heif_still(photo, None).ok_or("ffmpeg couldn't read it.")?;
        let img = image::load_from_memory(&bmp).map_err(|e| e.to_string())?;
        (img, Carried::of_heif(data))
    } else {
        let img = image::load_from_memory(data).map_err(|e| e.to_string())?;
        let o = o.unwrap_or_else(|| orientation(data));
        (upright(img, o), Carried::of(data))
    };
    let img = match want.side {
        Some(side) => shrunk(&img, side.max(1)),
        None => img,
    };
    carried.exif = match want.details {
        Details::All => carried.exif,
        Details::NoPlace => carried.exif.and_then(|x| photo::without_place(&x)),
        Details::None => None,
    };
    carried.turned_upright();
    encoded(&img, want, carried)
}

fn encoded(img: &DynamicImage, want: Want, carried: Carried) -> Result<Vec<u8>, String> {
    photo::encode(img, want.to.format(), want.quality.clamp(1, 100), carried)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgb, RgbImage, Rgba, RgbaImage};

    const WANT: Want = Want {
        to: To::Jpeg,
        quality: 90,
        side: None,
        details: Details::All,
    };

    fn png(img: DynamicImage, icc: Option<Vec<u8>>) -> Vec<u8> {
        let carried = Carried { exif: None, icc };
        photo::encode(&img, ImageFormat::Png, 90, carried).unwrap()
    }

    /// A 40×20 JPEG, left half red, taken turned (orientation 6) in a place.
    fn placed_jpeg(icc: Option<Vec<u8>>) -> Vec<u8> {
        let img = RgbImage::from_fn(40, 20, |x, _| Rgb([if x < 20 { 220 } else { 0 }, 0, 0]));
        // Make, orientation and the place's block, which holds a latitude after it.
        let mut t = b"II\x2a\0\x08\0\0\0\x03\0".to_vec();
        t.extend(b"\x0f\x01\x02\0\x03\0\0\0Ab\0\0");
        t.extend(b"\x12\x01\x03\0\x01\0\0\0\x06\0\0\0");
        t.extend(b"\x25\x88\x04\0\x01\0\0\0\x32\0\0\0");
        t.extend(b"\0\0\0\0");
        assert_eq!(t.len(), 0x32);
        t.extend(b"\x01\0\x02\0\x05\0\x03\0\0\0\x44\0\0\0\0\0\0\0");
        t.extend(b"LATITUDELATITUDELATITUDE");
        let carried = Carried { exif: Some(t), icc };
        photo::encode(&img.into(), ImageFormat::Jpeg, 95, carried).unwrap()
    }

    fn has(data: &[u8], what: &[u8]) -> bool {
        data.windows(what.len()).any(|w| w == what)
    }

    #[test]
    fn a_picture_comes_out_upright_with_its_details_and_colours() {
        let p3 = moxcms::ColorProfile::new_display_p3().encode().unwrap();
        let jpeg = placed_jpeg(Some(p3.clone()));
        for to in To::ALL {
            let out = converted("a.jpg", &jpeg, None, None, Want { to, ..WANT }).unwrap();
            assert_eq!(image::guess_format(&out).unwrap(), to.format());
            let img = image::load_from_memory(&out).unwrap().into_rgb8();
            assert_eq!(img.dimensions(), (20, 40), "{to:?}");
            assert!(img.get_pixel(10, 5)[0] > 200 && img.get_pixel(10, 35)[0] < 30);
            let c = Carried::of(&out);
            assert_eq!(c.icc.as_ref(), Some(&p3), "{to:?}");
            let exif = c.exif.unwrap();
            assert!(has(&exif, b"LATITUDE") && has(&exif, b"Ab\0"));
            assert_eq!(orientation(&out), 1);
        }
        let want = |details| Want { details, ..WANT };
        let out = converted("a.jpg", &jpeg, None, None, want(Details::NoPlace)).unwrap();
        assert!(!has(&out, b"LATITUDE") && has(&out, b"Ab\0"));
        let out = converted("a.jpg", &jpeg, None, None, want(Details::None)).unwrap();
        assert_eq!(Carried::of(&out).exif, None);
    }

    #[test]
    fn what_is_seen_through_turns_white_in_a_jpeg_and_stays_in_the_others() {
        let clear = RgbaImage::from_pixel(8, 8, Rgba([0, 0, 0, 0]));
        let data = png(clear.into(), None);
        let out = converted("a.png", &data, None, None, WANT).unwrap();
        let img = image::load_from_memory(&out).unwrap().into_rgb8();
        assert!(img.pixels().all(|p| p.0.iter().all(|c| *c > 250)));
        let to = To::WebP;
        let out = converted("a.png", &data, None, None, Want { to, ..WANT }).unwrap();
        let img = image::load_from_memory(&out).unwrap().into_rgba8();
        assert!(img.pixels().all(|p| p[3] == 0));
    }

    #[test]
    fn it_only_shrinks() {
        let data = png(DynamicImage::new_rgb16(100, 50), None);
        for (side, dims) in [(40, (40, 20)), (400, (100, 50))] {
            for to in To::ALL {
                let side = Some(side);
                let out = converted("a.png", &data, None, None, Want { side, to, ..WANT });
                let img = image::load_from_memory(&out.unwrap()).unwrap();
                assert_eq!((img.width(), img.height()), dims, "{to:?}");
            }
        }
    }

    #[test]
    fn several_go_beside_theirs_and_one_that_is_no_picture_is_told_of() {
        let tmp = tempfile::tempdir().unwrap();
        let data = png(DynamicImage::new_rgb8(8, 8), None);
        for n in ["a.png", "a.bmp", "b.png"] {
            std::fs::write(tmp.path().join(n), &data).unwrap();
        }
        std::fs::write(tmp.path().join("b.jpg"), "mine").unwrap();
        std::fs::write(tmp.path().join("broken.png"), "no").unwrap();
        std::fs::write(tmp.path().join("notes.txt"), "no").unwrap();
        let dir = crate::platform::app_path(tmp.path());
        let dev = Device::new(Box::new(crate::local::Local));
        let mut files = dev.listdir(&dir).unwrap();
        files.retain(|e| e.name != "b.jpg");
        files.sort_by(|a, b| a.name.cmp(&b.name));
        let count = AtomicUsize::new(0);
        let tick = || {
            count.fetch_add(1, Ordering::Relaxed);
        };
        let stop = AtomicBool::new(false);
        let got = all(&dev, &files, WANT, &tick, &stop);
        let mut names: Vec<_> = got.made.iter().map(|p| device::basename(p)).collect();
        names.sort();
        assert_eq!(names, ["a (2).jpg", "a.jpg", "b (2).jpg"]);
        let failed: Vec<_> = got.failed.iter().map(|f| f.0.as_str()).collect();
        assert_eq!(failed, ["broken.png", "notes.txt"]);
        assert!(!got.stopped);
        assert_eq!(count.into_inner(), 5);
        assert_eq!(std::fs::read(tmp.path().join("b.jpg")).unwrap(), b"mine");
        assert_eq!(std::fs::read(tmp.path().join("b.png")).unwrap(), data);
    }

    #[test]
    fn stopped_part_way_it_keeps_what_was_made() {
        let tmp = tempfile::tempdir().unwrap();
        let data = png(DynamicImage::new_rgb8(8, 8), None);
        for n in 0..60 {
            std::fs::write(tmp.path().join(format!("{n}.png")), &data).unwrap();
        }
        let dev = Device::new(Box::new(crate::local::Local));
        let files = dev.listdir(&crate::platform::app_path(tmp.path())).unwrap();
        let stop = AtomicBool::new(false);
        let got = all(
            &dev,
            &files,
            WANT,
            &|| stop.store(true, Ordering::Relaxed),
            &stop,
        );
        assert!(got.stopped && got.failed.is_empty());
        assert!(!got.made.is_empty() && got.made.len() < 60);
        let there = std::fs::read_dir(tmp.path()).unwrap().count();
        assert_eq!(there, 60 + got.made.len());
    }

    /// Converts a folder's pictures to each type, beside them: for looking at their colours in
    /// another program.
    #[test]
    #[ignore = "needs a scratch folder of pictures: FERRY_TEST_PICTURES"]
    fn real_pictures() {
        let dir = std::env::var("FERRY_TEST_PICTURES").unwrap();
        let dev = Device::new(Box::new(crate::local::Local));
        let mut files = dev.listdir(&dir).unwrap();
        files.retain(|e| can(&e.name));
        for to in To::ALL {
            let stop = AtomicBool::new(false);
            let got = all(&dev, &files, Want { to, ..WANT }, &|| {}, &stop);
            println!("{got:#?}");
            assert_eq!(got.failed, []);
        }
    }

    #[test]
    fn big_pictures_wait_for_each_other() {
        let room = Room {
            used: Mutex::new(0),
            freed: Condvar::new(),
        };
        let one = room.take(PIXELS * 2);
        std::thread::scope(|s| {
            let two = s.spawn(|| drop(room.take(10)));
            std::thread::sleep(std::time::Duration::from_millis(30));
            assert!(!two.is_finished());
            drop(one);
        });
        assert_eq!(*room.used.lock().unwrap(), 0);
    }
}
