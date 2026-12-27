//! Pasting: which of what's on the clipboard Paste takes, and a picture or text on it made a new
//! file.

use crate::device::{self, Device};
use chrono::{DateTime, Local};
use std::io::Cursor;

/// What the system clipboard holds.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Held {
    /// Files copied in Finder or File Explorer, as app paths.
    pub files: Vec<String>,
    /// A picture, told apart from others by this number.
    pub picture: Option<u64>,
    pub text: Option<String>,
}

/// What Paste takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Taken {
    /// The files copied in Finder.
    Files,
    /// The files copied or cut in Ferry.
    Own,
    Picture,
    Text,
}

/// What Paste takes of what's on the clipboard `now`: what was copied last. `wrote` is what it
/// held once Ferry's own Copy was done (the files, or for files on a phone their names as text),
/// and `own` whether there's something copied in Ferry.
pub fn taken(now: &Held, wrote: &Held, own: bool) -> Option<Taken> {
    // Windows' clipboard ends lines its own way.
    let same = |a: &str, b: &str| a.replace("\r\n", "\n") == b.replace("\r\n", "\n");
    if !now.files.is_empty() {
        if now.files != wrote.files {
            return Some(Taken::Files);
        }
    } else if now.picture.is_some() && now.picture != wrote.picture {
        return Some(Taken::Picture);
    } else if let Some(t) = now.text.as_deref().filter(|t| !t.trim().is_empty())
        && !wrote.text.as_deref().is_some_and(|w| same(t, w))
    {
        return Some(Taken::Text);
    }
    own.then_some(Taken::Own)
}

/// What's made a file.
pub enum Pasted {
    /// A picture's bytes, in the format whose extension this is ("png", "tiff").
    Picture(Vec<u8>, &'static str),
    Text(String),
}

/// Makes a file of `what` in the folder `dir`, named after the time it is `now`, and gives its
/// path. A picture stays as it is when it's of a kind that's opened everywhere, and is made a PNG
/// otherwise (macOS gives screenshots as TIFF too).
pub fn save(d: &Device, dir: &str, what: Pasted, now: DateTime<Local>) -> Result<String, String> {
    let at = now.format("%Y-%m-%d at %H.%M");
    let (name, data) = match what {
        Pasted::Text(t) => (format!("Pasted text {at}.txt"), t.into_bytes()),
        Pasted::Picture(data, ext) => {
            let (data, ext) = usable(data, ext)?;
            (format!("Pasted picture {at}.{ext}"), data)
        }
    };
    let taken = d
        .stat(&device::join(dir, &name))
        .map_err(|e| e.to_string())?;
    let name = match taken {
        Some(_) => crate::transfer::free_name(d, dir, &name)?,
        None => name,
    };
    let path = device::join(dir, &name);
    // `create`: never over a file made there meanwhile.
    d.write(&path, &data, None, true)
        .map_err(|e| e.to_string())?;
    Ok(path)
}

/// A copied picture's bytes and extension: as they are when it's of a kind that's opened
/// everywhere, made a PNG otherwise.
pub fn usable(data: Vec<u8>, ext: &'static str) -> Result<(Vec<u8>, &'static str), String> {
    match ext {
        "jpg" | "jpeg" => Ok((data, "jpg")),
        "png" | "gif" | "webp" | "svg" => Ok((data, ext)),
        _ => Ok((as_png(&data)?, "png")),
    }
}

fn as_png(data: &[u8]) -> Result<Vec<u8>, String> {
    let bad = |e: image::ImageError| format!("Couldn't read the picture copied: {e}");
    let img = image::load_from_memory(data).map_err(bad)?;
    let mut out = Cursor::new(vec![]);
    img.write_to(&mut out, image::ImageFormat::Png)
        .map_err(bad)?;
    Ok(out.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn text(t: &str) -> Held {
        Held {
            text: Some(t.into()),
            ..Held::default()
        }
    }

    fn files(f: &[&str]) -> Held {
        Held {
            files: f.iter().map(|f| f.to_string()).collect(),
            ..Held::default()
        }
    }

    #[test]
    fn what_was_copied_last_is_pasted() {
        let none = Held::default();
        let picture = Held {
            picture: Some(7),
            ..Held::default()
        };
        assert_eq!(taken(&none, &none, false), None);
        assert_eq!(taken(&none, &none, true), Some(Taken::Own));
        // Copied in Ferry, on the computer; then something else elsewhere.
        let wrote = files(&["/a.txt"]);
        assert_eq!(taken(&wrote, &wrote, true), Some(Taken::Own));
        assert_eq!(taken(&files(&["/b.txt"]), &wrote, true), Some(Taken::Files));
        assert_eq!(taken(&picture, &wrote, true), Some(Taken::Picture));
        assert_eq!(taken(&text("hello"), &wrote, true), Some(Taken::Text));
        assert_eq!(taken(&text(" \n"), &wrote, false), None);
        // Finder puts the files' names there as text too.
        let named = Held {
            text: Some("b.txt".into()),
            ..files(&["/b.txt"])
        };
        assert_eq!(taken(&named, &none, false), Some(Taken::Files));
        // Copied in Ferry on a phone: their names are never made a file, even once a cut is used
        // up.
        let wrote = text("a.jpg\nb.jpg");
        assert_eq!(taken(&wrote, &wrote, true), Some(Taken::Own));
        assert_eq!(taken(&text("a.jpg\r\nb.jpg"), &wrote, false), None);
        assert_eq!(taken(&text("a.jpg"), &wrote, true), Some(Taken::Text));
    }

    #[test]
    fn a_picture_or_text_is_made_a_file_with_a_name_of_its_own() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = crate::platform::app_path(tmp.path());
        let d = Device::new(Box::new(crate::local::Local));
        let now = Local.with_ymd_and_hms(2026, 12, 25, 21, 33, 5).unwrap();
        let named = |p: String| device::basename(&p).to_string();

        let save = |w| save(&d, &dir, w, now).unwrap();
        let p = save(Pasted::Text("Xin chào\n".into()));
        assert_eq!(d.read(&p).unwrap().0, "Xin chào\n".as_bytes());
        assert_eq!(named(p), "Pasted text 2026-12-25 at 21.33.txt");
        let p = save(Pasted::Text("again".into()));
        assert_eq!(named(p), "Pasted text 2026-12-25 at 21.33 (2).txt");

        // A PNG stays as it was; a TIFF is made one.
        let img = image::RgbaImage::from_pixel(3, 2, image::Rgba([10, 20, 30, 128]));
        let made = |f| {
            let mut out = Cursor::new(vec![]);
            img.write_to(&mut out, f).unwrap();
            out.into_inner()
        };
        let png = made(image::ImageFormat::Png);
        let p = save(Pasted::Picture(png.clone(), "png"));
        assert_eq!(d.read(&p).unwrap().0, png);
        assert_eq!(named(p), "Pasted picture 2026-12-25 at 21.33.png");
        let p = save(Pasted::Picture(made(image::ImageFormat::Tiff), "tiff"));
        let got = image::load_from_memory(&d.read(&p).unwrap().0).unwrap();
        assert_eq!(got.to_rgba8(), img);
        assert_eq!(named(p), "Pasted picture 2026-12-25 at 21.33 (2).png");
        assert!(as_png(b"not a picture").is_err());
    }
}
