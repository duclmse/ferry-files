//! Decoding with ffmpeg for the player, which draws the frames and plays the sound itself: what's
//! in a file, its pictures as raw BGRA frames at a fixed rate, and its sound as 16-bit stereo
//! samples, each from any second on.

use super::{NO_FFMPEG, probe, serve, tools};
use crate::device::Device;
use crate::platform;
use std::io::Read;
use std::process::{Child, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;

/// Pictures or sound being decoded, read from `take_out` as they come; stopped when it's let go
/// of. An ffmpeg process's output, or (feature `libav`) a thread of this program's.
pub struct Decoding {
    out: Option<Out>,
    child: Option<Child>,
    stop: Option<Arc<AtomicBool>>,
}

/// Where the decoded bytes come from.
enum Out {
    Read(Box<dyn Read + Send>),
    /// Pieces from a thread of this program's: for the pictures, each a whole frame.
    Pieces(Receiver<Vec<u8>>),
}

impl Decoding {
    fn of_child(mut child: Child) -> Decoding {
        let out = child.stdout.take().map(|o| Out::Read(Box::new(o)));
        Decoding {
            out,
            child: Some(child),
            stop: None,
        }
    }

    /// Bytes sent on `rx` by a thread that stops once `stop` is set or `rx` is gone.
    #[cfg_attr(not(feature = "libav"), allow(dead_code))]
    pub(super) fn from_channel(rx: Receiver<Vec<u8>>, stop: Arc<AtomicBool>) -> Decoding {
        Decoding {
            out: Some(Out::Pieces(rx)),
            child: None,
            stop: Some(stop),
        }
    }

    /// The decoded bytes, to read on another thread; the first time only.
    pub fn take_out(&mut self) -> Option<Box<dyn Read + Send>> {
        Some(match self.out.take()? {
            Out::Read(r) => r,
            Out::Pieces(rx) => Box::new(Chunks {
                rx,
                now: Vec::new(),
                at: 0,
            }),
        })
    }

    /// The pictures, `size` bytes each, to take on another thread; the first time only. Those
    /// decoded here come as they were made, not copied again.
    pub fn take_frames(&mut self, size: usize) -> Option<Box<dyn Iterator<Item = Vec<u8>> + Send>> {
        Some(match self.out.take()? {
            Out::Pieces(rx) => Box::new(rx.into_iter().filter(move |p| p.len() == size)),
            Out::Read(mut r) => Box::new(std::iter::from_fn(move || {
                let mut frame = vec![0u8; size];
                r.read_exact(&mut frame).ok()?;
                Some(frame)
            })),
        })
    }
}

impl Drop for Decoding {
    fn drop(&mut self) {
        if let Some(stop) = &self.stop {
            stop.store(true, Ordering::Relaxed);
        }
        if let Some(c) = &mut self.child {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

/// The bytes a thread sends, read as one stream.
struct Chunks {
    rx: Receiver<Vec<u8>>,
    now: Vec<u8>,
    at: usize,
}

impl Read for Chunks {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        while self.at >= self.now.len() {
            match self.rx.recv() {
                Ok(next) => {
                    self.now = next;
                    self.at = 0;
                }
                Err(_) => return Ok(0),
            }
        }
        let n = buf.len().min(self.now.len() - self.at);
        buf[..n].copy_from_slice(&self.now[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

/// Whether pictures and sound are decoded in this program (ffmpeg's libraries, feature `libav`)
/// rather than by an ffmpeg process each.
pub fn in_process() -> bool {
    #[cfg(feature = "libav")]
    {
        super::libav::available()
    }
    #[cfg(not(feature = "libav"))]
    {
        false
    }
}

/// Lets go of the files kept open for decoding (feature `libav`): a player calls it as it closes,
/// so the file can be moved or deleted straight away.
pub fn let_go() {
    #[cfg(feature = "libav")]
    super::libav::let_go();
}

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
    /// The subtitles inside it that are text (pictures, as on DVDs and Blu-rays, can't be
    /// shown).
    pub subs: Vec<InnerSub>,
}

/// A subtitle stream inside a video.
#[derive(Clone, Debug, PartialEq)]
pub struct InnerSub {
    /// Its stream's number in the file.
    pub index: usize,
    /// What the menu calls it: its title and language, as the file gives them.
    pub name: String,
    /// Its language's code (`subs::lang_code`).
    pub lang: Option<String>,
}

/// Subtitle codecs that are text, which ffmpeg turns into WebVTT.
const TEXT_SUBS: &[&str] = &[
    "subrip",
    "srt",
    "ass",
    "ssa",
    "webvtt",
    "mov_text",
    "text",
    "microdvd",
    "subviewer",
    "subviewer1",
    "sami",
    "realtext",
    "mpl2",
    "pjs",
    "vplayer",
    "jacosub",
    "stl",
];

fn inner_subs(streams: &[super::Stream]) -> Vec<InnerSub> {
    streams
        .iter()
        .filter(|s| s.codec_type == "subtitle" && TEXT_SUBS.contains(&s.codec_name.as_str()))
        .enumerate()
        .map(|(n, s)| {
            let tag = |k: &str| s.tags.get(k).map(|v| v.trim()).filter(|v| !v.is_empty());
            let language = tag("language").filter(|l| *l != "und");
            let lang = language.and_then(crate::preview::media::subs::lang_code);
            let words = match (tag("title"), language) {
                (Some(t), Some(l)) if !t.to_lowercase().contains(&l.to_lowercase()) => {
                    format!("{t} ({l})")
                }
                (Some(t), _) => t.to_string(),
                (None, Some(l)) => l.to_string(),
                (None, None) => format!("{}", n + 1),
            };
            InnerSub {
                index: s.index,
                name: format!("In the video: {words}"),
                lang,
            }
        })
        .collect()
}

/// The subtitle stream `index` of `input`, as WebVTT: read by ffmpeg's libraries when they're
/// here, else by the ffmpeg program. Slow: the whole file is read, as a stream's subtitles are
/// spread through it.
pub fn sub_text(input: &str, index: usize) -> Result<String, String> {
    #[cfg(feature = "libav")]
    if let Some(cues) = super::libav::subtitles(input, index) {
        return Ok(crate::preview::media::subs::ass_to_vtt(&cues?));
    }
    let t = tools().ok_or(NO_FFMPEG)?;
    let out = platform::command(&t.ffmpeg)
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(input)
        .args([
            "-map",
            &format!("0:{index}"),
            "-vn",
            "-an",
            "-f",
            "webvtt",
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("Can't start ffmpeg: {e}"))?;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr);
        let why = why.lines().last().unwrap_or("").trim();
        return Err(format!("ffmpeg couldn't read them. {why}")
            .trim()
            .to_string());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// A picture's width, height and BGRA pixels.
pub type Picture = (u32, u32, Vec<u8>);

/// The picture of a still-image file (HEIC, HEIF, AVIF) at `input`, as ffmpeg's tool shows it.
/// `None` without ffmpeg's libraries (feature `libav`).
pub fn picture(input: &str) -> Option<Result<Picture, String>> {
    #[cfg(feature = "libav")]
    {
        super::libav::picture(input)
    }
    #[cfg(not(feature = "libav"))]
    {
        let _ = input;
        None
    }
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

/// What's in `input`. Slow: it opens the file with ffmpeg's libraries, else runs ffprobe.
pub fn info(input: &str) -> Result<Info, String> {
    #[cfg(feature = "libav")]
    if let Some(Ok((duration, streams))) = super::libav::streams(input) {
        return Ok(info_of(duration, &streams));
    }
    let p = probe(input)?;
    let duration = p
        .format
        .duration
        .as_deref()
        .and_then(|d| d.parse::<f64>().ok())
        .unwrap_or(0.0);
    Ok(info_of(duration, &p.streams))
}

fn info_of(duration: f64, streams: &[super::Stream]) -> Info {
    let video = streams
        .iter()
        .find(|s| s.codec_type == "video" && s.disposition.attached_pic == 0);
    Info {
        duration,
        size: video.and_then(|s| Some((s.width?, s.height?))),
        sound: streams.iter().any(|s| s.codec_type == "audio"),
        subs: inner_subs(streams),
    }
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

/// `input`'s pictures from `at` seconds on, `w`×`h` BGRA frames at `FPS` (`w * h * 4` bytes
/// each), decoded here or by an ffmpeg process.
pub fn frames(input: &str, at: f64, w: u32, h: u32) -> Result<Decoding, String> {
    #[cfg(feature = "libav")]
    if let Some(d) = super::libav::frames(input, at, w, h) {
        return Ok(d);
    }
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
        .map(Decoding::of_child)
        .map_err(|e| format!("Can't start ffmpeg: {e}"))
}

/// ffmpeg's arguments for one picture of `input` at `at` seconds, `w`×`h` BGRA, on its standard
/// output: the key frame at or before it. Only that frame is decoded, not every one from it
/// up to `at` (seconds of them where key frames are far apart): 115-180 ms a picture against
/// 160-820 ms, on 1080p H.264 and 4K HEVC with key frames 8 s apart.
fn still_args(input: &str, at: f64, w: u32, h: u32) -> Vec<String> {
    let mut a: Vec<String> = ["-v", "error", "-nostdin", "-noaccurate_seek"]
        .map(String::from)
        .into();
    a.extend(["-skip_frame", "nokey", "-ss"].map(String::from));
    a.push(format!("{at:.3}"));
    a.extend(["-i", input, "-map", "0:v:0", "-an", "-sn", "-frames:v", "1"].map(String::from));
    a.extend(["-vf".into(), format!("scale={w}:{h}")]);
    a.extend(["-pix_fmt", "bgra", "-f", "rawvideo", "pipe:1"].map(String::from));
    a
}

/// One picture of `input` near `at` seconds (its key frame at or before it): `w * h * 4` BGRA
/// bytes (a seek bar's preview, or a frame while it's dragged). Slow: it opens the file with
/// ffmpeg's libraries, else runs ffmpeg and waits for it.
pub fn still(input: &str, at: f64, w: u32, h: u32) -> Result<Vec<u8>, String> {
    #[cfg(feature = "libav")]
    if let Some(Ok(p)) = super::libav::still(input, at, w, h) {
        return Ok(p);
    }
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

/// `input`'s sound from `at` seconds on, as 16-bit little-endian samples, `RATE` a second,
/// `CHANNELS` interleaved, decoded here or by an ffmpeg process.
pub fn sound(input: &str, at: f64) -> Result<Decoding, String> {
    #[cfg(feature = "libav")]
    if let Some(d) = super::libav::sound(input, at) {
        return Ok(d);
    }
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
        .map(Decoding::of_child)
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
    fn text_subtitles_inside_are_named_by_title_and_language() {
        let sub =
            |index, codec: &str, tags: &[(&str, &str)]| crate::preview::media::ffmpeg::Stream {
                index,
                codec_type: "subtitle".into(),
                codec_name: codec.into(),
                tags: tags
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect(),
                ..Default::default()
            };
        let found = super::inner_subs(&[
            sub(2, "subrip", &[("language", "eng")]),
            sub(3, "hdmv_pgs_subtitle", &[("language", "fre")]),
            sub(4, "ass", &[("language", "vie"), ("title", "Signs")]),
            sub(5, "mov_text", &[("language", "und")]),
            sub(
                6,
                "subrip",
                &[("language", "eng"), ("title", "English SDH")],
            ),
        ]);
        let names: Vec<(usize, &str, Option<&str>)> = found
            .iter()
            .map(|s| (s.index, s.name.as_str(), s.lang.as_deref()))
            .collect();
        assert_eq!(
            names,
            [
                (2, "In the video: eng", Some("en")),
                (4, "In the video: Signs (vie)", Some("vi")),
                (5, "In the video: 3", None),
                (6, "In the video: English SDH", Some("en")),
            ]
        );
    }

    /// A short MKV with an English SRT and a Vietnamese ASS inside is read back: both are
    /// found and their lines come out as WebVTT. Needs ffmpeg; without it there's nothing to
    /// check.
    #[test]
    fn subtitles_inside_an_mkv_are_found_and_read() {
        let Some(t) = super::tools() else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let (srt, ass, mkv) = (
            dir.path().join("a.srt"),
            dir.path().join("b.ass"),
            dir.path().join("v.mkv"),
        );
        std::fs::write(&srt, "1\n00:00:00,200 --> 00:00:00,900\nHello there\n").unwrap();
        std::fs::write(
            &ass,
            "[Script Info]\nScriptType: v4.00+\n\n[V4+ Styles]\nFormat: Name, Fontname, Fontsize\nStyle: Default,Arial,20\n\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\nDialogue: 0,0:00:00.20,0:00:00.90,Default,,0,0,0,,Xin chào\n",
        )
        .unwrap();
        let made = crate::platform::command(&t.ffmpeg)
            .args([
                "-v",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "color=s=64x48:d=1",
            ])
            .arg("-i")
            .arg(&srt)
            .arg("-i")
            .arg(&ass)
            .args(["-map", "0", "-map", "1", "-map", "2", "-c:v", "mpeg4"])
            .args([
                "-metadata:s:s:0",
                "language=eng",
                "-metadata:s:s:1",
                "language=vie",
            ])
            .arg(&mkv)
            .status()
            .unwrap();
        assert!(made.success());
        let input = mkv.to_string_lossy().to_string();
        let info = super::info(&input).unwrap();
        let langs: Vec<Option<&str>> = info.subs.iter().map(|s| s.lang.as_deref()).collect();
        assert_eq!(langs, [Some("en"), Some("vi")]);
        let en = super::sub_text(&input, info.subs[0].index).unwrap();
        let vi = super::sub_text(&input, info.subs[1].index).unwrap();
        let line = |vtt: &str| {
            crate::preview::media::subs::at(&crate::preview::media::subs::cues(vtt), 0.5)
        };
        assert_eq!(line(&en), "Hello there");
        assert_eq!(line(&vi), "Xin chào");
        // A seek bar's picture comes from it too, whole.
        let still = super::still(&input, 0.5, 32, 24).unwrap();
        assert_eq!(still.len(), 32 * 24 * 4);
    }

    #[test]
    fn a_still_asks_for_one_frame_at_the_second() {
        let a = super::still_args("in.mp4", 12.5, 160, 90);
        let at = a.iter().position(|x| x == "-ss").unwrap();
        assert_eq!(a[at + 1], "12.500");
        // The seek comes before the input, so ffmpeg jumps instead of reading up to it, and
        // only key frames are decoded, from the one at or before it.
        let input = a.iter().position(|x| x == "-i").unwrap();
        assert!(at < input);
        let skip = a.iter().position(|x| x == "-skip_frame").unwrap();
        assert!(skip < input && a[skip + 1] == "nokey");
        assert!(a.iter().position(|x| x == "-noaccurate_seek").unwrap() < input);
        let n = a.iter().position(|x| x == "-frames:v").unwrap();
        assert_eq!(a[n + 1], "1");
        assert!(a.contains(&"scale=160:90".to_string()));
        assert_eq!(a.last().unwrap(), "pipe:1");
    }
}
