//! Files written: streams copied as they are, or decoded and encoded again (`super::super::make`).
//! All on the calling thread, but for the decoders' and scaler's own.

use super::super::make::{Made, Picture, Quality, To, Want};
use super::*;
use std::path::Path;

const AV_PIX_FMT_NV12: c_int = 23;
const AV_SAMPLE_FMT_S32: c_int = 2;
const AV_SAMPLE_FMT_S16P: c_int = 6;
const AV_SAMPLE_FMT_S32P: c_int = 7;
const AV_SAMPLE_FMT_FLTP: c_int = 8;
const AVIO_FLAG_WRITE: c_int = 2;
const AV_DICT_DONT_OVERWRITE: c_int = 16;
/// AVERROR(ENOSPC), the same everywhere.
const AVERROR_ENOSPC: c_int = -28;
/// The transfer curves of HDR pictures: PQ and HLG.
const HDR_TRC: [c_int; 2] = [16, 18];

/// Sound frames an encoder without a size of its own (WAV) gets.
const CHUNK: c_int = 4096;
/// A hole in the sound longer than this is filled with silence, so what follows stays in time.
const HOLE: f64 = 0.1;
/// One longer than this is taken for a damaged time instead.
const HOLE_MAX: f64 = 3600.0;

/// H.264 encoders of the computer's own (its chip's or its system's), the first that opens used.
/// x264 is GPL, so it isn't there to use.
const H264: [&str; 5] = [
    "h264_videotoolbox",
    "h264_nvenc",
    "h264_qsv",
    "h264_amf",
    "h264_mf",
];

const CANT_WRITE: &str = "ffmpeg couldn't write the new file.";
const NO_MEMORY: &str = "Out of memory.";

fn written(r: c_int) -> Result<(), String> {
    match r {
        AVERROR_ENOSPC => Err("There's no room left on the disk.".into()),
        r if r < 0 => Err(CANT_WRITE.into()),
        _ => Ok(()),
    }
}

/// The H.264 encoder to use, or None when the computer has none. Tried once.
pub(in crate::preview::media::ffmpeg) fn video_encoder() -> Option<&'static str> {
    static FOUND: OnceLock<Option<&'static str>> = OnceLock::new();
    *FOUND.get_or_init(|| {
        let av = av()?;
        let look = Look {
            w: 640,
            h: 480,
            rate: Ratio { num: 30, den: 1 },
            time_base: Ratio { num: 1, den: 30 },
            bits: 1_000_000,
            from: null_mut(),
        };
        let opens = |name: &&&str| h264(av, name, &look).is_ok();
        H264.iter().find(opens).copied()
    })
}

pub(in crate::preview::media::ffmpeg) fn has_mp3() -> bool {
    // SAFETY: a look in ffmpeg's own list.
    av().is_some_and(|av| unsafe {
        !(av.avcodec_find_encoder_by_name)(c("libmp3lame").as_ptr()).is_null()
    })
}

/// The file being written, closed when dropped.
struct Output {
    av: &'static Av,
    fmt: P,
}

impl Drop for Output {
    fn drop(&mut self) {
        // SAFETY: made in `Output::new`; its file is closed if `finish` didn't.
        unsafe {
            if !self.fmt.is_null() {
                let pb = self.fmt.cast::<u8>().add(off::FMT_PB).cast::<P>();
                (self.av.avio_closep)(pb);
                (self.av.avformat_free_context)(self.fmt);
            }
        }
    }
}

impl Output {
    fn new(av: &'static Av, path: &Path, to: To) -> Result<Output, String> {
        let kind = match to {
            To::Mp4 => "mp4",
            To::M4a | To::Alac => "ipod",
            To::Mp3 => "mp3",
            To::Flac => "flac",
            To::Wav => "wav",
        };
        let path = path.to_str().and_then(|p| CString::new(p).ok());
        let path = path.ok_or(CANT_WRITE)?;
        let mut o = Output {
            av,
            fmt: null_mut(),
        };
        // SAFETY: ffmpeg's calls with what they ask for; `o` closes what was opened.
        unsafe {
            let name = c(kind);
            written((av.avformat_alloc_output_context2)(
                &mut o.fmt,
                null_mut(),
                name.as_ptr(),
                path.as_ptr(),
            ))?;
            if o.fmt.is_null() {
                return Err(CANT_WRITE.into());
            }
            let pb = o.fmt.cast::<u8>().add(off::FMT_PB).cast::<P>();
            written((av.avio_open)(pb, path.as_ptr(), AVIO_FLAG_WRITE))?;
        }
        Ok(o)
    }

    /// Whether this type of file holds sound or pictures of this codec.
    fn takes(&self, codec: c_int) -> bool {
        // SAFETY: the format of the context made in `new`.
        unsafe {
            let kind = get::<P>(self.fmt, off::FMT_OFORMAT);
            (self.av.avformat_query_codec)(kind, codec, 0) == 1
        }
    }

    /// A stream made after `from`: its details (language, title) and what it's for (default,
    /// a cover) go along.
    fn stream(&self, from: P) -> Result<P, String> {
        // SAFETY: both contexts are open; the stream belongs to this one's.
        unsafe {
            let s = (self.av.avformat_new_stream)(self.fmt, null_mut());
            if s.is_null() {
                return Err(NO_MEMORY.into());
            }
            let meta = s.cast::<u8>().add(off::ST_METADATA).cast::<P>();
            (self.av.av_dict_copy)(meta, get::<P>(from, off::ST_METADATA), 0);
            put(
                s,
                off::ST_DISPOSITION,
                get::<c_int>(from, off::ST_DISPOSITION),
            );
            Ok(s)
        }
    }

    /// The whole file's details and chapters. `sound`: the stream a sound alone is made from,
    /// where an Ogg file keeps its details.
    fn details(&self, o: &Opened, sound: Option<P>) -> Result<(), String> {
        let av = self.av;
        // SAFETY: both contexts are open. The chapters are allocated as ffmpeg frees them, with
        // its context.
        unsafe {
            let meta = self.fmt.cast::<u8>().add(off::FMT_METADATA).cast::<P>();
            (av.av_dict_copy)(meta, get::<P>(o.fmt, off::FMT_METADATA), 0);
            if let Some(s) = sound {
                let of = get::<P>(s, off::ST_METADATA);
                (av.av_dict_copy)(meta, of, AV_DICT_DONT_OVERWRITE);
            }
            // What the old file was, not what's in it.
            for k in [
                "major_brand",
                "minor_version",
                "compatible_brands",
                "encoder",
            ] {
                (av.av_dict_set)(meta, c(k).as_ptr(), null(), 0);
            }
            let n = get::<u32>(o.fmt, off::FMT_NB_CHAPTERS) as usize;
            let old = get::<*const P>(o.fmt, off::FMT_CHAPTERS);
            if n == 0 || old.is_null() {
                return Ok(());
            }
            let new = (av.av_malloc)(n * size_of::<P>()).cast::<P>();
            if new.is_null() {
                return Err(NO_MEMORY.into());
            }
            put(self.fmt, off::FMT_CHAPTERS, new);
            for i in 0..n {
                let from = *old.add(i);
                let ch = (av.av_malloc)(off::CHAPTER_SIZE);
                if ch.is_null() {
                    return Err(NO_MEMORY.into());
                }
                std::ptr::write_bytes(ch.cast::<u8>(), 0, off::CHAPTER_SIZE);
                let tb = get::<Ratio>(from, off::CHAPTER_TIME_BASE);
                let start = o.start_in(tb);
                let at = |field| (get::<i64>(from, field).saturating_sub(start)).max(0);
                put(ch, off::CHAPTER_ID, get::<i64>(from, off::CHAPTER_ID));
                put(ch, off::CHAPTER_TIME_BASE, tb);
                put(ch, off::CHAPTER_START, at(off::CHAPTER_START));
                put(ch, off::CHAPTER_END, at(off::CHAPTER_END));
                let meta = ch.cast::<u8>().add(off::CHAPTER_METADATA).cast::<P>();
                (av.av_dict_copy)(meta, get::<P>(from, off::CHAPTER_METADATA), 0);
                *new.add(i) = ch;
                put::<u32>(self.fmt, off::FMT_NB_CHAPTERS, i as u32 + 1);
            }
        }
        Ok(())
    }

    fn start(&self, to: To) -> Result<(), String> {
        let av = self.av;
        // SAFETY: the open context with its streams set; the options are freed after.
        unsafe {
            let mut opts: P = null_mut();
            let (k, v) = match to {
                // Its index at the front, so it plays while it's still being fetched.
                To::Mp4 | To::M4a | To::Alac => ("movflags", "+faststart"),
                // Over 4 GB, as an RF64.
                To::Wav => ("rf64", "auto"),
                To::Mp3 | To::Flac => ("", ""),
            };
            if !k.is_empty() {
                (av.av_dict_set)(&mut opts, c(k).as_ptr(), c(v).as_ptr(), 0);
            }
            let r = (av.avformat_write_header)(self.fmt, &mut opts);
            (av.av_dict_free)(&mut opts);
            written(r)
        }
    }

    /// Writes what's still held, and closes the file.
    fn finish(self) -> Result<(), String> {
        // SAFETY: the header was written; the file is closed once.
        unsafe {
            written((self.av.av_write_trailer)(self.fmt))?;
            let pb = self.fmt.cast::<u8>().add(off::FMT_PB).cast::<P>();
            written((self.av.avio_closep)(pb))
        }
    }
}

impl Opened {
    /// Where the file starts, counted in `tb`.
    fn start_in(&self, tb: Ratio) -> i64 {
        // SAFETY: a field of the open context, and arithmetic.
        unsafe {
            let t = get::<i64>(self.fmt, off::FMT_START_TIME);
            if t == AV_NOPTS_VALUE || tb.den <= 0 || tb.num <= 0 {
                return 0;
            }
            let us = Ratio {
                num: 1,
                den: 1_000_000,
            };
            (self.av.av_rescale_q)(t, us, tb)
        }
    }

    /// Whether reading it failed, rather than came to its end.
    fn read_failed(&self) -> bool {
        // SAFETY: a field of the open context's reader.
        unsafe {
            let pb = get::<P>(self.fmt, off::FMT_PB);
            let e = match pb.is_null() {
                true => 0,
                false => get::<c_int>(pb, off::IO_ERROR),
            };
            e < 0 && e != AVERROR_EOF
        }
    }
}

/// An encoder's context, freed when dropped, with the stream its packets go to.
struct Encoder {
    av: &'static Av,
    ctx: P,
    time_base: Ratio,
    /// How long a picture is shown, for encoders that don't say: without it the last would
    /// have no time of its own.
    each: i64,
    stream: P,
    pkt: P,
}

impl Drop for Encoder {
    fn drop(&mut self) {
        // SAFETY: made in `encoder`; null does nothing. The stream is the output's.
        unsafe {
            (self.av.avcodec_free_context)(&mut self.ctx);
            (self.av.av_packet_free)(&mut self.pkt);
        }
    }
}

/// An encoder called `name`, open; `set` fills its parameters, and its context then.
fn encoder(
    av: &'static Av,
    name: &str,
    time_base: Ratio,
    set: impl FnOnce(P),
    options: impl FnOnce(P),
) -> Result<Encoder, String> {
    let cant = || format!("ffmpeg here can't make it ({name}).");
    // SAFETY: ffmpeg's calls with what they ask for; `e` frees the context, and the parameters
    // are freed here. They take the codec's own id and kind from the context first.
    unsafe {
        let codec = (av.avcodec_find_encoder_by_name)(c(name).as_ptr());
        if codec.is_null() {
            return Err(cant());
        }
        let e = Encoder {
            av,
            ctx: (av.avcodec_alloc_context3)(codec),
            time_base,
            each: 0,
            stream: null_mut(),
            pkt: (av.av_packet_alloc)(),
        };
        let mut par = (av.avcodec_parameters_alloc)();
        if e.ctx.is_null() || e.pkt.is_null() || par.is_null() {
            (av.avcodec_parameters_free)(&mut par);
            return Err(NO_MEMORY.into());
        }
        let mut r = (av.avcodec_parameters_from_context)(par, e.ctx);
        if r >= 0 {
            set(par);
            r = (av.avcodec_parameters_to_context)(e.ctx, par);
        }
        (av.avcodec_parameters_free)(&mut par);
        if r < 0 {
            return Err(cant());
        }
        put(e.ctx, off::CTX_TIME_BASE, time_base);
        // MP4 and FLAC keep the codec's header in their own.
        let (k, v) = (c("flags"), c("+global_header"));
        (av.av_opt_set)(e.ctx, k.as_ptr(), v.as_ptr(), 0);
        options(e.ctx);
        if (av.avcodec_open2)(e.ctx, codec, null_mut()) < 0 {
            return Err(cant());
        }
        Ok(e)
    }
}

impl Encoder {
    /// Its stream in the file, made after `from`.
    fn goes_to(&mut self, out: &Output, from: P) -> Result<(), String> {
        let s = out.stream(from)?;
        // SAFETY: the new stream's own parameters.
        unsafe {
            let par = get::<P>(s, off::ST_CODECPAR);
            written((self.av.avcodec_parameters_from_context)(par, self.ctx))?;
            put(s, off::ST_TIME_BASE, self.time_base);
        }
        self.stream = s;
        Ok(())
    }

    /// Encodes `frame` (null: no more), writing what comes of it.
    fn send(&mut self, out: &Output, frame: P) -> Result<(), String> {
        const CANT_ENCODE: &str = "ffmpeg couldn't convert it.";
        let av = self.av;
        // SAFETY: the open encoder and file; a packet written is let go of by ffmpeg.
        unsafe {
            if (av.avcodec_send_frame)(self.ctx, frame) < 0 {
                return Err(CANT_ENCODE.into());
            }
            loop {
                let r = (av.avcodec_receive_packet)(self.ctx, self.pkt);
                if r == AVERROR_EAGAIN || r == AVERROR_EOF {
                    return Ok(());
                }
                if r < 0 {
                    return Err(CANT_ENCODE.into());
                }
                let index = get::<c_int>(self.stream, off::ST_INDEX);
                put(self.pkt, off::PKT_STREAM_INDEX, index);
                if get::<i64>(self.pkt, off::PKT_DURATION) <= 0 {
                    put(self.pkt, off::PKT_DURATION, self.each);
                }
                let tb = get::<Ratio>(self.stream, off::ST_TIME_BASE);
                (av.av_packet_rescale_ts)(self.pkt, self.time_base, tb);
                written((av.av_interleaved_write_frame)(out.fmt, self.pkt))?;
            }
        }
    }
}

/// A frame of ffmpeg's, freed when dropped.
struct Frame {
    av: &'static Av,
    p: P,
}

impl Frame {
    fn new(av: &'static Av) -> Result<Frame, String> {
        // SAFETY: ffmpeg's allocation, freed in `drop`.
        let p = unsafe { (av.av_frame_alloc)() };
        match p.is_null() {
            true => Err(NO_MEMORY.into()),
            false => Ok(Frame { av, p }),
        }
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        // SAFETY: made in `new`, freed once.
        unsafe { (self.av.av_frame_free)(&mut self.p) };
    }
}

// ---- Sound ----

/// The sound an encoder is given.
#[derive(Clone, Copy)]
struct Form {
    fmt: c_int,
    rate: c_int,
    channels: c_int,
}

struct Sound {
    enc: Encoder,
    form: Form,
    swr: P,
    /// The sound `swr` was made for: its format, rate and channels.
    from: (c_int, c_int, c_int),
    fifo: P,
    frame: Frame,
    /// Samples put in the fifo so far, and the time of the first, in samples.
    put: i64,
    first: Option<i64>,
    /// Samples encoded.
    sent: i64,
}

impl Drop for Sound {
    fn drop(&mut self) {
        // SAFETY: made in `sound` and `convert`, freed once; null does nothing.
        unsafe {
            (self.enc.av.swr_free)(&mut self.swr);
            if !self.fifo.is_null() {
                (self.enc.av.av_audio_fifo_free)(self.fifo);
            }
        }
    }
}

const RATES_AAC: [c_int; 13] = [
    96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350,
];
const RATES_MP3: [c_int; 9] = [48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000];

/// An encoder for the sound of stream `s` made into `to`.
fn sound(av: &'static Av, s: P, to: To, quality: Quality) -> Result<Sound, String> {
    // SAFETY: fields of the open stream's parameters.
    let (rate, n, bits) = unsafe {
        let par = get::<P>(s, off::ST_CODECPAR);
        let layout = par.cast::<u8>().add(off::PAR_CH_LAYOUT).cast::<ChLayout>();
        let bits = |at| get::<c_int>(par, at);
        (
            get::<c_int>(par, off::PAR_SAMPLE_RATE),
            (*layout).nb_channels,
            bits(off::PAR_BITS_PER_CODED_SAMPLE).max(bits(off::PAR_BITS_PER_RAW_SAMPLE)),
        )
    };
    if rate <= 0 || n <= 0 {
        return Err(CANT_READ.into());
    }
    let deep = bits > 16;
    let few = |n: c_int| match n {
        1 => 1,
        6.. => 6,
        _ => 2,
    };
    let near = |rates: &[c_int]| match rates.contains(&rate) {
        true => rate,
        false => 48000,
    };
    let (name, fmt, rate, channels) = match to {
        To::Mp4 | To::M4a => ("aac", AV_SAMPLE_FMT_FLTP, near(&RATES_AAC), few(n)),
        To::Mp3 => ("libmp3lame", AV_SAMPLE_FMT_FLTP, near(&RATES_MP3), n.min(2)),
        To::Flac if deep => ("flac", AV_SAMPLE_FMT_S32, rate, n.min(8)),
        To::Flac => ("flac", AV_SAMPLE_FMT_S16, rate, n.min(8)),
        To::Alac if deep => ("alac", AV_SAMPLE_FMT_S32P, rate, n.min(8)),
        To::Alac => ("alac", AV_SAMPLE_FMT_S16P, rate, n.min(8)),
        To::Wav if deep => ("pcm_s24le", AV_SAMPLE_FMT_S32, rate, n),
        To::Wav => ("pcm_s16le", AV_SAMPLE_FMT_S16, rate, n),
    };
    let form = Form {
        fmt,
        rate,
        channels,
    };
    let each = match quality {
        Quality::Smaller => 64_000,
        Quality::Good => 96_000,
        Quality::Best => 128_000,
    };
    let set = |par: P| {
        // SAFETY: the parameters `encoder` made, whose layout ffmpeg fills in.
        unsafe {
            put(par, off::PAR_FORMAT, fmt);
            put(par, off::PAR_SAMPLE_RATE, rate);
            let layout = par.cast::<u8>().add(off::PAR_CH_LAYOUT).cast::<ChLayout>();
            (av.av_channel_layout_uninit)(layout);
            (av.av_channel_layout_default)(layout, channels);
        }
    };
    let options = |ctx: P| {
        if matches!(to, To::Mp4 | To::M4a | To::Mp3) {
            let bits = each * channels as i64;
            // SAFETY: an option of every encoder's.
            unsafe { (av.av_opt_set_int)(ctx, c("b").as_ptr(), bits, 0) };
        }
    };
    let time_base = Ratio { num: 1, den: rate };
    let enc = encoder(av, name, time_base, set, options)?;
    let sound = Sound {
        enc,
        form,
        swr: null_mut(),
        from: (0, 0, 0),
        // SAFETY: ffmpeg's allocation, which grows as it's filled; freed in `drop`.
        fifo: unsafe { (av.av_audio_fifo_alloc)(fmt, channels, CHUNK) },
        frame: Frame::new(av)?,
        put: 0,
        first: None,
        sent: 0,
    };
    match sound.fifo.is_null() {
        true => Err(NO_MEMORY.into()),
        false => Ok(sound),
    }
}

impl Sound {
    /// The frame made room for `n` samples in the encoder's form.
    fn room(&mut self, n: c_int) -> Result<(), String> {
        let (av, f) = (self.enc.av, self.frame.p);
        // SAFETY: the frame's own fields, set before ffmpeg gives it room by them.
        unsafe {
            (av.av_frame_unref)(f);
            put(f, off::FRAME_NB_SAMPLES, n);
            put(f, off::FRAME_FORMAT, self.form.fmt);
            put(f, off::FRAME_SAMPLE_RATE, self.form.rate);
            let layout = f.cast::<u8>().add(off::FRAME_CH_LAYOUT).cast::<ChLayout>();
            (av.av_channel_layout_default)(layout, self.form.channels);
            match (av.av_frame_get_buffer)(f, 0) < 0 {
                true => Err(NO_MEMORY.into()),
                false => Ok(()),
            }
        }
    }

    /// The first `n` samples of the frame into the fifo.
    fn keep(&mut self, n: c_int) -> Result<(), String> {
        // SAFETY: the frame holds at least `n` samples in the fifo's form.
        unsafe {
            let data = get::<*const P>(self.frame.p, off::FRAME_EXTENDED_DATA);
            if (self.enc.av.av_audio_fifo_write)(self.fifo, data, n) < n {
                return Err(NO_MEMORY.into());
            }
        }
        self.put += n as i64;
        Ok(())
    }

    /// Converts `n` samples at `input` (none: what the converter still holds) into the fifo.
    ///
    /// # Safety
    /// `input` holds `n` samples in the form `swr` was made for, or is null with `n` 0.
    unsafe fn run(&mut self, input: *const *const u8, n: c_int) -> Result<c_int, String> {
        let rate = self.from.1.max(1) as i64;
        let room = (n as i64 * self.form.rate as i64 / rate + 256).max(CHUNK as i64);
        let room = c_int::try_from(room).map_err(|_| CANT_READ)?;
        self.room(room)?;
        // SAFETY: as the caller promises; the frame has that room.
        let got = unsafe {
            let data = get::<*const *mut u8>(self.frame.p, off::FRAME_EXTENDED_DATA);
            (self.enc.av.swr_convert)(self.swr, data, room, input, n)
        };
        if got > 0 {
            self.keep(got)?;
        }
        Ok(got)
    }

    fn flush(&mut self) -> Result<(), String> {
        while !self.swr.is_null() {
            // SAFETY: no input asks for what's held.
            if unsafe { self.run(null(), 0)? } <= 0 {
                break;
            }
        }
        Ok(())
    }

    /// A decoded frame, `t` seconds in.
    fn take(&mut self, out: &Output, frame: P, t: Option<f64>) -> Result<(), String> {
        let av = self.enc.av;
        // SAFETY: the frame's own layout, form and samples.
        unsafe {
            let fmt = get::<c_int>(frame, off::FRAME_FORMAT);
            let rate = get::<c_int>(frame, off::FRAME_SAMPLE_RATE);
            let n = get::<c_int>(frame, off::FRAME_NB_SAMPLES);
            let layout = frame.cast::<u8>().add(off::FRAME_CH_LAYOUT);
            let layout = layout.cast::<ChLayout>();
            let from = (fmt, rate, (*layout).nb_channels);
            if rate <= 0 || n <= 0 || from.2 <= 0 {
                return Ok(());
            }
            if self.swr.is_null() || self.from != from {
                self.flush()?;
                (av.swr_free)(&mut self.swr);
                let mut to = ChLayout {
                    order: 0,
                    nb_channels: 0,
                    mask: 0,
                    opaque: null_mut(),
                };
                (av.av_channel_layout_default)(&mut to, self.form.channels);
                let made = (av.swr_alloc_set_opts2)(
                    &mut self.swr,
                    &to,
                    self.form.fmt,
                    self.form.rate,
                    layout,
                    fmt,
                    rate,
                    0,
                    null_mut(),
                );
                (av.av_channel_layout_uninit)(&mut to);
                if made < 0 || (av.swr_init)(self.swr) < 0 {
                    (av.swr_free)(&mut self.swr);
                    return Err("ffmpeg can't convert this kind of sound.".into());
                }
                self.from = from;
            }
            if let Some(t) = t {
                let at = (t.clamp(0.0, 1e9) * self.form.rate as f64).round() as i64;
                let first = *self.first.get_or_insert(at);
                let hole = at - (first + self.put);
                let long = hole as f64 / self.form.rate as f64;
                if long > HOLE && long < HOLE_MAX {
                    self.silence(out, hole)?;
                }
            }
            let input = get::<*const *const u8>(frame, off::FRAME_EXTENDED_DATA);
            self.run(input, n)?;
        }
        self.encode(out, false)
    }

    fn silence(&mut self, out: &Output, mut n: i64) -> Result<(), String> {
        while n > 0 {
            let now = n.min(CHUNK as i64) as c_int;
            self.room(now)?;
            // SAFETY: the frame has room for `now` samples in the encoder's form.
            unsafe {
                let data = get::<*const *mut u8>(self.frame.p, off::FRAME_EXTENDED_DATA);
                let Form { fmt, channels, .. } = self.form;
                (self.enc.av.av_samples_set_silence)(data, 0, now, channels, fmt);
            }
            self.keep(now)?;
            self.encode(out, false)?;
            n -= now as i64;
        }
        Ok(())
    }

    /// Encodes the whole frames the fifo holds; all of it at the `end`.
    fn encode(&mut self, out: &Output, end: bool) -> Result<(), String> {
        let av = self.enc.av;
        // SAFETY: a field of the open encoder.
        let size = match unsafe { get::<c_int>(self.enc.ctx, off::CTX_FRAME_SIZE) } {
            n if n > 0 => n,
            _ => CHUNK,
        };
        loop {
            // SAFETY: the fifo made in `sound`.
            let there = unsafe { (av.av_audio_fifo_size)(self.fifo) };
            if there <= 0 || (there < size && !end) {
                return Ok(());
            }
            let n = there.min(size);
            self.room(n)?;
            // SAFETY: the frame has room for `n` samples in the fifo's form.
            unsafe {
                let data = get::<*const P>(self.frame.p, off::FRAME_EXTENDED_DATA);
                if (av.av_audio_fifo_read)(self.fifo, data, n) < n {
                    return Err(NO_MEMORY.into());
                }
            }
            let pts = self.first.unwrap_or(0) + self.sent;
            // SAFETY: a field of the frame.
            unsafe { put(self.frame.p, off::FRAME_PTS, pts) };
            self.sent += n as i64;
            self.enc.send(out, self.frame.p)?;
        }
    }

    fn finish(&mut self, out: &Output) -> Result<(), String> {
        self.flush()?;
        self.encode(out, true)?;
        self.enc.send(out, null_mut())
    }
}

// ---- Video ----

/// The picture an H.264 encoder is asked for.
struct Look {
    w: c_int,
    h: c_int,
    rate: Ratio,
    time_base: Ratio,
    /// Bits a second.
    bits: i64,
    /// The stream it's made from, for its colours and its pixels' shape; null for none.
    from: P,
}

fn h264(av: &'static Av, name: &str, look: &Look) -> Result<Encoder, String> {
    let set = |par: P| {
        // SAFETY: fields of the parameters `encoder` made, and of the open stream's.
        unsafe {
            put(par, off::PAR_FORMAT, AV_PIX_FMT_NV12);
            put(par, off::PAR_WIDTH, look.w);
            put(par, off::PAR_HEIGHT, look.h);
            if !look.from.is_null() {
                let of = get::<P>(look.from, off::ST_CODECPAR);
                for f in [
                    off::PAR_COLOR_RANGE,
                    off::PAR_COLOR_PRIMARIES,
                    off::PAR_COLOR_TRC,
                    off::PAR_COLOR_SPACE,
                    off::PAR_CHROMA_LOCATION,
                ] {
                    put(par, f, get::<c_int>(of, f));
                }
                let shape = get::<Ratio>(look.from, off::ST_SAMPLE_ASPECT_RATIO);
                let shape = match shape.num > 0 {
                    true => shape,
                    false => get::<Ratio>(of, off::PAR_SAMPLE_ASPECT_RATIO),
                };
                put(par, off::PAR_SAMPLE_ASPECT_RATIO, shape);
            }
        }
    };
    let options = |ctx: P| {
        // SAFETY: a field and options of the new context; one an encoder doesn't have is
        // refused, and nothing more.
        unsafe {
            put(ctx, off::CTX_FRAMERATE, look.rate);
            (av.av_opt_set_int)(ctx, c("b").as_ptr(), look.bits, 0);
            // A key frame every 2 seconds, to seek to.
            let g = 2 * look.rate.num as i64 / look.rate.den.max(1) as i64;
            (av.av_opt_set_int)(ctx, c("g").as_ptr(), g.clamp(12, 600), 0);
        }
    };
    let mut e = encoder(av, name, look.time_base, set, options)?;
    e.each = step(look.rate, look.time_base);
    Ok(e)
}

/// How long one picture is shown at `rate`, counted in `tb`.
fn step(rate: Ratio, tb: Ratio) -> i64 {
    let s = rate.den as f64 / rate.num.max(1) as f64 * tb.den as f64 / tb.num.max(1) as f64;
    (s.round() as i64).max(1)
}

struct Video {
    enc: Encoder,
    sws: P,
    frame: Frame,
    w: c_int,
    h: c_int,
    last: i64,
}

impl Drop for Video {
    fn drop(&mut self) {
        // SAFETY: made in `video`, freed once.
        unsafe { (self.enc.av.sws_free_context)(&mut self.sws) };
    }
}

/// `w`×`h` made to have its shorter side at most `side`, in even numbers, as H.264 needs.
fn sized(w: c_int, h: c_int, side: Option<u32>) -> (c_int, c_int) {
    let s = match side {
        Some(s) => (s as f64 / w.min(h).max(1) as f64).min(1.0),
        None => 1.0,
    };
    let even = |v: c_int| (((v as f64 * s / 2.0).round() as c_int) * 2).max(2);
    (even(w), even(h))
}

/// The bits a second H.264 is given for pictures of this size and rate, but not much over what
/// the whole file has now (`have`, 0 when that isn't known).
fn bits_for(w: c_int, h: c_int, fps: f64, quality: Quality, have: f64) -> i64 {
    let each = match quality {
        Quality::Smaller => 0.05,
        Quality::Good => 0.1,
        Quality::Best => 0.2,
    };
    let want = w as f64 * h as f64 * fps * each;
    let most = if have > 0.0 { have * 1.5 } else { want };
    want.min(most).max(200_000.0) as i64
}

fn video(
    av: &'static Av,
    s: P,
    side: Option<u32>,
    quality: Quality,
    have: f64,
) -> Result<Video, String> {
    let name = video_encoder().ok_or("This computer has no H.264 encoder that Ferry can use.")?;
    // SAFETY: fields of the open stream and its parameters.
    let (w, h, trc, rate, time_base) = unsafe {
        let par = get::<P>(s, off::ST_CODECPAR);
        (
            get::<c_int>(par, off::PAR_WIDTH),
            get::<c_int>(par, off::PAR_HEIGHT),
            get::<c_int>(par, off::PAR_COLOR_TRC),
            get::<Ratio>(s, off::ST_AVG_FRAME_RATE),
            get::<Ratio>(s, off::ST_TIME_BASE),
        )
    };
    if w <= 0 || h <= 0 || time_base.num <= 0 || time_base.den <= 0 {
        return Err(CANT_READ.into());
    }
    if HDR_TRC.contains(&trc) {
        return Err(
            "It's an HDR video, and its colours would come out wrong in H.264. Leave its \
                    picture as it is."
                .into(),
        );
    }
    let rate = match rate.num > 0 && rate.den > 0 && rate.num / rate.den <= 1000 {
        true => rate,
        false => Ratio { num: 30, den: 1 },
    };
    let (w, h) = sized(w, h, side);
    let fps = rate.num as f64 / rate.den as f64;
    let look = Look {
        w,
        h,
        rate,
        time_base,
        bits: bits_for(w, h, fps, quality, have),
        from: s,
    };
    let enc = h264(av, name, &look).map_err(|_| {
        format!("This computer's H.264 encoder can't make a picture of {w} × {h}. Choose a smaller size.")
    })?;
    // SAFETY: ffmpeg's allocation, freed in `drop`; options set by name.
    let sws = unsafe {
        let sws = (av.sws_alloc_context)();
        if sws.is_null() {
            return Err(NO_MEMORY.into());
        }
        (av.av_opt_set_int)(sws, c("threads").as_ptr(), 0, 0);
        (av.av_opt_set)(sws, c("sws_flags").as_ptr(), c("bicubic").as_ptr(), 0);
        sws
    };
    let v = Video {
        enc,
        sws,
        frame: Frame::new(av)?,
        w,
        h,
        last: i64::MIN,
    };
    Ok(v)
}

impl Video {
    /// A decoded frame, shown at `pts` in the stream's own time.
    fn take(&mut self, out: &Output, frame: P, pts: i64) -> Result<(), String> {
        if pts <= self.last {
            return Ok(());
        }
        self.last = pts;
        let (av, f) = (self.enc.av, self.frame.p);
        // SAFETY: the frame's own fields, set before ffmpeg gives it room by them.
        unsafe {
            (av.av_frame_unref)(f);
            // Its colours, so that they're kept, not converted.
            (av.av_frame_copy_props)(f, frame);
            put(f, off::FRAME_WIDTH, self.w);
            put(f, off::FRAME_HEIGHT, self.h);
            put(f, off::FRAME_FORMAT, AV_PIX_FMT_NV12);
            put::<c_int>(f, off::FRAME_PICT_TYPE, 0);
            put(f, off::FRAME_PTS, pts);
            if (av.av_frame_get_buffer)(f, 0) < 0 {
                return Err(NO_MEMORY.into());
            }
            if (av.sws_scale_frame)(self.sws, f, frame) < 0 {
                return Err("ffmpeg can't convert this kind of picture.".into());
            }
        }
        self.enc.send(out, f)
    }
}

// ---- The whole file ----

/// What becomes of a stream's packets.
enum Work {
    Copy { stream: P, last: i64, cover: bool },
    Sound(Decoder, Box<Sound>),
    Video(Decoder, Box<Video>),
}

struct Track {
    index: c_int,
    from: P,
    time_base: Ratio,
    work: Work,
    /// Whether any of it was decoded.
    some: bool,
}

/// `s` copied as it is.
fn copied(av: &'static Av, out: &Output, s: P, cover: bool) -> Result<Work, String> {
    let stream = out.stream(s)?;
    // SAFETY: the parameters of both streams.
    unsafe {
        let from = get::<P>(s, off::ST_CODECPAR);
        let par = get::<P>(stream, off::ST_CODECPAR);
        written((av.avcodec_parameters_copy)(par, from))?;
        // The old file's own mark for the codec isn't the new one's.
        let id = get::<c_int>(from, off::PAR_CODEC_ID);
        let tag = match &*codec_name(av, id) {
            // As Apple's players want it.
            "hevc" => u32::from_le_bytes(*b"hvc1"),
            _ => 0,
        };
        put(par, off::PAR_CODEC_TAG, tag);
        put(
            stream,
            off::ST_TIME_BASE,
            get::<Ratio>(s, off::ST_TIME_BASE),
        );
        put(
            stream,
            off::ST_AVG_FRAME_RATE,
            get::<Ratio>(s, off::ST_AVG_FRAME_RATE),
        );
    }
    Ok(Work::Copy {
        stream,
        last: i64::MIN,
        cover,
    })
}

/// The way a picture is turned (a phone's upright video), from stream `s` to `to`.
fn turn(av: &'static Av, s: P, to: P) -> Result<(), String> {
    // SAFETY: the parameters' side data, as many as they say; the new one has the old one's size.
    unsafe {
        let par = get::<P>(s, off::ST_CODECPAR);
        let n = get::<c_int>(par, off::PAR_NB_CODED_SIDE_DATA).max(0) as usize;
        let all = get::<*const u8>(par, off::PAR_CODED_SIDE_DATA);
        for i in 0..n {
            let sd = all.add(i * off::SIDE_DATA_SIZE).cast::<c_void>();
            if get::<c_int>(sd, off::SD_TYPE) != AV_PKT_DATA_DISPLAYMATRIX {
                continue;
            }
            let (data, size) = (
                get::<*const u8>(sd, off::SD_DATA),
                get::<usize>(sd, off::SD_SIZE),
            );
            let par = get::<P>(to, off::ST_CODECPAR).cast::<u8>();
            let new = (av.av_packet_side_data_new)(
                par.add(off::PAR_CODED_SIDE_DATA).cast(),
                par.add(off::PAR_NB_CODED_SIDE_DATA).cast(),
                AV_PKT_DATA_DISPLAYMATRIX,
                size,
                0,
            );
            if new.is_null() {
                return Err(NO_MEMORY.into());
            }
            std::ptr::copy_nonoverlapping(data, get::<*mut u8>(new, off::SD_DATA), size);
        }
    }
    Ok(())
}

/// A decoder of `s`, told the stream's time so it can put right what the encoder added.
fn reader(av: &'static Av, s: P) -> Result<Decoder, String> {
    let d = decoder(av, s, false, 0)?;
    // SAFETY: a field of the open context, for the caller to set.
    unsafe {
        put(
            d.ctx,
            off::CTX_PKT_TIMEBASE,
            get::<Ratio>(s, off::ST_TIME_BASE),
        )
    };
    Ok(d)
}

/// Sounds kept as they are in an MP4: the first two, which every player plays, where the picture
/// is converted.
const IN_MP4: [&str; 7] = ["aac", "mp3", "ac3", "eac3", "alac", "opus", "flac"];

/// What's done with each stream of `o`, and whether subtitles are left out.
fn tracks(o: &Opened, out: &Output, want: Want, have: f64) -> Result<(Vec<Track>, bool), String> {
    let av = o.av;
    // SAFETY: fields of the open context's streams.
    let about = |s: P| unsafe {
        let par = get::<P>(s, off::ST_CODECPAR);
        let id = get::<c_int>(par, off::PAR_CODEC_ID);
        let cover = get::<c_int>(s, off::ST_DISPOSITION) & AV_DISPOSITION_ATTACHED_PIC != 0;
        (get::<c_int>(par, off::PAR_CODEC_TYPE), id, cover)
    };
    let mut works: Vec<(P, Work)> = vec![];
    let mut no_subtitles = false;
    let encoded = |s: P, to: To| -> Result<Work, String> {
        let mut made = sound(av, s, to, want.quality)?;
        made.enc.goes_to(out, s)?;
        Ok(Work::Sound(reader(av, s)?, Box::new(made)))
    };
    let kept = match want.picture {
        Picture::AsItIs => &IN_MP4[..],
        Picture::H264 { .. } => &IN_MP4[..2],
    };
    let main = o.pick(AVMEDIA_TYPE_VIDEO).filter(|s| !about(*s).2);
    if want.to == To::Mp4 {
        let main = main.ok_or("There's no video in it.")?;
        for s in o.streams() {
            let (kind, id, cover) = about(s);
            let name = codec_name(av, id);
            let work = match (kind, want.picture) {
                (AVMEDIA_TYPE_VIDEO, _) if cover => continue,
                (AVMEDIA_TYPE_VIDEO, Picture::AsItIs) => {
                    if !out.takes(id) {
                        let name = name.to_uppercase();
                        return Err(format!(
                            "An MP4 can't hold its picture as it is ({name}). Convert it to H.264."
                        ));
                    }
                    copied(av, out, s, false)?
                }
                (AVMEDIA_TYPE_VIDEO, Picture::H264 { side }) if s == main => {
                    let mut made = video(av, s, side, want.quality, have)?;
                    made.enc.goes_to(out, s)?;
                    turn(av, s, made.enc.stream)?;
                    Work::Video(reader(av, s)?, Box::new(made))
                }
                (AVMEDIA_TYPE_AUDIO, _) if kept.contains(&&*name) && out.takes(id) => {
                    copied(av, out, s, false)?
                }
                (AVMEDIA_TYPE_AUDIO, _) => encoded(s, To::Mp4)?,
                (AVMEDIA_TYPE_SUBTITLE, _) if out.takes(id) => copied(av, out, s, false)?,
                (AVMEDIA_TYPE_SUBTITLE, _) => {
                    no_subtitles = true;
                    continue;
                }
                _ => continue,
            };
            works.push((s, work));
        }
        out.details(o, None)?;
    } else {
        let s = o
            .pick(AVMEDIA_TYPE_AUDIO)
            .ok_or("There's no sound in it.")?;
        // The best there is of a sound that's the right kind already is that sound.
        let same = match want.to {
            To::M4a => "aac",
            To::Mp3 => "mp3",
            _ => "",
        };
        let work = match want.quality == Quality::Best && codec_name(av, about(s).1) == same {
            true => copied(av, out, s, false)?,
            false => encoded(s, want.to)?,
        };
        works.push((s, work));
        out.details(o, Some(s))?;
    }
    if want.to != To::Wav {
        for s in o.streams() {
            let (kind, id, cover) = about(s);
            let picture = matches!(&*codec_name(av, id), "mjpeg" | "png");
            if kind == AVMEDIA_TYPE_VIDEO && cover && picture {
                works.push((s, copied(av, out, s, true)?));
            }
        }
    }
    let mut tracks = vec![];
    for s in o.streams() {
        let at = works.iter().position(|w| w.0 == s);
        // SAFETY: a field of the open stream, for the caller to set.
        unsafe {
            let discard = if at.is_some() { 0 } else { AVDISCARD_ALL };
            put::<c_int>(s, off::ST_DISCARD, discard);
        }
        if let Some(i) = at {
            let (from, work) = works.swap_remove(i);
            // SAFETY: fields of the open stream.
            let (index, time_base) = unsafe { (get(s, off::ST_INDEX), get(s, off::ST_TIME_BASE)) };
            tracks.push(Track {
                index,
                from,
                time_base,
                work,
                some: false,
            });
        }
    }
    Ok((tracks, no_subtitles))
}

impl Track {
    /// A packet of its stream; null at the end.
    fn take(&mut self, o: &Opened, out: &Output, pkt: P, frame: P) -> Result<(), String> {
        let av = o.av;
        let tb = self.time_base;
        let start = o.start_in(tb);
        // SAFETY: ffmpeg's calls on what `o`, `out` and the track hold; a packet written, and
        // each frame after its use, is let go of.
        unsafe {
            let dec = match &mut self.work {
                Work::Copy { .. } if pkt.is_null() => return Ok(()),
                Work::Copy {
                    stream,
                    last,
                    cover,
                } => {
                    for at in [off::PKT_PTS, off::PKT_DTS] {
                        let t = get::<i64>(pkt, at);
                        if *cover {
                            put(pkt, at, 0i64);
                        } else if t != AV_NOPTS_VALUE {
                            put(pkt, at, t.saturating_sub(start));
                        }
                    }
                    let to = get::<Ratio>(*stream, off::ST_TIME_BASE);
                    (av.av_packet_rescale_ts)(pkt, tb, to);
                    // Times that go back, as some files have, are refused.
                    let dts = get::<i64>(pkt, off::PKT_DTS);
                    if dts != AV_NOPTS_VALUE {
                        let now = dts.max(last.saturating_add(1));
                        if now != dts {
                            put(pkt, off::PKT_DTS, now);
                            let pts = get::<i64>(pkt, off::PKT_PTS);
                            if pts != AV_NOPTS_VALUE {
                                put(pkt, off::PKT_PTS, pts.max(now));
                            }
                        }
                        *last = now;
                    }
                    let index = get::<c_int>(*stream, off::ST_INDEX);
                    put(pkt, off::PKT_STREAM_INDEX, index);
                    self.some = true;
                    return written((av.av_interleaved_write_frame)(out.fmt, pkt));
                }
                Work::Sound(d, _) | Work::Video(d, _) => d.ctx,
            };
            // A damaged packet is refused; the next may decode.
            (av.avcodec_send_packet)(dec, pkt);
            while (av.avcodec_receive_frame)(dec, frame) >= 0 {
                let mut ts = get::<i64>(frame, off::FRAME_BEST_EFFORT_TIMESTAMP);
                if ts == AV_NOPTS_VALUE {
                    ts = get::<i64>(frame, off::FRAME_PTS);
                }
                let known = ts != AV_NOPTS_VALUE;
                let ts = ts.saturating_sub(start);
                self.some = true;
                let r = match &mut self.work {
                    Work::Sound(_, s) => {
                        let t = (known && tb.den > 0)
                            .then(|| ts as f64 * tb.num as f64 / tb.den as f64);
                        s.take(out, frame, t)
                    }
                    Work::Video(_, v) => {
                        // One without a time comes a frame after the one before.
                        let ts = if known {
                            ts
                        } else {
                            v.last.max(-v.enc.each) + v.enc.each
                        };
                        v.take(out, frame, ts)
                    }
                    Work::Copy { .. } => Ok(()),
                };
                (av.av_frame_unref)(frame);
                r?;
            }
        }
        if pkt.is_null() {
            match &mut self.work {
                Work::Sound(_, s) => s.finish(out)?,
                Work::Video(_, v) => v.enc.send(out, null_mut())?,
                Work::Copy { .. } => {}
            }
        }
        Ok(())
    }
}

/// See `super::super::make::make`.
pub(in crate::preview::media::ffmpeg) fn make(
    url: &str,
    path: &Path,
    want: Want,
    far: &dyn Fn(f64),
    stop: &AtomicBool,
) -> Result<Option<Made>, String> {
    let av = av().ok_or(super::super::NO_FFMPEG)?;
    let o = open(av, url)?;
    let out = Output::new(av, path, want.to)?;
    // SAFETY: a field of the open context.
    let long = match unsafe { get::<i64>(o.fmt, off::FMT_DURATION) } {
        d if d > 0 => d as f64 / 1e6,
        _ => 0.0,
    };
    let size = match serve::server().ok().and_then(|s| s.input_at(url)) {
        Some(i) => i.len(),
        None => std::fs::metadata(url).ok().map(|m| m.len()),
    };
    let have = match long > 0.0 {
        true => size.unwrap_or(0) as f64 * 8.0 / long,
        false => 0.0,
    };
    let (mut tracks, without_subtitles) = tracks(&o, &out, want, have)?;
    out.start(want.to)?;
    let b = Buffers::new(av)?;
    let mut gone = 0f64;
    // SAFETY: the open context, and a packet let go of after each use.
    unsafe {
        loop {
            if stop.load(Ordering::Relaxed) {
                return Ok(None);
            }
            let r = (av.av_read_frame)(o.fmt, b.pkt);
            if r < 0 {
                if o.read_failed() || (r != AVERROR_EOF && !tracks.iter().any(|t| t.some)) {
                    return Err("It couldn't be read to its end.".into());
                }
                break;
            }
            let index = get::<c_int>(b.pkt, off::PKT_STREAM_INDEX);
            let Some(t) = tracks.iter_mut().find(|t| t.index == index) else {
                (av.av_packet_unref)(b.pkt);
                continue;
            };
            let pts = get::<i64>(b.pkt, off::PKT_PTS);
            if long > 0.0 && pts != AV_NOPTS_VALUE && t.time_base.den > 0 {
                let at = pts as f64 * t.time_base.num as f64 / t.time_base.den as f64;
                // The streams' packets don't come in order of time.
                gone = gone.max(((at - o.start()) / long).clamp(0.0, 1.0));
                far(gone);
            }
            let r = t.take(&o, &out, b.pkt, b.frame);
            (av.av_packet_unref)(b.pkt);
            r?;
        }
    }
    for t in &mut tracks {
        t.take(&o, &out, null_mut(), b.frame)?;
        // SAFETY: a field of the open stream.
        let cover = matches!(t.work, Work::Copy { cover: true, .. });
        if !t.some && !cover && tracks_must(&t.work) {
            let par = unsafe { get::<P>(t.from, off::ST_CODECPAR) };
            // SAFETY: as above.
            let name = codec_name(av, unsafe { get::<c_int>(par, off::PAR_CODEC_ID) });
            return Err(format!("ffmpeg couldn't decode any of it ({name})."));
        }
    }
    // The encoders go before the file their streams are in.
    drop(tracks);
    out.finish()?;
    far(1.0);
    Ok(Some(Made { without_subtitles }))
}

/// Whether a file without anything from this one isn't what was asked for.
fn tracks_must(work: &Work) -> bool {
    !matches!(work, Work::Copy { .. })
}

#[cfg(test)]
mod tests;
