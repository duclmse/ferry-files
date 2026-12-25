//! Sound decoded and resampled to 16-bit stereo for playing.

use super::*;

/// The sound from `at` seconds on, as 16-bit little-endian samples, `RATE` a second,
/// `CHANNELS` interleaved.
pub(in crate::preview::media::ffmpeg) fn sound(url: &str, at: f64) -> Option<Decoding> {
    let av = av()?;
    let url = url.to_string();
    Some(decoding(move |tx, stop| {
        let Ok(s) = session(av, &url, Use::Sound, at) else {
            return;
        };
        let mut r = Resampler::new(av);
        // The samples before `at` (from the key point the seek found) aren't sent.
        let mut skip: Option<usize> = None;
        let put = |mut pcm: Vec<u8>, skip: &mut usize| -> bool {
            let cut = (*skip * 2 * CHANNELS as usize).min(pcm.len());
            *skip -= cut / (2 * CHANNELS as usize);
            pcm.drain(..cut);
            pcm.is_empty() || tx.send(pcm).is_ok()
        };
        let _ = each_frame(&s, stop, None, &mut |f, t| {
            let skip = skip
                .get_or_insert_with(|| t.map_or(0, |t| ((at - t).max(0.0) * RATE as f64) as usize));
            match r.convert(f) {
                Some(pcm) => put(pcm, skip),
                None => true,
            }
        });
        if let Some(pcm) = r.flush() {
            put(pcm, &mut skip.unwrap_or(0));
        }
        s.keep();
    }))
}

/// Sound made 16-bit stereo at `RATE`, whatever it was; made again when the frames change.
pub(super) struct Resampler {
    av: &'static Av,
    ctx: P,
    /// The frames' sample format, rate and channels it was made for.
    from: (c_int, c_int, c_int),
}

impl Resampler {
    pub(super) fn new(av: &'static Av) -> Resampler {
        Resampler {
            av,
            ctx: null_mut(),
            from: (0, 0, 0),
        }
    }

    pub(super) fn convert(&mut self, frame: P) -> Option<Vec<u8>> {
        let av = self.av;
        // SAFETY: the frame's own layout, format and samples; the output is sized for them.
        unsafe {
            let fmt = get::<c_int>(frame, off::FRAME_FORMAT);
            let rate = get::<c_int>(frame, off::FRAME_SAMPLE_RATE);
            let layout = frame
                .cast::<u8>()
                .add(off::FRAME_CH_LAYOUT)
                .cast::<ChLayout>();
            let from = (fmt, rate, (*layout).nb_channels);
            if rate <= 0 {
                return None;
            }
            if self.ctx.is_null() || self.from != from {
                (av.swr_free)(&mut self.ctx);
                let mut out = ChLayout {
                    order: 0,
                    nb_channels: 0,
                    mask: 0,
                    opaque: null_mut(),
                };
                (av.av_channel_layout_default)(&mut out, CHANNELS as c_int);
                let made = (av.swr_alloc_set_opts2)(
                    &mut self.ctx,
                    &out,
                    AV_SAMPLE_FMT_S16,
                    RATE as c_int,
                    layout,
                    fmt,
                    rate,
                    0,
                    null_mut(),
                );
                (av.av_channel_layout_uninit)(&mut out);
                if made < 0 || (av.swr_init)(self.ctx) < 0 {
                    (av.swr_free)(&mut self.ctx);
                    return None;
                }
                self.from = from;
            }
            let n = get::<c_int>(frame, off::FRAME_NB_SAMPLES);
            let input = get::<*const *const u8>(frame, off::FRAME_EXTENDED_DATA);
            self.run(n as i64 * RATE as i64 / rate as i64 + 256, input, n)
        }
    }

    /// What it still holds, at the end.
    pub(super) fn flush(&mut self) -> Option<Vec<u8>> {
        if self.ctx.is_null() {
            return None;
        }
        // SAFETY: no input asks for what's held.
        unsafe { self.run(4096, null(), 0) }
    }

    /// # Safety
    /// `input` holds `n` samples in the format it was made for (or is null, with `n` 0).
    pub(super) unsafe fn run(
        &mut self,
        room: i64,
        input: *const *const u8,
        n: c_int,
    ) -> Option<Vec<u8>> {
        let room = room.clamp(0, 1 << 22) as usize;
        let mut out = vec![0u8; room * 2 * CHANNELS as usize];
        let planes = [out.as_mut_ptr()];
        // SAFETY: as the caller promises; `out` holds `room` samples.
        let got =
            unsafe { (self.av.swr_convert)(self.ctx, planes.as_ptr(), room as c_int, input, n) };
        if got <= 0 {
            return None;
        }
        out.truncate(got as usize * 2 * CHANNELS as usize);
        Some(out)
    }
}

impl Drop for Resampler {
    fn drop(&mut self) {
        // SAFETY: made by `swr_alloc_set_opts2`; null does nothing.
        unsafe { (self.av.swr_free)(&mut self.ctx) };
    }
}
