//! Videos and sounds converted, one after another: each goes beside the one it's made from,
//! never over a file. ffmpeg writes it in the temporary folder first, so a file half made is
//! never beside the original.

use super::{Converted, beside};
use crate::device::{Device, Entry, TempFile};
use crate::preview::media::ffmpeg::{decode, make};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

pub use crate::preview::media::ffmpeg::make::{
    Picture, Quality, To, Want, available, has_h264, has_mp3,
};

/// Converts `files`, telling `far` how far all of it is, from 0 to 1. A file that can't be is
/// told of and the others go on; `stop` ends the one it's on, and those made stay.
pub fn all(
    dev: &Arc<Device>,
    files: &[Entry],
    want: Want,
    far: &dyn Fn(f64),
    stop: &AtomicBool,
) -> Converted {
    let mut all = Converted::default();
    // A file counts for its size: a film among clips is most of the work.
    let total: f64 = files.iter().map(|e| e.size.max(1) as f64).sum();
    let mut before = 0.0;
    for e in files {
        let size = e.size.max(1) as f64;
        let part = |f: f64| far((before + f * size) / total);
        match one(dev, e, want, &part, stop) {
            Ok(Some((path, made))) => {
                all.made.push(path);
                all.without_subtitles += usize::from(made.without_subtitles);
            }
            Ok(None) => {
                all.stopped = true;
                return all;
            }
            Err(why) => all.failed.push((e.name.clone(), why)),
        }
        before += size;
        far(before / total);
    }
    all
}

/// Converts the file `e`; its new path, or None when stopped before it was written.
fn one(
    dev: &Arc<Device>,
    e: &Entry,
    want: Want,
    far: &dyn Fn(f64),
    stop: &AtomicBool,
) -> Result<Option<(String, make::Made)>, String> {
    if e.dir {
        return Err("It's a folder.".into());
    }
    if stop.load(Ordering::Relaxed) {
        return Ok(None);
    }
    let here = dev.kind() == "pc" && !crate::inside::is_inside(&e.path);
    let input = decode::input(dev.clone(), &e.path, e.size, here)?;
    let tmp = TempFile::new();
    let made = make::make(&input, &tmp.0, want, far, stop)?;
    let Some(made) = made.filter(|_| !stop.load(Ordering::Relaxed)) else {
        return Ok(None);
    };
    let path = beside(dev, e, want.to.ext())?;
    // `create`: never over a file made there meanwhile.
    dev.write_from(&path, &tmp.0, None, true)
        .map_err(|e| e.to_string())?;
    Ok(Some((path, made)))
}

#[cfg(all(test, feature = "libav"))]
mod tests;
