//! Decoding with ffmpeg for a UI that draws the frames and plays the sound itself (the GPUI app;
//! the web view gets an MP4 from `serve` instead): what's in a file, its pictures as raw BGRA
//! frames at a fixed rate, and its sound as 16-bit stereo samples, each from any second on.

use super::{probe, serve, tools, NO_FFMPEG};
use crate::device::Device;
use crate::platform;
use std::process::{Child, Stdio};
use std::sync::Arc;

/// Frames a second the pictures come at.
pub const FPS: u32 = 30;
/// The sound's samples a second, and channels.
pub const RATE: u32 = 48_000;
pub const CHANNELS: u16 = 2;

/// What ffmpeg finds in a file.
#[derive(Clone, Debug, Default)]
pub struct Info {
    /// Seconds; 0 when it isn't known.
    pub duration: f64,
    /// The picture's size, when it has moving pictures (not only a cover).
    pub size: Option<(u32, u32)>,
    pub sound: bool,
}

/// What ffmpeg reads the file as: its path on the computer, else an address of `serve`'s that
/// reads it from the phone or server.
pub fn input(dev: Arc<Device>, path: &str, size: u64, on_computer: bool) -> Result<String, String> {
    let input = if on_computer {
        serve::Input::File(platform::native(path))
    } else {
        serve::Input::Device(dev, path.to_string(), size)
    };
    Ok(serve::server()?.add_input(input).1)
}

/// The address ffmpeg reads `len` bytes from `at` of the file at `path` on `dev` at (a file stored
/// as it is in a ZIP), as one file of its own.
pub fn input_part(dev: Arc<Device>, path: &str, at: u64, len: u64) -> Result<String, String> {
    let input = serve::Input::Part(dev, path.to_string(), at, len);
    Ok(serve::server()?.add_input(input).1)
}

/// What's in `input`. Slow: it runs ffprobe.
pub fn info(input: &str) -> Result<Info, String> {
    let p = probe(input)?;
    let duration = p
        .format
        .duration
        .as_deref()
        .and_then(|d| d.parse::<f64>().ok())
        .unwrap_or(0.0);
    let video = p
        .streams
        .iter()
        .find(|s| s.codec_type == "video" && s.disposition.attached_pic == 0);
    Ok(Info {
        duration,
        size: video.and_then(|s| Some((s.width?, s.height?))),
        sound: p.streams.iter().any(|s| s.codec_type == "audio"),
    })
}

/// The size to draw a `w`×`h` picture at, to fit within `max_w`×`max_h` and keep its shape,
/// even numbers (as ffmpeg's scaler wants).
pub fn fit(w: u32, h: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    let s = (max_w as f64 / w.max(1) as f64)
        .min(max_h as f64 / h.max(1) as f64)
        .min(1.0);
    let even = |v: f64| ((v as u32).max(2) / 2) * 2;
    (even(w as f64 * s), even(h as f64 * s))
}

/// ffmpeg giving `input`'s pictures from `at` seconds on, `w`×`h` BGRA frames at `FPS`, on its
/// standard output (`w * h * 4` bytes each). Stop it by killing it.
pub fn frames(input: &str, at: f64, w: u32, h: u32) -> Result<Child, String> {
    let t = tools().ok_or(NO_FFMPEG)?;
    platform::command(&t.ffmpeg)
        .args(["-v", "error", "-nostdin"])
        .args(["-ss", &format!("{at:.3}")])
        .arg("-i")
        .arg(input)
        .args(["-map", "0:v:0", "-an", "-sn"])
        .args(["-vf", &format!("scale={w}:{h},fps={FPS}")])
        .args(["-pix_fmt", "bgra", "-f", "rawvideo", "pipe:1"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Can't start ffmpeg: {e}"))
}

/// ffmpeg's arguments for one picture of `input` at `at` seconds, `w`×`h` BGRA, on its standard
/// output.
fn still_args(input: &str, at: f64, w: u32, h: u32) -> Vec<String> {
    let mut a: Vec<String> = ["-v", "error", "-nostdin", "-ss"].map(String::from).into();
    a.push(format!("{at:.3}"));
    a.extend(["-i", input, "-map", "0:v:0", "-an", "-sn", "-frames:v", "1"].map(String::from));
    a.extend(["-vf".into(), format!("scale={w}:{h}")]);
    a.extend(["-pix_fmt", "bgra", "-f", "rawvideo", "pipe:1"].map(String::from));
    a
}

/// One picture of `input` at `at` seconds: `w * h * 4` BGRA bytes (a seek bar's preview, or a
/// frame while it's dragged). Slow: it runs ffmpeg and waits for it.
pub fn still(input: &str, at: f64, w: u32, h: u32) -> Result<Vec<u8>, String> {
    let t = tools().ok_or(NO_FFMPEG)?;
    let out = platform::command(&t.ffmpeg)
        .args(still_args(input, at, w, h))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .map_err(|e| format!("Can't start ffmpeg: {e}"))?;
    if out.stdout.len() != (w * h * 4) as usize {
        return Err("There's no picture there.".into());
    }
    Ok(out.stdout)
}

/// ffmpeg giving `input`'s sound from `at` seconds on, as 16-bit little-endian samples, `RATE` a
/// second, `CHANNELS` interleaved, on its standard output. Stop it by killing it.
pub fn sound(input: &str, at: f64) -> Result<Child, String> {
    let t = tools().ok_or(NO_FFMPEG)?;
    platform::command(&t.ffmpeg)
        .args(["-v", "error", "-nostdin"])
        .args(["-ss", &format!("{at:.3}")])
        .arg("-i")
        .arg(input)
        .args(["-map", "0:a:0", "-vn", "-sn"])
        .args(["-ac", &CHANNELS.to_string(), "-ar", &RATE.to_string()])
        .args(["-f", "s16le", "pipe:1"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Can't start ffmpeg: {e}"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn pictures_fit_and_keep_their_shape() {
        assert_eq!(super::fit(1920, 1080, 960, 960), (960, 540));
        assert_eq!(super::fit(640, 480, 1920, 1080), (640, 480));
        assert_eq!(super::fit(1081, 1921, 500, 500), (280, 500));
    }

    #[test]
    fn a_still_asks_for_one_frame_at_the_second() {
        let a = super::still_args("in.mp4", 12.5, 160, 90);
        let at = a.iter().position(|x| x == "-ss").unwrap();
        assert_eq!(a[at + 1], "12.500");
        // The seek comes before the input, so ffmpeg jumps instead of reading up to it.
        assert!(at < a.iter().position(|x| x == "-i").unwrap());
        let n = a.iter().position(|x| x == "-frames:v").unwrap();
        assert_eq!(a[n + 1], "1");
        assert!(a.contains(&"scale=160:90".to_string()));
        assert_eq!(a.last().unwrap(), "pipe:1");
    }
}
