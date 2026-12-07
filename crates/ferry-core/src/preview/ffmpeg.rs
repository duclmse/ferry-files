//! Playing videos and sounds the web view can't play itself (MKV, AVI, WMV, WMA, AIFF…), with
//! ffmpeg. ffmpeg repackages them as fragmented MP4, which the player feeds to the web view
//! (Media Source Extensions, `app/video/feed.rs`) a piece at a time as it comes. A stream the
//! web view can decode (H.264 and AAC in an MKV, say) is only copied across, which is quick and
//! light; one it can't is converted, by the computer's video hardware when ffmpeg can use it.
//!
//! The app carries an LGPL build of ffmpeg (`scripts/fetch-ffmpeg.sh`), in a folder of its own;
//! one on the PATH is used when it isn't there. ffmpeg reads a file on the computer itself, and
//! one on a phone or server through `serve`, which also sends ffmpeg's output to the player.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::OnceLock;

use crate::platform;

pub mod decode;
#[cfg(feature = "libav")]
mod libav;
pub mod serve;

/// What ffmpeg's tools are called.
const EXE: &str = std::env::consts::EXE_SUFFIX;

/// The ffmpeg and ffprobe programs found.
pub struct Tools {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
}

/// The folders an ffmpeg of the app's may be in, its `bin` (programs) and `lib` (libraries)
/// inside: the bundle's `ffmpeg` folder (next to the app on Windows, in its resources on macOS
/// and Linux), then the source tree's `libs/ffmpeg` for a debug build.
fn roots() -> Vec<PathBuf> {
    let mut out = vec![];
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(PathBuf::from))
    {
        #[cfg(target_os = "macos")]
        out.push(dir.join("../Resources/ffmpeg"));
        #[cfg(all(unix, not(target_os = "macos")))]
        out.push(dir.join("../lib/Ferry Files/ffmpeg"));
        out.push(dir.join("ffmpeg"));
    }
    // The repo's libs folder (scripts/fetch-ffmpeg.sh), for debug builds run from the tree.
    #[cfg(debug_assertions)]
    out.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../libs/ffmpeg"));
    out
}

/// Folders an ffmpeg program may be in, the app's own first.
fn dirs() -> Vec<PathBuf> {
    roots().into_iter().map(|r| r.join("bin")).collect()
}

fn runs(exe: &std::path::Path) -> bool {
    platform::command(exe)
        .arg("-version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// ffmpeg and ffprobe, or None when neither the app's nor one on the PATH runs. Looked for once.
pub fn tools() -> Option<&'static Tools> {
    static TOOLS: OnceLock<Option<Tools>> = OnceLock::new();
    TOOLS
        .get_or_init(|| {
            let named = |dir: Option<&PathBuf>| {
                let at = |n: &str| match dir {
                    Some(d) => d.join(format!("{n}{EXE}")),
                    None => PathBuf::from(format!("{n}{EXE}")),
                };
                Tools {
                    ffmpeg: at("ffmpeg"),
                    ffprobe: at("ffprobe"),
                }
            };
            dirs()
                .iter()
                .map(Some)
                .chain([None])
                .map(named)
                .find(|t| runs(&t.ffprobe) && runs(&t.ffmpeg))
        })
        .as_ref()
}

/// Whether videos, sounds and HEIF photos can be decoded: by ffmpeg's libraries in the app
/// (`decode::in_process`), else by the ffmpeg program (`tools`).
pub fn available() -> bool {
    decode::in_process() || tools().is_some()
}

pub const NO_FFMPEG: &str =
    "Can't play this kind of file: ffmpeg isn't there. Reinstall Ferry Files, or install ffmpeg.";

// ---- What's in the file ----

#[derive(Deserialize, Debug, Default)]
struct Probe {
    #[serde(default)]
    streams: Vec<Stream>,
    #[serde(default)]
    format: Format,
}

#[derive(Deserialize, Debug, Default)]
struct Format {
    duration: Option<String>,
    start_time: Option<String>,
}

#[derive(Deserialize, Debug, Default, Clone)]
struct Stream {
    index: usize,
    #[serde(default)]
    codec_type: String,
    #[serde(default)]
    codec_name: String,
    profile: Option<String>,
    level: Option<i64>,
    width: Option<u32>,
    height: Option<u32>,
    pix_fmt: Option<String>,
    #[serde(default)]
    disposition: Disposition,
    /// Its language and title, when the file gives them.
    #[serde(default)]
    tags: std::collections::HashMap<String, String>,
}

#[derive(Deserialize, Debug, Default, Clone)]
struct Disposition {
    #[serde(default)]
    default: u8,
    #[serde(default)]
    attached_pic: u8,
}

fn probe(input: &str) -> Result<Probe, String> {
    let t = tools().ok_or(NO_FFMPEG)?;
    let out = platform::command(&t.ffprobe)
        .args([
            "-v",
            "error",
            "-of",
            "json",
            "-show_streams",
            "-show_format",
        ])
        .arg(input)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Couldn't run ffprobe: {e}"))?;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr);
        let why = why.lines().last().unwrap_or("").trim();
        return Err(format!("ffmpeg can't read this file. {why}")
            .trim()
            .to_string());
    }
    serde_json::from_slice(&out.stdout).map_err(|e| format!("ffprobe said something odd: {e}"))
}

// ---- What to do with each stream ----

/// How a stream goes into the MP4.
#[derive(Debug, Clone, PartialEq)]
enum Out {
    /// Copied as it is.
    Copy,
    /// Converted with this encoder.
    Encode(&'static Encoder),
}

/// What ffmpeg is asked to make: the streams taken (by index) and how, and the MP4's type with
/// its codecs, for the player to check the web view can play it.
#[derive(Debug, Clone)]
pub struct Plan {
    video: Option<(usize, Out)>,
    audio: Option<(usize, Out)>,
    pub mime: String,
    pub duration: f64,
    /// The file's first time: the player's 0 s is this far into it.
    start_time: f64,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

impl Plan {
    pub fn converts(&self) -> bool {
        [&self.video, &self.audio]
            .iter()
            .any(|s| matches!(s, Some((_, Out::Encode(_)))))
    }
}

/// An encoder to convert with, and how.
#[derive(Debug, PartialEq)]
pub struct Encoder {
    name: &'static str,
    /// The codec in the MP4's type (`mime`).
    codec: &'static str,
    args: &'static [&'static str],
    /// The pixel format it takes: video hardware wants NV12.
    pix: &'static str,
}

/// Encoders to try for video, in order: the computer's video hardware first, as it leaves the
/// processor free, then software. The app's LGPL ffmpeg has no libx264; an ffmpeg on the PATH
/// may.
const VIDEO_ENCODERS: &[Encoder] = &[
    #[cfg(target_os = "macos")]
    Encoder {
        name: "h264_videotoolbox",
        codec: "avc1.640028",
        args: &["-b:v", "8M", "-realtime", "1"],
        pix: "nv12",
    },
    Encoder {
        name: "h264_nvenc",
        codec: "avc1.640028",
        args: &["-preset", "p3", "-rc", "vbr", "-cq", "23"],
        pix: "nv12",
    },
    Encoder {
        name: "h264_qsv",
        codec: "avc1.640028",
        args: &["-preset", "faster", "-global_quality", "23"],
        pix: "nv12",
    },
    Encoder {
        name: "h264_amf",
        codec: "avc1.640028",
        args: &[
            "-quality", "speed", "-rc", "cqp", "-qp_i", "22", "-qp_p", "24",
        ],
        pix: "nv12",
    },
    #[cfg(windows)]
    Encoder {
        name: "h264_mf",
        codec: "avc1.640028",
        args: &["-b:v", "8M", "-hw_encoding", "1"],
        pix: "nv12",
    },
    Encoder {
        name: "libx264",
        codec: "avc1.640028",
        args: &["-preset", "veryfast", "-crf", "21"],
        pix: "yuv420p",
    },
    Encoder {
        name: "libopenh264",
        codec: "avc1.640028",
        args: &["-b:v", "8M"],
        pix: "yuv420p",
    },
    Encoder {
        name: "libvpx-vp9",
        codec: "vp09.00.40.08",
        args: &[
            "-deadline",
            "realtime",
            "-cpu-used",
            "8",
            "-row-mt",
            "1",
            "-b:v",
            "6M",
        ],
        pix: "yuv420p",
    },
];

const AAC: Encoder = Encoder {
    name: "aac",
    codec: "mp4a.40.2",
    args: &["-b:a", "192k"],
    pix: "",
};

/// Whether `e` works here: listed is not enough, as a hardware encoder needs the hardware.
/// Tried on a fifth of a second of a made-up picture.
fn encoder_works(e: &Encoder) -> bool {
    let Some(t) = tools() else { return false };
    platform::command(&t.ffmpeg)
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=c=gray:s=320x240:d=0.2",
        ])
        .args(["-pix_fmt", e.pix, "-c:v", e.name])
        .args(e.args)
        .args(["-f", "null", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// The first video encoder that works here, found once.
fn video_encoder() -> Option<&'static Encoder> {
    static FOUND: OnceLock<Option<&'static Encoder>> = OnceLock::new();
    *FOUND.get_or_init(|| {
        let found = VIDEO_ENCODERS.iter().find(|e| encoder_works(e));
        tracing_note(found.map_or("none", |e| e.name));
        found
    })
}

fn tracing_note(name: &str) {
    eprintln!("ffmpeg: converting video with {name}");
}

/// The codec in an MP4's type for a stream copied as it is, when the web view can play it
/// (`can` names the codecs it can: h264, hevc, vp9, av1, aac, mp3, opus, flac, ac3, eac3).
fn copied_codec(s: &Stream, can: &[String]) -> Option<String> {
    let can = |c: &str| can.iter().any(|x| x == c);
    let name = s.codec_name.as_str();
    if !can(name) {
        return None;
    }
    let level = s.level.unwrap_or(0).clamp(0, 255);
    let profile = s.profile.as_deref().unwrap_or("");
    // 4:2:0 at 8 bits is what web views decode; others are converted.
    let eight_bit = matches!(s.pix_fmt.as_deref(), None | Some("yuv420p" | "yuvj420p"));
    match name {
        "h264" => {
            let p = match profile {
                "Baseline" | "Constrained Baseline" => "42E0",
                "Main" => "4D40",
                "High" => "6400",
                _ => return None,
            };
            eight_bit.then(|| format!("avc1.{p}{:02X}", level.max(10)))
        }
        "hevc" => match profile {
            "Main" if eight_bit => Some(format!("hvc1.1.6.L{}.B0", level.max(30))),
            "Main 10" => Some(format!("hvc1.2.4.L{}.B0", level.max(30))),
            _ => None,
        },
        "vp9" => (profile == "Profile 0").then(|| "vp09.00.40.08".to_string()),
        "av1" => (profile == "Main").then(|| "av01.0.08M.08".to_string()),
        "aac" => Some(
            if profile == "HE-AAC" {
                "mp4a.40.5"
            } else {
                "mp4a.40.2"
            }
            .to_string(),
        ),
        "mp3" => Some("mp4a.69".into()),
        "opus" => Some("opus".into()),
        "flac" => Some("flac".into()),
        "ac3" => Some("ac-3".into()),
        "eac3" => Some("ec-3".into()),
        _ => None,
    }
}

/// Picks the streams to play (the default video and sound, not cover pictures) and how each goes
/// into the MP4. With `convert`, every stream is converted: the web view turned down the copy.
fn plan(p: &Probe, can: &[String], convert: bool) -> Result<Plan, String> {
    let pick = |kind: &str| {
        let all: Vec<&Stream> = p
            .streams
            .iter()
            .filter(|s| s.codec_type == kind && s.disposition.attached_pic == 0)
            .collect();
        all.iter()
            .find(|s| s.disposition.default == 1)
            .or(all.first())
            .map(|s| (*s).clone())
    };
    let (v, a) = (pick("video"), pick("audio"));
    if v.is_none() && a.is_none() {
        return Err("There's no picture or sound in this file to play.".into());
    }
    let mut codecs = vec![];
    let video = match &v {
        None => None,
        Some(s) => {
            let out = match copied_codec(s, can).filter(|_| !convert) {
                Some(c) => {
                    codecs.push(c);
                    Out::Copy
                }
                None => {
                    let e = video_encoder().ok_or(
                        "Can't convert this video: none of ffmpeg's video encoders work here.",
                    )?;
                    codecs.push(e.codec.to_string());
                    Out::Encode(e)
                }
            };
            Some((s.index, out))
        }
    };
    let audio = a.as_ref().map(|s| {
        let out = match copied_codec(s, can).filter(|_| !convert) {
            Some(c) => {
                codecs.push(c);
                Out::Copy
            }
            None => {
                codecs.push(AAC.codec.to_string());
                Out::Encode(&AAC)
            }
        };
        (s.index, out)
    });
    let kind = if video.is_some() { "video" } else { "audio" };
    Ok(Plan {
        video,
        audio,
        mime: format!("{kind}/mp4; codecs=\"{}\"", codecs.join(",")),
        duration: p
            .format
            .duration
            .as_deref()
            .and_then(|d| d.parse().ok())
            .unwrap_or(0.0),
        start_time: p
            .format
            .start_time
            .as_deref()
            .and_then(|d| d.parse().ok())
            .unwrap_or(0.0),
        width: v.as_ref().and_then(|s| s.width),
        height: v.as_ref().and_then(|s| s.height),
    })
}

/// Where in the player's time an MP4 made from `at` seconds on starts. ffmpeg's MP4 starts at 0
/// whatever the time it was made from, so the player is told (`X-Start`) and moves it there.
/// Converted, it starts at `at`; copied, at the key frame before it, which ffprobe finds as
/// ffmpeg does.
fn start_of(plan: &Plan, input: &str, at: f64) -> f64 {
    let Some((i, Out::Copy)) = &plan.video else {
        return at;
    };
    if at <= 0.0 {
        return 0.0;
    }
    let Some(t) = tools() else { return at };
    let out = platform::command(&t.ffprobe)
        .args(["-v", "error", "-select_streams", &i.to_string()])
        .args([
            "-read_intervals",
            &format!("{:.3}%+#1", plan.start_time + at),
        ])
        .args(["-show_entries", "packet=pts_time", "-of", "csv=p=0"])
        .arg(input)
        .stdin(Stdio::null())
        .output();
    out.ok()
        .and_then(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .find_map(|l| l.trim().trim_end_matches(',').parse::<f64>().ok())
        })
        .map(|k| (k - plan.start_time).clamp(0.0, at))
        .unwrap_or(at)
}

/// ffmpeg's arguments for `plan` from `at` seconds into `input`: fragmented MP4 on its output.
fn args(plan: &Plan, input: &str, at: f64) -> Vec<String> {
    let mut a: Vec<String> = ["-hide_banner", "-v", "error", "-nostdin"]
        .map(String::from)
        .to_vec();
    if at > 0.0 {
        a.extend(["-ss".into(), format!("{at:.3}")]);
    }
    a.push("-i".into());
    a.push(input.into());
    if let Some((i, out)) = &plan.video {
        a.extend(["-map".into(), format!("0:{i}")]);
        match out {
            Out::Copy => {
                a.extend(["-c:v", "copy"].map(String::from));
                // Safari wants HEVC tagged hvc1.
                a.extend(
                    ["-tag:v", "hvc1"]
                        .map(String::from)
                        .into_iter()
                        .filter(|_| plan.mime.contains("hvc1")),
                );
            }
            Out::Encode(e) => {
                a.extend([
                    "-vf".into(),
                    format!("scale=-2:'min(1080,ih)',format={}", e.pix),
                    "-c:v".into(),
                    e.name.into(),
                ]);
                a.extend(e.args.iter().map(|s| s.to_string()));
                // A key frame every 2 s: the MP4 is cut in pieces at them, and the player can
                // start on any of them.
                a.extend(["-force_key_frames", "expr:gte(t,n_forced*2)"].map(String::from));
            }
        }
    }
    if let Some((i, out)) = &plan.audio {
        a.extend(["-map".into(), format!("0:{i}")]);
        match out {
            Out::Copy => a.extend(["-c:a", "copy"].map(String::from)),
            Out::Encode(e) => {
                a.extend(["-c:a".into(), e.name.into(), "-ac".into(), "2".into()]);
                a.extend(e.args.iter().map(|s| s.to_string()));
            }
        }
    }
    a.extend(
        [
            "-sn",
            "-dn",
            "-map_metadata",
            "-1",
            "-f",
            "mp4",
            "-movflags",
            "frag_keyframe+empty_moov+default_base_moof",
            "-frag_duration",
            "2000000",
            "pipe:1",
        ]
        .map(String::from),
    );
    a
}

// ---- The command ----

/// A file ready to play through ffmpeg: `url` gives its MP4 from `?t=` seconds on.
#[derive(Serialize)]
pub struct Opened {
    url: String,
    mime: String,
    duration: f64,
    width: Option<u32>,
    height: Option<u32>,
    /// It's converted (not only repackaged), which takes more of the processor.
    converts: bool,
}

#[cfg(test)]
#[path = "ffmpeg_tests.rs"]
mod tests;

/// Gets `input` ready to play through ffmpeg, and says where the player reads it. `can`: the
/// codecs the player can play (`copied_codec`). `convert`: convert even what could be copied, as
/// the player turned down the copy. Slow (it runs ffprobe): not on the UI thread.
pub fn open(input: serve::Input, can: &[String], convert: bool) -> Result<Opened, String> {
    tools().ok_or(NO_FFMPEG)?;
    let server = serve::server()?;
    let (token, input_url) = server.add_input(input);
    let p = probe(&input_url)?;
    let plan = plan(&p, can, convert)?;
    let url = server.add_output(&token, plan.clone());
    Ok(Opened {
        url,
        mime: plan.mime.clone(),
        duration: plan.duration,
        width: plan.width,
        height: plan.height,
        converts: plan.converts(),
    })
}
