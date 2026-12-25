//! ffmpeg's libraries in this program (feature `libav`): what's in a file, its pictures and its
//! sound decoded here, not by an ffmpeg process each. The same LGPL libraries the app's ffmpeg
//! uses (`scripts/ferry.sh libs`) are loaded at runtime, as PDFium is, never linked in. A
//! phone's or server's file is read through `serve`'s pieces (`Input::read_at`), not over HTTP,
//! and a file is opened once for all its frames. `make` writes files too: copied or encoded.
//!
//! The bindings are written by hand for ffmpeg 9 (libavformat 63, libavcodec 63, libavutil 61,
//! libswscale 10, libswresample 7) and ffmpeg 8 (libavformat 62, libavcodec 62, libavutil 60,
//! libswscale 9, libswresample 6), and only libraries of exactly those versions are used: a
//! struct's fields can move between them. The fields read are at the offsets in `off`, measured
//! with `libav_offsets.c` from ffmpeg 8.1's headers on 64-bit Windows and macOS (those for
//! writing files on macOS alone) and from 9.1's on macOS, the same in both (none are `long`, so they are the same on 64-bit Linux), and each
//! function bound is declared the same in both. Run it again when adding another version.
//! Without the libraries, `decode` runs the ffmpeg program as before.

use super::Stream;
use super::decode::{CHANNELS, Decoding, FPS, Picture, RATE};
use super::serve::{self, Input};
use libloading::Library;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
mod picture;
pub(super) use picture::picture;
mod subtitles;
pub(super) use subtitles::subtitles;
mod sound;
pub(super) use sound::sound;
mod make;
pub(super) use make::{has_mp3, make, video_encoder};

type P = *mut c_void;

/// The libraries' major versions the bindings are written for, newest first: ffmpeg 9, then 8.
/// Each set is used whole, never one library of each.
const VERSIONS: [[(&str, u32); 5]; 2] = [
    [
        ("avutil", 61),
        ("swresample", 7),
        ("swscale", 10),
        ("avcodec", 63),
        ("avformat", 63),
    ],
    [
        ("avutil", 60),
        ("swresample", 6),
        ("swscale", 9),
        ("avcodec", 62),
        ("avformat", 62),
    ],
];

/// Where the fields read lie, in bytes (see the module's notes).
mod off {
    pub const FMT_PB: usize = 32;
    pub const FMT_NB_STREAMS: usize = 44;
    pub const FMT_STREAMS: usize = 48;
    pub const FMT_START_TIME: usize = 96;
    pub const FMT_DURATION: usize = 104;
    pub const ST_INDEX: usize = 8;
    pub const ST_CODECPAR: usize = 16;
    pub const ST_TIME_BASE: usize = 32;
    pub const ST_DISPOSITION: usize = 64;
    pub const ST_DISCARD: usize = 68;
    pub const ST_METADATA: usize = 80;
    pub const PAR_CODEC_TYPE: usize = 0;
    pub const PAR_CODEC_ID: usize = 4;
    pub const PAR_WIDTH: usize = 72;
    pub const PAR_HEIGHT: usize = 76;
    pub const PKT_PTS: usize = 8;
    pub const PKT_STREAM_INDEX: usize = 36;
    pub const FRAME_DATA: usize = 0;
    pub const FRAME_LINESIZE: usize = 64;
    pub const FRAME_EXTENDED_DATA: usize = 96;
    pub const FRAME_WIDTH: usize = 104;
    pub const FRAME_HEIGHT: usize = 108;
    pub const FRAME_NB_SAMPLES: usize = 112;
    pub const FRAME_FORMAT: usize = 116;
    pub const FRAME_PTS: usize = 136;
    pub const FRAME_SAMPLE_RATE: usize = 180;
    pub const FRAME_BEST_EFFORT_TIMESTAMP: usize = 304;
    pub const FRAME_CH_LAYOUT: usize = 384;
    pub const IO_BUFFER: usize = 8;
    pub const DICT_VALUE: usize = 8;
    pub const PKT_DURATION: usize = 64;
    pub const PAR_CODED_SIDE_DATA: usize = 32;
    pub const PAR_NB_CODED_SIDE_DATA: usize = 40;
    pub const SIDE_DATA_SIZE: usize = 24;
    pub const SD_DATA: usize = 0;
    pub const SD_SIZE: usize = 8;
    pub const SD_TYPE: usize = 16;
    pub const FMT_NB_STREAM_GROUPS: usize = 56;
    pub const FMT_STREAM_GROUPS: usize = 64;
    pub const SG_TYPE: usize = 32;
    pub const SG_PARAMS: usize = 40;
    pub const SG_NB_STREAMS: usize = 56;
    pub const SG_STREAMS: usize = 64;
    pub const SG_DISPOSITION: usize = 72;
    pub const TG_NB_TILES: usize = 8;
    pub const TG_CODED_WIDTH: usize = 12;
    pub const TG_CODED_HEIGHT: usize = 16;
    pub const TG_OFFSETS: usize = 24;
    pub const TG_OFFSET_SIZE: usize = 12;
    pub const TG_BACKGROUND: usize = 32;
    pub const TG_HORIZONTAL_OFFSET: usize = 36;
    pub const TG_VERTICAL_OFFSET: usize = 40;
    pub const TG_WIDTH: usize = 44;
    pub const TG_HEIGHT: usize = 48;
    pub const TG_CODED_SIDE_DATA: usize = 56;
    pub const TG_NB_CODED_SIDE_DATA: usize = 64;
    pub const SUB_END_DISPLAY_TIME: usize = 8;
    pub const SUB_NUM_RECTS: usize = 12;
    pub const SUB_RECTS: usize = 16;
    pub const SUB_SIZE: usize = 32;
    pub const RECT_TYPE: usize = 76;
    pub const RECT_TEXT: usize = 80;
    pub const RECT_ASS: usize = 88;
    pub const FMT_OFORMAT: usize = 16;
    pub const FMT_NB_CHAPTERS: usize = 72;
    pub const FMT_CHAPTERS: usize = 80;
    pub const FMT_METADATA: usize = 192;
    pub const ST_AVG_FRAME_RATE: usize = 88;
    pub const ST_SAMPLE_ASPECT_RATIO: usize = 72;
    pub const PAR_CODEC_TAG: usize = 8;
    pub const PAR_FORMAT: usize = 44;
    pub const PAR_BITS_PER_CODED_SAMPLE: usize = 56;
    pub const PAR_BITS_PER_RAW_SAMPLE: usize = 60;
    pub const PAR_SAMPLE_ASPECT_RATIO: usize = 80;
    pub const PAR_COLOR_RANGE: usize = 100;
    pub const PAR_COLOR_PRIMARIES: usize = 104;
    pub const PAR_COLOR_TRC: usize = 108;
    pub const PAR_COLOR_SPACE: usize = 112;
    pub const PAR_CHROMA_LOCATION: usize = 116;
    pub const PAR_CH_LAYOUT: usize = 128;
    pub const PAR_SAMPLE_RATE: usize = 152;
    pub const CTX_TIME_BASE: usize = 84;
    pub const CTX_PKT_TIMEBASE: usize = 92;
    pub const CTX_FRAMERATE: usize = 100;
    pub const CTX_FRAME_SIZE: usize = 376;
    pub const CHAPTER_ID: usize = 0;
    pub const CHAPTER_TIME_BASE: usize = 8;
    pub const CHAPTER_START: usize = 16;
    pub const CHAPTER_END: usize = 24;
    pub const CHAPTER_METADATA: usize = 32;
    pub const CHAPTER_SIZE: usize = 40;
    pub const PKT_DTS: usize = 16;
    pub const FRAME_PICT_TYPE: usize = 120;
    pub const IO_ERROR: usize = 84;
}

const AV_PIX_FMT_BGRA: c_int = 28;
const AV_SAMPLE_FMT_S16: c_int = 1;
const AVMEDIA_TYPE_VIDEO: c_int = 0;
const AVMEDIA_TYPE_AUDIO: c_int = 1;
const AVMEDIA_TYPE_SUBTITLE: c_int = 3;
const AV_STREAM_GROUP_PARAMS_TILE_GRID: c_int = 3;
const AV_PKT_DATA_DISPLAYMATRIX: c_int = 5;
const SUBTITLE_TEXT: c_int = 2;
const SUBTITLE_ASS: c_int = 3;
const AV_DISPOSITION_DEFAULT: c_int = 1;
const AV_DISPOSITION_ATTACHED_PIC: c_int = 0x400;
const AVERROR_EOF: c_int = -541_478_725;
/// AVERROR(EAGAIN): EAGAIN is 35 on macOS, 11 on Windows and Linux.
const AVERROR_EAGAIN: c_int = if cfg!(target_os = "macos") { -35 } else { -11 };
const AVERROR_EIO: c_int = -5;
const AVSEEK_SIZE: c_int = 0x10000;
const AVSEEK_FORCE: c_int = 0x20000;
const AV_NOPTS_VALUE: i64 = i64::MIN;
const AVDISCARD_ALL: c_int = 48;
const AV_LOG_QUIET: c_int = -8;
/// The bytes read from a phone's or server's file at a time.
const IO_BUFFER: usize = 64 * 1024;

/// AVChannelLayout.
#[repr(C)]
struct ChLayout {
    order: c_int,
    nb_channels: c_int,
    mask: u64,
    opaque: P,
}

/// AVRational.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
struct Ratio {
    num: c_int,
    den: c_int,
}

type ReadFn = unsafe extern "C" fn(P, *mut u8, c_int) -> c_int;
type SeekFn = unsafe extern "C" fn(P, i64, c_int) -> i64;

macro_rules! bindings {
    ($($lib:ident { $($name:ident: fn($($arg:ty),*) $(-> $ret:ty)?;)* })*) => {
        // Named as ffmpeg names them.
        #[allow(non_snake_case)]
        struct Av {
            _libs: Vec<Library>,
            $($($name: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)*)*
        }

        impl Av {
            /// The libraries in `dir` (or found by the system, with None), in the order they
            /// use each other.
            fn load(
                dir: Option<&std::path::Path>,
                versions: [(&str, u32); 5],
            ) -> Result<Av, String> {
                let open = |base: &str| -> Result<Library, String> {
                    let major = versions.iter().find(|(b, _)| *b == base).map_or(0, |v| v.1);
                    let name = crate::platform::shared_library(base, major);
                    let path = dir.map_or_else(|| PathBuf::from(&name), |d| d.join(&name));
                    // SAFETY: ffmpeg's libraries run nothing of ours when they load.
                    unsafe { Library::new(&path) }.map_err(|e| format!("{name}: {e}"))
                };
                $(let $lib = open(stringify!($lib))?;)*
                // SAFETY: each symbol is ffmpeg's function of that name, with the signature
                // its header gives for these versions.
                unsafe {
                    Ok(Av {
                        $($($name: *$lib
                            .get(concat!(stringify!($name), "\0").as_bytes())
                            .map_err(|e| format!("{}: {e}", stringify!($name)))?,)*)*
                        _libs: vec![$($lib),*],
                    })
                }
            }
        }
    };
}

bindings! {
    avutil {
        avutil_version: fn() -> u32;
        av_log_set_level: fn(c_int);
        av_malloc: fn(usize) -> P;
        av_free: fn(P);
        av_frame_alloc: fn() -> P;
        av_frame_free: fn(*mut P);
        av_frame_unref: fn(P);
        av_frame_move_ref: fn(P, P);
        av_frame_clone: fn(P) -> P;
        av_dict_get: fn(P, *const c_char, P, c_int) -> P;
        av_opt_set: fn(P, *const c_char, *const c_char, c_int) -> c_int;
        av_opt_set_int: fn(P, *const c_char, i64, c_int) -> c_int;
        av_channel_layout_default: fn(*mut ChLayout, c_int);
        av_channel_layout_uninit: fn(*mut ChLayout);
        av_dict_copy: fn(*mut P, P, c_int) -> c_int;
        av_dict_set: fn(*mut P, *const c_char, *const c_char, c_int) -> c_int;
        av_dict_free: fn(*mut P);
        av_frame_get_buffer: fn(P, c_int) -> c_int;
        av_frame_copy_props: fn(P, P) -> c_int;
        av_samples_set_silence: fn(*const *mut u8, c_int, c_int, c_int, c_int) -> c_int;
        av_audio_fifo_alloc: fn(c_int, c_int, c_int) -> P;
        av_audio_fifo_free: fn(P);
        av_audio_fifo_write: fn(P, *const P, c_int) -> c_int;
        av_audio_fifo_read: fn(P, *const P, c_int) -> c_int;
        av_audio_fifo_size: fn(P) -> c_int;
        av_rescale_q: fn(i64, Ratio, Ratio) -> i64;
    }
    swresample {
        swresample_version: fn() -> u32;
        swr_alloc_set_opts2: fn(*mut P, *const ChLayout, c_int, c_int, *const ChLayout, c_int, c_int, c_int, P) -> c_int;
        swr_init: fn(P) -> c_int;
        swr_convert: fn(P, *const *mut u8, c_int, *const *const u8, c_int) -> c_int;
        swr_free: fn(*mut P);
    }
    swscale {
        swscale_version: fn() -> u32;
        sws_alloc_context: fn() -> P;
        sws_scale_frame: fn(P, P, P) -> c_int;
        sws_free_context: fn(*mut P);
    }
    avcodec {
        avcodec_version: fn() -> u32;
        avcodec_find_decoder: fn(c_int) -> P;
        avcodec_alloc_context3: fn(P) -> P;
        avcodec_parameters_to_context: fn(P, P) -> c_int;
        avcodec_open2: fn(P, P, *mut P) -> c_int;
        avcodec_free_context: fn(*mut P);
        avcodec_flush_buffers: fn(P);
        avcodec_send_packet: fn(P, P) -> c_int;
        avcodec_receive_frame: fn(P, P) -> c_int;
        avcodec_get_name: fn(c_int) -> *const c_char;
        avcodec_decode_subtitle2: fn(P, P, *mut c_int, P) -> c_int;
        avsubtitle_free: fn(P);
        av_packet_alloc: fn() -> P;
        av_packet_free: fn(*mut P);
        av_packet_unref: fn(P);
        av_packet_move_ref: fn(P, P);
        av_packet_rescale_ts: fn(P, Ratio, Ratio);
        av_packet_side_data_new: fn(*mut P, *mut c_int, c_int, usize, c_int) -> P;
        avcodec_find_encoder_by_name: fn(*const c_char) -> P;
        avcodec_parameters_alloc: fn() -> P;
        avcodec_parameters_free: fn(*mut P);
        avcodec_parameters_copy: fn(P, P) -> c_int;
        avcodec_parameters_from_context: fn(P, P) -> c_int;
        avcodec_send_frame: fn(P, P) -> c_int;
        avcodec_receive_packet: fn(P, P) -> c_int;
    }
    avformat {
        avformat_version: fn() -> u32;
        avformat_alloc_context: fn() -> P;
        avformat_open_input: fn(*mut P, *const c_char, P, *mut P) -> c_int;
        avformat_find_stream_info: fn(P, *mut P) -> c_int;
        avformat_close_input: fn(*mut P);
        avformat_seek_file: fn(P, c_int, i64, i64, i64, c_int) -> c_int;
        av_read_frame: fn(P, P) -> c_int;
        avio_alloc_context: fn(*mut u8, c_int, c_int, P, Option<ReadFn>, P, Option<SeekFn>) -> P;
        avio_context_free: fn(*mut P);
        avio_open: fn(*mut P, *const c_char, c_int) -> c_int;
        avio_closep: fn(*mut P) -> c_int;
        avformat_alloc_output_context2: fn(*mut P, P, *const c_char, *const c_char) -> c_int;
        avformat_new_stream: fn(P, P) -> P;
        avformat_query_codec: fn(P, c_int, c_int) -> c_int;
        avformat_write_header: fn(P, *mut P) -> c_int;
        av_interleaved_write_frame: fn(P, P) -> c_int;
        av_write_trailer: fn(P) -> c_int;
        avformat_free_context: fn(P);
    }
}

impl Av {
    /// Whether each library is of the version in `versions`.
    fn right_versions(&self, versions: [(&str, u32); 5]) -> bool {
        // SAFETY: the version functions take nothing and only return a number.
        let found = unsafe {
            [
                (self.avutil_version)(),
                (self.swresample_version)(),
                (self.swscale_version)(),
                (self.avcodec_version)(),
                (self.avformat_version)(),
            ]
        };
        found
            .iter()
            .zip(versions)
            .all(|(v, (_, major))| v >> 16 == major)
    }
}

/// The folders ffmpeg's libraries may be in: the app's (`Contents/Frameworks` in the Mac's
/// bundle, built by `scripts/ferry.sh libs`), its ffmpeg's (`lib`, or `bin` on Windows), then
/// those the system looks in.
fn lib_dirs() -> Vec<Option<PathBuf>> {
    let mut out = vec![];
    #[cfg(target_os = "macos")]
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(PathBuf::from))
    {
        out.push(Some(dir.join("../Frameworks")));
    }
    for root in super::roots() {
        out.push(Some(root.join("lib")));
        out.push(Some(root.join("bin")));
    }
    #[cfg(target_os = "macos")]
    out.extend(["/opt/homebrew/lib", "/usr/local/lib"].map(|d| Some(PathBuf::from(d))));
    out.push(None);
    out
}

/// ffmpeg's libraries, loaded the first time they're asked for; None when there are none of
/// the versions the bindings are for.
fn av() -> Option<&'static Av> {
    static AV: OnceLock<Option<Av>> = OnceLock::new();
    AV.get_or_init(|| {
        let av = lib_dirs().iter().find_map(|d| {
            VERSIONS.into_iter().find_map(|v| {
                Av::load(d.as_deref(), v)
                    .ok()
                    .filter(|av| av.right_versions(v))
            })
        })?;
        // SAFETY: sets a number ffmpeg keeps; its messages would go to the standard error.
        unsafe { (av.av_log_set_level)(AV_LOG_QUIET) };
        Some(av)
    })
    .as_ref()
}

/// Whether ffmpeg's libraries are here to decode with.
pub(super) fn available() -> bool {
    av().is_some()
}

/// A field of the struct at `p`, `off` bytes in.
///
/// # Safety
/// `p` points at a struct with a `T` at `off`.
unsafe fn get<T: Copy>(p: *const c_void, off: usize) -> T {
    unsafe { p.cast::<u8>().add(off).cast::<T>().read_unaligned() }
}

/// # Safety
/// `p` points at a struct with a `T` at `off`.
unsafe fn put<T>(p: P, off: usize, v: T) {
    unsafe { p.cast::<u8>().add(off).cast::<T>().write_unaligned(v) }
}

/// A phone's or server's file read by ffmpeg through our callbacks.
struct Io {
    input: Arc<Input>,
    pos: u64,
    len: u64,
}

unsafe extern "C" fn io_read(op: P, buf: *mut u8, size: c_int) -> c_int {
    // SAFETY: `op` is the `Io` the context was made with, alive while it is; `buf` holds `size`.
    let (io, out) = unsafe {
        (
            &mut *op.cast::<Io>(),
            std::slice::from_raw_parts_mut(buf, size.max(0) as usize),
        )
    };
    let got = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        io.input.read_at(io.pos, out)
    }));
    match got {
        Ok(Ok(0)) => AVERROR_EOF,
        Ok(Ok(n)) => {
            io.pos += n as u64;
            n as c_int
        }
        _ => AVERROR_EIO,
    }
}

unsafe extern "C" fn io_seek(op: P, offset: i64, whence: c_int) -> i64 {
    // SAFETY: as in `io_read`.
    let io = unsafe { &mut *op.cast::<Io>() };
    if whence & AVSEEK_SIZE != 0 {
        return io.len as i64;
    }
    let to = match whence & !AVSEEK_FORCE {
        0 => Some(offset),
        1 => (io.pos as i64).checked_add(offset),
        2 => (io.len as i64).checked_add(offset),
        _ => None,
    };
    match to {
        Some(to) if to >= 0 => {
            io.pos = to as u64;
            to
        }
        _ => -1,
    }
}

/// A file opened by ffmpeg, closed when dropped.
struct Opened {
    av: &'static Av,
    fmt: P,
    avio: P,
    _io: Option<Box<Io>>,
}

impl Drop for Opened {
    fn drop(&mut self) {
        // SAFETY: each is ffmpeg's, made in `open` and freed once here.
        unsafe {
            if !self.fmt.is_null() {
                (self.av.avformat_close_input)(&mut self.fmt);
            }
            if !self.avio.is_null() {
                // ffmpeg may have put another buffer in it: the one it holds now is freed.
                (self.av.av_free)(get::<P>(self.avio, off::IO_BUFFER));
                (self.av.avio_context_free)(&mut self.avio);
            }
        }
    }
}

const CANT_READ: &str = "ffmpeg can't read this file.";

fn open(av: &'static Av, url: &str) -> Result<Opened, String> {
    let input = serve::server().ok().and_then(|s| s.input_at(url));
    let c_url = CString::new(url).map_err(|_| CANT_READ.to_string())?;
    // SAFETY: ffmpeg's calls with what they ask for; `o` frees what's made, failed or not.
    unsafe {
        let mut o = Opened {
            av,
            fmt: (av.avformat_alloc_context)(),
            avio: null_mut(),
            _io: None,
        };
        if o.fmt.is_null() {
            return Err(CANT_READ.into());
        }
        if let Some(input) = input {
            let len = input.len().unwrap_or(0);
            let mut io = Box::new(Io { input, pos: 0, len });
            let buf = (av.av_malloc)(IO_BUFFER);
            if buf.is_null() {
                return Err(CANT_READ.into());
            }
            let op: *mut Io = &mut *io;
            o.avio = (av.avio_alloc_context)(
                buf.cast(),
                IO_BUFFER as c_int,
                0,
                op.cast(),
                Some(io_read),
                null_mut(),
                Some(io_seek),
            );
            if o.avio.is_null() {
                (av.av_free)(buf);
                return Err(CANT_READ.into());
            }
            o._io = Some(io);
            put(o.fmt, off::FMT_PB, o.avio);
        }
        // On failure ffmpeg frees the context and sets it to null.
        if (av.avformat_open_input)(&mut o.fmt, c_url.as_ptr(), null_mut(), null_mut()) < 0 {
            return Err(CANT_READ.into());
        }
        if (av.avformat_find_stream_info)(o.fmt, null_mut()) < 0 {
            return Err(CANT_READ.into());
        }
        Ok(o)
    }
}

impl Opened {
    fn streams(&self) -> Vec<P> {
        // SAFETY: the context's streams, as many as it says.
        unsafe {
            let n = get::<u32>(self.fmt, off::FMT_NB_STREAMS) as usize;
            let all = get::<*const P>(self.fmt, off::FMT_STREAMS);
            (0..n).map(|i| *all.add(i)).collect()
        }
    }

    /// Where the file starts, in seconds: its 0 s is this far in.
    fn start(&self) -> f64 {
        // SAFETY: a field of the open context.
        let t = unsafe { get::<i64>(self.fmt, off::FMT_START_TIME) };
        if t == AV_NOPTS_VALUE {
            0.0
        } else {
            t as f64 / 1e6
        }
    }

    /// The stream to play of `kind`: the first that isn't a cover picture, else the first.
    fn pick(&self, kind: c_int) -> Option<P> {
        // SAFETY: fields of the open context's streams.
        let of = |s: &&P| unsafe { get::<c_int>(get::<P>(**s, off::ST_CODECPAR), 0) == kind };
        let cover = |s: &&P| unsafe {
            get::<c_int>(**s, off::ST_DISPOSITION) & AV_DISPOSITION_ATTACHED_PIC != 0
        };
        let all = self.streams();
        let found = all.iter().filter(of).find(|s| !cover(s));
        found.or_else(|| all.iter().find(of)).copied()
    }

    /// Only `keep` is read; ffmpeg can skip the others' packets.
    fn only(&self, keep: P) {
        for s in self.streams() {
            let discard = if s == keep { 0 } else { AVDISCARD_ALL };
            // SAFETY: a field of the open context's stream, for the caller to set.
            unsafe { put::<c_int>(s, off::ST_DISCARD, discard) };
        }
    }

    /// To the key frame at or before `at` seconds. Whether it got there.
    fn seek(&self, at: f64) -> bool {
        let ts = ((at.max(0.0) + self.start()) * 1e6) as i64;
        // SAFETY: the open context; a seek that fails leaves it where it was.
        unsafe { (self.av.avformat_seek_file)(self.fmt, -1, i64::MIN, ts, ts, 0) >= 0 }
    }
}

/// What a file kept open was last used for: a use like it takes its decoder too.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Use {
    Probe,
    Video,
    /// Key frames alone: the seek bar's pictures.
    Keys,
    Sound,
}

/// A file opened, with a decoder of one of its streams once it's used for one. Kept open
/// between uses (`keep`): a start after a seek, the next seek-bar picture and the frames after
/// the probe go on with it instead of opening the file and reading its header again.
struct Session {
    url: String,
    used: Use,
    o: Opened,
    dec: Option<(P, Decoder)>,
    /// When it was kept, to let it go after `IDLE`.
    since: Instant,
    /// Its number in `IN_USE` while a thread has it.
    id: u64,
}

impl Drop for Session {
    fn drop(&mut self) {
        in_use().retain(|u| u.2 != self.id);
    }
}

// SAFETY: ffmpeg's contexts may be used on any thread, one at a time; a session is taken out
// of `KEPT` by one thread, which alone uses it until it puts it back.
unsafe impl Send for Session {}

/// How many sessions are kept, all of one file.
const SESSIONS: usize = 3;
/// How long one is kept unused: a file kept open can't be deleted on Windows.
const IDLE: Duration = Duration::from_secs(5);

static KEPT: Mutex<Vec<Session>> = Mutex::new(Vec::new());

/// The sessions threads have now: their file, use and number.
static IN_USE: Mutex<Vec<(String, Use, u64)>> = Mutex::new(Vec::new());

fn in_use() -> std::sync::MutexGuard<'static, Vec<(String, Use, u64)>> {
    IN_USE.lock().unwrap_or_else(|e| e.into_inner())
}

/// How long a start waits for the session of the one it follows (a seek stops the frames and
/// starts them again), which comes back as soon as that thread sees it's stopped.
const WAIT_FOR_KEPT: Duration = Duration::from_millis(60);

fn kept() -> std::sync::MutexGuard<'static, Vec<Session>> {
    KEPT.lock().unwrap_or_else(|e| e.into_inner())
}

/// The file at `url` ready for `used` from `at` seconds: a kept one, used like this before if
/// there is one, else opened.
fn session(av: &'static Av, url: &str, used: Use, at: f64) -> Result<Session, String> {
    let waited = Instant::now();
    let found = loop {
        let mut k = kept();
        if let Some(i) = k.iter().position(|s| s.url == url && s.used == used) {
            break Some(k.remove(i));
        }
        let busy = in_use().iter().any(|u| u.0 == url && u.1 == used);
        if !busy || waited.elapsed() > WAIT_FOR_KEPT {
            break k.iter().position(|s| s.url == url).map(|i| k.remove(i));
        }
        drop(k);
        std::thread::sleep(Duration::from_millis(2));
    };
    if let Some(mut s) = found {
        in_use().push((s.url.clone(), used, s.id));
        // One the seek can't move (it read to the end) is opened again.
        if s.ready(used, at, false).is_ok() {
            return Ok(s);
        }
    }
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    in_use().push((url.to_string(), used, id));
    let mut s = Session {
        url: url.to_string(),
        used: Use::Probe,
        o: open(av, url).inspect_err(|_| in_use().retain(|u| u.2 != id))?,
        dec: None,
        since: Instant::now(),
        id,
    };
    s.ready(used, at, true)?;
    Ok(s)
}

impl Session {
    /// Ready for `used` from `at` seconds: its decoder made or emptied, and moved there.
    fn ready(&mut self, used: Use, at: f64, fresh: bool) -> Result<(), String> {
        let av = self.o.av;
        if used == Use::Probe {
            return Ok(());
        }
        if self.used != used || self.dec.is_none() {
            let kind = if used == Use::Sound {
                AVMEDIA_TYPE_AUDIO
            } else {
                AVMEDIA_TYPE_VIDEO
            };
            let what = if used == Use::Sound {
                "sound"
            } else {
                "picture"
            };
            let s = self
                .o
                .pick(kind)
                .ok_or_else(|| format!("There's no {what} there."))?;
            self.dec = None;
            self.dec = Some((s, decoder(av, s, used == Use::Keys, 0)?));
            self.used = used;
        } else if let Some((_, d)) = &self.dec {
            // SAFETY: the open decoder; it lets go of what it held from before.
            unsafe { (av.avcodec_flush_buffers)(d.ctx) };
        }
        if let Some((s, _)) = &self.dec {
            self.o.only(*s);
        }
        // A file just opened is at its start already (and some can't seek at all).
        if (fresh && at <= 0.0) || self.o.seek(at) || fresh {
            Ok(())
        } else {
            Err(CANT_READ.into())
        }
    }

    /// Kept for the next use, with the others of its file; those of other files go.
    fn keep(mut self) {
        self.since = Instant::now();
        in_use().retain(|u| u.2 != self.id);
        let mut k = kept();
        k.retain(|s| s.url == self.url);
        k.push(self);
        while k.len() > SESSIONS {
            k.remove(0);
        }
        drop(k);
        reaper();
    }
}

/// Lets go of the files kept open: once a player is done with them, so they can be moved or
/// deleted.
pub(super) fn let_go() {
    let gone = std::mem::take(&mut *kept());
    if !gone.is_empty() {
        // A decoder's threads are joined as it's freed: not on the caller's.
        let _ = std::thread::Builder::new()
            .name("libav-close".into())
            .spawn(move || drop(gone));
    }
}

/// A thread that lets go of sessions unused for `IDLE`, started once.
fn reaper() {
    static STARTED: OnceLock<()> = OnceLock::new();
    STARTED.get_or_init(|| {
        let _ = std::thread::Builder::new()
            .name("libav-idle".into())
            .spawn(|| {
                loop {
                    std::thread::sleep(Duration::from_secs(1));
                    let gone: Vec<Session> = {
                        let mut k = kept();
                        let (old, new) = std::mem::take(&mut *k)
                            .into_iter()
                            .partition(|s| s.since.elapsed() >= IDLE);
                        *k = new;
                        old
                    };
                    // Closed without the lock held.
                    drop(gone);
                }
            });
    });
}

/// A stream's decoder, freed when dropped.
struct Decoder {
    av: &'static Av,
    ctx: P,
}

impl Drop for Decoder {
    fn drop(&mut self) {
        // SAFETY: made in `decoder`, freed once.
        unsafe { (self.av.avcodec_free_context)(&mut self.ctx) };
    }
}

fn c(s: &str) -> CString {
    CString::new(s).unwrap_or_default()
}

/// A decoder for `stream`; `keys_only` decodes its key frames alone. `threads`: 0 for as many as
/// the computer has.
fn decoder(av: &'static Av, stream: P, keys_only: bool, threads: i64) -> Result<Decoder, String> {
    // SAFETY: ffmpeg's calls on the stream's own parameters; `d` frees the context.
    unsafe {
        let par = get::<P>(stream, off::ST_CODECPAR);
        let id = get::<c_int>(par, off::PAR_CODEC_ID);
        let codec = (av.avcodec_find_decoder)(id);
        if codec.is_null() {
            return Err(format!("ffmpeg can't decode {}.", codec_name(av, id)));
        }
        let d = Decoder {
            av,
            ctx: (av.avcodec_alloc_context3)(codec),
        };
        if d.ctx.is_null() || (av.avcodec_parameters_to_context)(d.ctx, par) < 0 {
            return Err(CANT_READ.into());
        }
        (av.av_opt_set_int)(d.ctx, c("threads").as_ptr(), threads, 0);
        if keys_only {
            (av.av_opt_set)(d.ctx, c("skip_frame").as_ptr(), c("nokey").as_ptr(), 0);
            // One frame is wanted: threads on parts of it, not on frames after it, which
            // would hold it back till they're read.
            (av.av_opt_set)(d.ctx, c("thread_type").as_ptr(), c("slice").as_ptr(), 0);
        }
        if (av.avcodec_open2)(d.ctx, codec, null_mut()) < 0 {
            return Err(format!("ffmpeg can't decode {}.", codec_name(av, id)));
        }
        Ok(d)
    }
}

fn codec_name(av: &Av, id: c_int) -> String {
    // SAFETY: ffmpeg gives a name it keeps, for any number.
    unsafe {
        let n = (av.avcodec_get_name)(id);
        if n.is_null() {
            String::new()
        } else {
            CStr::from_ptr(n).to_string_lossy().into_owned()
        }
    }
}

/// A packet and a frame, freed when dropped.
struct Buffers {
    av: &'static Av,
    pkt: P,
    frame: P,
}

impl Buffers {
    fn new(av: &'static Av) -> Result<Buffers, String> {
        // SAFETY: ffmpeg's allocations, freed in `drop`.
        let b = unsafe {
            Buffers {
                av,
                pkt: (av.av_packet_alloc)(),
                frame: (av.av_frame_alloc)(),
            }
        };
        if b.pkt.is_null() || b.frame.is_null() {
            return Err("Out of memory.".into());
        }
        Ok(b)
    }
}

impl Drop for Buffers {
    fn drop(&mut self) {
        // SAFETY: made in `new`; freeing a null one does nothing.
        unsafe {
            (self.av.av_packet_free)(&mut self.pkt);
            (self.av.av_frame_free)(&mut self.frame);
        }
    }
}

/// How far before the time asked for every frame is decoded again, in seconds: before it, only
/// the frames others are decoded from (`until`). More than the frames a decoder holds back.
const PREROLL: f64 = 0.5;

/// Each frame `stream` decodes to, given to `each` with its time in seconds (from the file's
/// 0 s), till it returns false, the file ends or `stop` is set. With `until`, frames no other
/// is decoded from (most of a video's) are skipped up to `PREROLL` before it: a seek from a key
/// frame seconds before the time asked for decodes a fraction of the frames to get there.
fn each_frame(
    s: &Session,
    stop: &AtomicBool,
    until: Option<f64>,
    each: &mut dyn FnMut(P, Option<f64>) -> bool,
) -> Result<(), String> {
    let o = &s.o;
    let (stream, d) = match &s.dec {
        Some((stream, d)) => (*stream, d),
        None => return Err(CANT_READ.into()),
    };
    let av = o.av;
    let b = Buffers::new(av)?;
    // SAFETY: ffmpeg's calls on what `o`, `d` and `b` hold; each frame is let go of after use.
    unsafe {
        let index = get::<c_int>(stream, off::ST_INDEX);
        let tb = get::<[c_int; 2]>(stream, off::ST_TIME_BASE);
        let start = o.start();
        // Whether to go on.
        // Whether frames no other is decoded from are skipped now: set as the decoder may have
        // been left by a use that stopped early.
        let mut skipping = true;
        let mut skip = |on: bool| {
            if on != skipping {
                let how = if on { "nonref" } else { "default" };
                (av.av_opt_set)(d.ctx, c("skip_frame").as_ptr(), c(how).as_ptr(), 0);
                skipping = on;
            }
        };
        if until.is_some() {
            skip(false);
        }
        let mut drain = || -> bool {
            loop {
                let r = (av.avcodec_receive_frame)(d.ctx, b.frame);
                // Wants more, or has no more; else a damaged frame, after which the next may
                // decode.
                if r == AVERROR_EAGAIN || r == AVERROR_EOF || r < 0 {
                    return true;
                }
                let mut ts = get::<i64>(b.frame, off::FRAME_BEST_EFFORT_TIMESTAMP);
                if ts == AV_NOPTS_VALUE {
                    ts = get::<i64>(b.frame, off::FRAME_PTS);
                }
                let t = (ts != AV_NOPTS_VALUE && tb[1] != 0)
                    .then(|| ts as f64 * tb[0] as f64 / tb[1] as f64 - start);
                let go = each(b.frame, t);
                (av.av_frame_unref)(b.frame);
                if !go {
                    return false;
                }
            }
        };
        loop {
            if stop.load(Ordering::Relaxed) {
                return Ok(());
            }
            if (av.av_read_frame)(o.fmt, b.pkt) < 0 {
                // The end: what the decoder still holds comes out.
                if until.is_some() {
                    skip(false);
                }
                (av.avcodec_send_packet)(d.ctx, null_mut());
                drain();
                return Ok(());
            }
            let ours = get::<c_int>(b.pkt, off::PKT_STREAM_INDEX) == index;
            if ours {
                if let Some(until) = until {
                    let pts = get::<i64>(b.pkt, off::PKT_PTS);
                    let early = pts != AV_NOPTS_VALUE
                        && tb[1] != 0
                        && (pts as f64 * tb[0] as f64 / tb[1] as f64 - start) < until - PREROLL;
                    skip(early);
                }
                (av.avcodec_send_packet)(d.ctx, b.pkt);
            }
            (av.av_packet_unref)(b.pkt);
            if ours && !drain() {
                return Ok(());
            }
        }
    }
}

/// Pictures made `w`×`h` BGRA, the scaler kept between them. It's swscale's dynamic kind: it
/// follows the frames' own size, format and colours, and scales on as many threads as the
/// computer has (one thread scaling 1080p was the player's slowest part).
struct Scaler {
    av: &'static Av,
    ctx: P,
    out: P,
    w: u32,
    h: u32,
}

impl Scaler {
    fn new(av: &'static Av, w: u32, h: u32) -> Scaler {
        // SAFETY: ffmpeg's allocations, freed in `drop`; options set by name.
        unsafe {
            let ctx = (av.sws_alloc_context)();
            if !ctx.is_null() {
                (av.av_opt_set_int)(ctx, c("threads").as_ptr(), 0, 0);
                (av.av_opt_set)(ctx, c("sws_flags").as_ptr(), c("bilinear").as_ptr(), 0);
            }
            Scaler {
                av,
                ctx,
                out: (av.av_frame_alloc)(),
                w,
                h,
            }
        }
    }

    /// The frame as `w * h * 4` BGRA bytes.
    fn scale(&mut self, frame: P) -> Option<Vec<u8>> {
        if self.ctx.is_null() || self.out.is_null() {
            return None;
        }
        let (w, h) = (self.w as usize, self.h as usize);
        // The picture is scaled straight into the bytes handed on, rows end to end, with room
        // past the end for a scaler that writes a row in whole blocks.
        let mut pic = vec![0u8; w * h * 4 + 64];
        // SAFETY: the output frame points at `pic`, which outlives the call; it's cleared
        // (not freed: it holds no buffer of ffmpeg's) before and after.
        unsafe {
            let out = self.out;
            (self.av.av_frame_unref)(out);
            put::<c_int>(out, off::FRAME_WIDTH, w as c_int);
            put::<c_int>(out, off::FRAME_HEIGHT, h as c_int);
            put::<c_int>(out, off::FRAME_FORMAT, AV_PIX_FMT_BGRA);
            put::<*mut u8>(out, off::FRAME_DATA, pic.as_mut_ptr());
            put::<c_int>(out, off::FRAME_LINESIZE, (w * 4) as c_int);
            let done = (self.av.sws_scale_frame)(self.ctx, out, frame);
            put::<*mut u8>(out, off::FRAME_DATA, null_mut());
            (self.av.av_frame_unref)(out);
            if done < 0 {
                return None;
            }
        }
        pic.truncate(w * h * 4);
        Some(pic)
    }
}

impl Drop for Scaler {
    fn drop(&mut self) {
        // SAFETY: made in `new`, freed once; null does nothing.
        unsafe {
            (self.av.sws_free_context)(&mut self.ctx);
            (self.av.av_frame_free)(&mut self.out);
        }
    }
}

/// What's in the file at `url`, as ffprobe gives it.
pub(super) fn streams(url: &str) -> Option<Result<(f64, Vec<Stream>), String>> {
    let av = av()?;
    Some(session(av, url, Use::Probe, 0.0).map(|kept| {
        let o = &kept.o;
        // SAFETY: fields of the open context and its streams.
        let got = unsafe {
            let d = get::<i64>(o.fmt, off::FMT_DURATION);
            let duration = if d == AV_NOPTS_VALUE || d < 0 {
                0.0
            } else {
                d as f64 / 1e6
            };
            let streams = o
                .streams()
                .into_iter()
                .map(|s| {
                    let par = get::<P>(s, off::ST_CODECPAR);
                    let kind = get::<c_int>(par, off::PAR_CODEC_TYPE);
                    let disp = get::<c_int>(s, off::ST_DISPOSITION);
                    let dict = get::<P>(s, off::ST_METADATA);
                    let mut tags = std::collections::HashMap::new();
                    for k in ["language", "title"] {
                        let e = (av.av_dict_get)(dict, c(k).as_ptr(), null_mut(), 0);
                        if !e.is_null() {
                            let v = get::<*const c_char>(e, off::DICT_VALUE);
                            if !v.is_null() {
                                let v = CStr::from_ptr(v).to_string_lossy().into_owned();
                                tags.insert(k.to_string(), v);
                            }
                        }
                    }
                    let video = kind == AVMEDIA_TYPE_VIDEO;
                    let size = |at| Some(get::<c_int>(par, at)).filter(|v| *v > 0);
                    Stream {
                        index: get::<c_int>(s, off::ST_INDEX) as usize,
                        codec_type: match kind {
                            AVMEDIA_TYPE_VIDEO => "video",
                            AVMEDIA_TYPE_AUDIO => "audio",
                            AVMEDIA_TYPE_SUBTITLE => "subtitle",
                            _ => "",
                        }
                        .into(),
                        codec_name: codec_name(av, get::<c_int>(par, off::PAR_CODEC_ID)),
                        width: size(off::PAR_WIDTH).filter(|_| video).map(|v| v as u32),
                        height: size(off::PAR_HEIGHT).filter(|_| video).map(|v| v as u32),
                        disposition: super::Disposition {
                            attached_pic: (disp & AV_DISPOSITION_ATTACHED_PIC != 0) as u8,
                        },
                        tags,
                    }
                })
                .collect();
            (duration, streams)
        };
        // The frames and sound asked for next go on with it.
        kept.keep();
        got
    }))
}

/// One picture near `at` seconds, `w * h * 4` BGRA bytes: the key frame at or before it.
pub(super) fn still(url: &str, at: f64, w: u32, h: u32) -> Option<Result<Vec<u8>, String>> {
    let av = av()?;
    let got = (|| {
        let s = session(av, url, Use::Keys, at)?;
        let mut scaler = Scaler::new(av, w, h);
        let mut out = None;
        each_frame(&s, &AtomicBool::new(false), None, &mut |f, _| {
            out = scaler.scale(f);
            false
        })?;
        s.keep();
        out.ok_or_else(|| "There's no picture there.".to_string())
    })();
    Some(got)
}

/// Started on a thread of its own: `work` sends its bytes to the reader of the `Decoding`
/// until it's let go of.
fn decoding(work: impl FnOnce(&SyncSender<Vec<u8>>, &AtomicBool) + Send + 'static) -> Decoding {
    // A few frames ahead: decoding waits while they're unread.
    let (tx, rx) = std::sync::mpsc::sync_channel(3);
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    let _ = std::thread::Builder::new()
        .name("libav".into())
        .spawn(move || work(&tx, &flag));
    Decoding::from_channel(rx, stop)
}

/// A frame of ffmpeg's, freed when dropped: handed from the decoding thread to the scaling one.
struct Owned(P);

// SAFETY: a frame may be used on any thread; only the holder of `Owned` uses it.
unsafe impl Send for Owned {}

impl Drop for Owned {
    fn drop(&mut self) {
        if let Some(av) = av() {
            // SAFETY: a frame made by `av_frame_clone`, freed once.
            unsafe { (av.av_frame_free)(&mut self.0) };
        }
    }
}

/// A frame for the scaling thread, and how many times in a row it's shown.
struct Pic(Owned, u64);

/// The pictures from `at` seconds on, `w`×`h` BGRA frames at `FPS`, as ffmpeg's `fps` filter
/// gives them: each due frame is the one shown at its time, repeated or skipped to keep the rate.
/// Decoding and scaling are threads of their own, so one goes on while the other works.
pub(super) fn frames(url: &str, at: f64, w: u32, h: u32) -> Option<Decoding> {
    let av = av()?;
    let url = url.to_string();
    Some(decoding(move |tx, stop| {
        let (pics, scaled) = std::sync::mpsc::sync_channel::<Pic>(2);
        let tx = tx.clone();
        let scaling = std::thread::Builder::new()
            .name("libav-scale".into())
            .spawn(move || {
                let mut scaler = Scaler::new(av, w, h);
                for Pic(f, times) in scaled {
                    let Some(pic) = scaler.scale(f.0) else {
                        continue;
                    };
                    // Copied only for a frame shown more than once; the picture is handed on.
                    for _ in 1..times {
                        if tx.send(pic.clone()).is_err() {
                            return;
                        }
                    }
                    if tx.send(pic).is_err() {
                        return;
                    }
                }
            });
        if scaling.is_err() {
            return;
        }
        let Ok(s) = session(av, &url, Use::Video, at) else {
            return;
        };
        let Ok(held) = Buffers::new(av) else { return };
        let step = 1.0 / FPS as f64;
        // Whether a frame is held (the last decoded), and how many pictures were sent.
        let (mut holding, mut sent) = (false, 0u64);
        // The held frame to the scaler, to be shown `times` times.
        let send = |times: u64| -> bool {
            // SAFETY: a new reference to the held frame's pictures, for the other thread.
            let f = unsafe { (av.av_frame_clone)(held.frame) };
            !f.is_null() && pics.send(Pic(Owned(f), times)).is_ok()
        };
        let _ = each_frame(&s, stop, Some(at), &mut |f, t| {
            let t = t.unwrap_or(at + sent as f64 * step);
            // Each output time nearer the held frame than this one gets the held frame.
            let mut times = 0;
            while holding && at + (sent + times) as f64 * step + step / 2.0 <= t {
                times += 1;
            }
            if times > 0 {
                if !send(times) {
                    return false;
                }
                sent += times;
            }
            // SAFETY: both frames are ffmpeg's; the held one is let go of first.
            unsafe {
                (av.av_frame_unref)(held.frame);
                (av.av_frame_move_ref)(held.frame, f);
            }
            holding = true;
            true
        });
        if holding && !stop.load(Ordering::Relaxed) {
            send(1);
        }
        drop(held);
        s.keep();
    }))
}

/// A text subtitle cue: its start and end in milliseconds from the file's 0 s, and its text as
/// an ASS dialogue's (styles in "{\i1}" codes, "\N" between lines).
pub(super) type Cue = (u64, u64, String);

#[cfg(test)]
mod tests;

/// How fast the player's decoding is, on the video named by `FERRY_BENCH_VIDEO`:
/// `FERRY_BENCH_VIDEO=clip.mp4 cargo test -p ferry-core --features libav --release bench -- --ignored --nocapture`
/// (a debug build finds the app's ffmpeg in `libs/ffmpeg`; a release one needs it on the PATH).
#[cfg(test)]
mod bench;
