//! Sound and video files made into other types, by ffmpeg's libraries (feature `libav`): copied
//! as they are where the new type takes them, else decoded and encoded again.

use std::path::Path;
use std::sync::atomic::AtomicBool;

/// The types made.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum To {
    Mp4,
    /// AAC sound.
    M4a,
    Mp3,
    Flac,
    /// Apple Lossless, in an M4A.
    Alac,
    Wav,
}

impl To {
    pub fn ext(self) -> &'static str {
        match self {
            To::Mp4 => "mp4",
            To::M4a | To::Alac => "m4a",
            To::Mp3 => "mp3",
            To::Flac => "flac",
            To::Wav => "wav",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            To::Mp4 => "MP4",
            To::M4a => "M4A",
            To::Mp3 => "MP3",
            To::Flac => "FLAC",
            To::Alac => "Apple Lossless",
            To::Wav => "WAV",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Quality {
    Smaller,
    Good,
    Best,
}

/// How a video's picture goes into an MP4.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Picture {
    /// Not converted: quick, and nothing is lost.
    AsItIs,
    /// H.264, its shorter side no longer than this.
    H264 { side: Option<u32> },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Want {
    pub to: To,
    pub picture: Picture,
    pub quality: Quality,
}

/// What a file made has less of than its original.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Made {
    /// Subtitles the new type can't hold were left out.
    pub without_subtitles: bool,
}

/// Whether anything can be made here.
pub fn available() -> bool {
    super::decode::in_process()
}

/// Whether MP3s can be made: the Mac's ffmpeg has no encoder for them.
pub fn has_mp3() -> bool {
    #[cfg(feature = "libav")]
    {
        super::libav::has_mp3()
    }
    #[cfg(not(feature = "libav"))]
    {
        false
    }
}

/// Whether the computer has an H.264 encoder of its own to use. Slow the first time: it's tried.
pub fn has_h264() -> bool {
    #[cfg(feature = "libav")]
    {
        super::libav::video_encoder().is_some()
    }
    #[cfg(not(feature = "libav"))]
    {
        false
    }
}

/// Makes `out`, a file on the computer, from what's at `input` (`decode::input`), telling `far`
/// how far it is from 0 to 1. None when `stop` was set; `out` is then only a part, as after an
/// error.
pub fn make(
    input: &str,
    out: &Path,
    want: Want,
    far: &dyn Fn(f64),
    stop: &AtomicBool,
) -> Result<Option<Made>, String> {
    #[cfg(feature = "libav")]
    {
        super::libav::make(input, out, want, far, stop)
    }
    #[cfg(not(feature = "libav"))]
    {
        let _ = (input, out, want, far, stop);
        Err(super::NO_FFMPEG.into())
    }
}
