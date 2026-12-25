//! A subtitle track's cues, as text.

use super::*;

/// How long a cue that gives no end is shown, unless the next comes sooner.
pub(super) const CUE_LONGEST: u64 = 5_000;

/// The cues of the text subtitle stream `index` of the file at `url`, read through the whole
/// file, as a stream's subtitles are spread through it.
pub(in crate::preview::media::ffmpeg) fn subtitles(
    url: &str,
    index: usize,
) -> Option<Result<Vec<Cue>, String>> {
    let av = av()?;
    Some((|| {
        let o = open(av, url)?;
        let stream = o
            .streams()
            .into_iter()
            // SAFETY: a field of the open context's stream.
            .find(|s| unsafe { get::<c_int>(*s, off::ST_INDEX) } as usize == index)
            .ok_or("There are no such subtitles in this file.")?;
        o.only(stream);
        let d = decoder(av, stream, false, 1)?;
        let b = Buffers::new(av)?;
        let start = o.start();
        let mut cues: Vec<(u64, Option<u64>, String)> = vec![];
        // SAFETY: ffmpeg's calls on what `o`, `d` and `b` hold; the subtitle is a zeroed
        // AVSubtitle of its size, aligned for its pointers, freed by ffmpeg after each use.
        unsafe {
            let tb = get::<[c_int; 2]>(stream, off::ST_TIME_BASE);
            let secs = |ts: i64| ts as f64 * tb[0] as f64 / tb[1].max(1) as f64;
            let mut sub = [0u64; off::SUB_SIZE / 8];
            let sub_p: P = sub.as_mut_ptr().cast();
            while (av.av_read_frame)(o.fmt, b.pkt) >= 0 {
                if get::<c_int>(b.pkt, off::PKT_STREAM_INDEX) as usize != index {
                    (av.av_packet_unref)(b.pkt);
                    continue;
                }
                let pts = get::<i64>(b.pkt, off::PKT_PTS);
                let duration = get::<i64>(b.pkt, off::PKT_DURATION);
                let mut got: c_int = 0;
                let r = (av.avcodec_decode_subtitle2)(d.ctx, sub_p, &mut got, b.pkt);
                (av.av_packet_unref)(b.pkt);
                if r < 0 || got == 0 {
                    continue;
                }
                if pts != AV_NOPTS_VALUE {
                    let at = ((secs(pts) - start).max(0.0) * 1000.0).round() as u64;
                    let shown = get::<u32>(sub_p, off::SUB_END_DISPLAY_TIME);
                    let long = if duration > 0 {
                        Some((secs(duration) * 1000.0).round() as u64)
                    } else {
                        Some(shown as u64).filter(|v| *v > 0 && shown != u32::MAX)
                    };
                    let rects = get::<*const P>(sub_p, off::SUB_RECTS);
                    let n = get::<u32>(sub_p, off::SUB_NUM_RECTS) as usize;
                    let mut lines = vec![];
                    for i in 0..n {
                        let r = *rects.add(i);
                        let text = match get::<c_int>(r, off::RECT_TYPE) {
                            SUBTITLE_ASS => get::<*const c_char>(r, off::RECT_ASS),
                            SUBTITLE_TEXT => get::<*const c_char>(r, off::RECT_TEXT),
                            _ => null(),
                        };
                        if !text.is_null() {
                            let t = CStr::from_ptr(text).to_string_lossy();
                            lines.push(ass_text(&t).to_string());
                        }
                    }
                    if !lines.is_empty() {
                        cues.push((at, long.map(|l| at + l), lines.join("\\N")));
                    }
                }
                (av.avsubtitle_free)(sub_p);
            }
        }
        // A cue without an end lasts till the next, or `CUE_LONGEST`.
        let next: Vec<Option<u64>> = (0..cues.len())
            .map(|i| cues.get(i + 1).map(|c| c.0))
            .collect();
        Ok(cues
            .into_iter()
            .zip(next)
            .map(|((at, end, text), next)| {
                let end = end.unwrap_or_else(|| {
                    next.filter(|n| *n > at)
                        .unwrap_or(at + CUE_LONGEST)
                        .min(at + CUE_LONGEST)
                });
                (at, end.max(at), text)
            })
            .collect())
    })())
}

/// The text of an ASS event as ffmpeg's decoders give it ("ReadOrder,Layer,Style,Name,MarginL,
/// MarginR,MarginV,Effect,Text"): what follows the eighth comma. A plain text rect is the text.
pub(super) fn ass_text(event: &str) -> &str {
    let mut rest = event;
    for _ in 0..8 {
        match rest.split_once(',') {
            Some((_, r)) => rest = r,
            None => return event,
        }
    }
    rest
}
