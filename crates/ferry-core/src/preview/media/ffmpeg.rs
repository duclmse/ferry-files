//! Videos and sounds, and HEIF photos, decoded with ffmpeg (`decode`): by ffmpeg's libraries in
//! this program with the `libav` feature, else by the ffmpeg and ffprobe programs.
//!
//! The app carries an LGPL build of ffmpeg (`scripts/ferry.sh libs`), in a folder of its own; one
//! on the PATH is used when it isn't there. ffmpeg reads a file on the computer itself, and one on
//! a phone or server through `serve`.

use serde::Deserialize;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::OnceLock;

use crate::platform;

pub mod decode;
#[cfg(feature = "libav")]
mod libav;
pub mod make;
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
    // The repo's libs folder (scripts/ferry.sh libs), for debug builds run from the tree.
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
}

#[derive(Deserialize, Debug, Default, Clone)]
struct Stream {
    index: usize,
    #[serde(default)]
    codec_type: String,
    #[serde(default)]
    codec_name: String,
    width: Option<u32>,
    height: Option<u32>,
    #[serde(default)]
    disposition: Disposition,
    /// Its language and title, when the file gives them.
    #[serde(default)]
    tags: std::collections::HashMap<String, String>,
}

#[derive(Deserialize, Debug, Default, Clone)]
struct Disposition {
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
