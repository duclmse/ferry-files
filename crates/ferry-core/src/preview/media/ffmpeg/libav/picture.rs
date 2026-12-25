//! A file's own picture: its cover or still, a grid of tiles put together, turned upright.

use super::*;

/// A picture of a still-image file (HEIC, HEIF, AVIF) as ffmpeg shows it: its tiles put
/// together (`xstack` in ffmpeg's tool), cropped and turned upright as the file says. Its width,
/// height and BGRA bytes.
pub(in crate::preview::media::ffmpeg) fn picture(url: &str) -> Option<Result<Picture, String>> {
    let av = av()?;
    Some((|| {
        let o = open(av, url)?;
        let (grid, stream) = best_picture(&o);
        let (w, h, px, matrix) = match (grid, stream) {
            (Some((g, _)), s) if s.is_none_or(|(_, ss)| g_score(g) >= ss) => tiled(&o, g)?,
            (_, Some((s, _))) => single(&o, s)?,
            _ => return Err("There's no picture in this file.".to_string()),
        };
        let (w, h, px) = match matrix {
            Some(m) => upright(w, h, px, &m),
            None => (w, h, px),
        };
        Ok((w, h, px))
    })())
}

/// A tile grid or stream, and its score.
pub(super) type Ranked = (P, i64);

/// How ffmpeg's tool ranks a picture: by its size, a default one first.
pub(super) fn score(w: c_int, h: c_int, default: bool) -> i64 {
    w.max(0) as i64 * h.max(0) as i64 + if default { 5_000_000 } else { 0 }
}

pub(super) fn g_score(g: P) -> i64 {
    // SAFETY: a tile grid group of the open context.
    unsafe {
        let tg = get::<P>(g, off::SG_PARAMS);
        score(
            get::<c_int>(tg, off::TG_WIDTH),
            get::<c_int>(tg, off::TG_HEIGHT),
            get::<c_int>(g, off::SG_DISPOSITION) & AV_DISPOSITION_DEFAULT != 0,
        )
    }
}

/// The file's biggest tile grid of more than one tile, and its biggest picture stream, each
/// with its score.
pub(super) fn best_picture(o: &Opened) -> (Option<Ranked>, Option<Ranked>) {
    // SAFETY: fields of the open context, its stream groups and streams.
    unsafe {
        let n = get::<u32>(o.fmt, off::FMT_NB_STREAM_GROUPS) as usize;
        let all = get::<*const P>(o.fmt, off::FMT_STREAM_GROUPS);
        let grid = (0..n)
            .map(|i| *all.add(i))
            .filter(|g| get::<c_int>(*g, off::SG_TYPE) == AV_STREAM_GROUP_PARAMS_TILE_GRID)
            .filter(|g| {
                let tg = get::<P>(*g, off::SG_PARAMS);
                !tg.is_null()
                    && get::<u32>(tg, off::TG_NB_TILES) > 1
                    && get::<c_int>(tg, off::TG_CODED_WIDTH) > 0
                    && get::<c_int>(tg, off::TG_CODED_HEIGHT) > 0
                    && get::<c_int>(tg, off::TG_WIDTH) > 0
                    && get::<c_int>(tg, off::TG_HEIGHT) > 0
            })
            .map(|g| (g, g_score(g)))
            .max_by_key(|g| g.1);
        let stream = o
            .streams()
            .into_iter()
            .filter(|s| {
                get::<c_int>(get::<P>(*s, off::ST_CODECPAR), off::PAR_CODEC_TYPE)
                    == AVMEDIA_TYPE_VIDEO
            })
            .map(|s| {
                let par = get::<P>(s, off::ST_CODECPAR);
                let default = get::<c_int>(s, off::ST_DISPOSITION) & AV_DISPOSITION_DEFAULT != 0;
                let sc = score(
                    get::<c_int>(par, off::PAR_WIDTH),
                    get::<c_int>(par, off::PAR_HEIGHT),
                    default,
                );
                (s, sc)
            })
            .max_by_key(|s| s.1);
        (grid, stream)
    }
}

/// The display matrix among `n` side data at `sd`, if there's one.
///
/// # Safety
/// `sd` points at `n` AVPacketSideData (or is null).
pub(super) unsafe fn display_matrix(sd: P, n: c_int) -> Option<[i32; 9]> {
    if sd.is_null() {
        return None;
    }
    (0..n.max(0) as usize).find_map(|i| {
        // SAFETY: as the caller promises.
        unsafe {
            let e = sd
                .cast::<u8>()
                .add(i * off::SIDE_DATA_SIZE)
                .cast::<c_void>();
            let data = get::<*const u8>(e, off::SD_DATA);
            (get::<c_int>(e, off::SD_TYPE) == AV_PKT_DATA_DISPLAYMATRIX
                && get::<usize>(e, off::SD_SIZE) >= 36
                && !data.is_null())
            .then(|| data.cast::<[i32; 9]>().read_unaligned())
        }
    })
}

/// The first frame of `stream`, decoded with `threads`, as BGRA at its own size.
pub(super) fn first_frame(o: &Opened, stream: P, threads: i64) -> Result<Picture, String> {
    let av = o.av;
    let d = Decoder::of(av, stream, threads)?;
    let b = Buffers::new(av)?;
    let mut out = None;
    // SAFETY: ffmpeg's calls on what `o`, `d` and `b` hold.
    unsafe {
        let index = get::<c_int>(stream, off::ST_INDEX);
        let mut take = |frame: P| -> bool {
            let (w, h) = (
                get::<c_int>(frame, off::FRAME_WIDTH),
                get::<c_int>(frame, off::FRAME_HEIGHT),
            );
            if w > 0 && h > 0 {
                let (w, h) = (w as u32, h as u32);
                out = Scaler::new(av, w, h).scale(frame).map(|px| (w, h, px));
            }
            (av.av_frame_unref)(frame);
            out.is_some()
        };
        let mut done = false;
        while !done && (av.av_read_frame)(o.fmt, b.pkt) >= 0 {
            if get::<c_int>(b.pkt, off::PKT_STREAM_INDEX) == index {
                (av.avcodec_send_packet)(d.ctx, b.pkt);
                // A still is one packet: what the decoder holds comes out after it.
                (av.avcodec_send_packet)(d.ctx, null_mut());
                done = (av.avcodec_receive_frame)(d.ctx, b.frame) >= 0 && take(b.frame);
            }
            (av.av_packet_unref)(b.pkt);
        }
    }
    out.ok_or_else(|| "There's no picture in this file.".to_string())
}

impl Decoder {
    pub(super) fn of(av: &'static Av, stream: P, threads: i64) -> Result<Decoder, String> {
        decoder(av, stream, false, threads)
    }
}

/// A picture held in one stream, and its display matrix.
pub(super) type Decoded = (u32, u32, Vec<u8>, Option<[i32; 9]>);

pub(super) fn single(o: &Opened, stream: P) -> Result<Decoded, String> {
    o.only(stream);
    let (w, h, px) = first_frame(o, stream, 0)?;
    // SAFETY: the stream's own parameters and their side data.
    let m = unsafe {
        let par = get::<P>(stream, off::ST_CODECPAR);
        display_matrix(
            get::<P>(par, off::PAR_CODED_SIDE_DATA),
            get::<c_int>(par, off::PAR_NB_CODED_SIDE_DATA),
        )
    };
    Ok((w, h, px, m))
}

/// A tile grid's picture: each tile decoded (they're small, one thread each, a few at once)
/// and put in its place on the grid's background, then cropped to the picture.
pub(super) fn tiled(o: &Opened, g: P) -> Result<Decoded, String> {
    // SAFETY: fields of the tile grid group, its offsets and streams.
    let (cw, ch, bg, crop, tiles, m) = unsafe {
        let tg = get::<P>(g, off::SG_PARAMS);
        let n = get::<u32>(tg, off::TG_NB_TILES) as usize;
        let offsets = get::<*const u8>(tg, off::TG_OFFSETS);
        let streams = get::<*const P>(g, off::SG_STREAMS);
        let nb_streams = get::<u32>(g, off::SG_NB_STREAMS) as usize;
        let mut tiles: Vec<(P, i32, i32)> = vec![];
        for i in 0..n {
            let e = offsets.add(i * off::TG_OFFSET_SIZE).cast::<c_void>();
            let idx = get::<u32>(e, 0) as usize;
            if idx < nb_streams {
                tiles.push((*streams.add(idx), get::<i32>(e, 4), get::<i32>(e, 8)));
            }
        }
        let bg = get::<[u8; 4]>(tg, off::TG_BACKGROUND);
        (
            get::<c_int>(tg, off::TG_CODED_WIDTH) as usize,
            get::<c_int>(tg, off::TG_CODED_HEIGHT) as usize,
            // RGBA to BGRA.
            [bg[2], bg[1], bg[0], bg[3]],
            (
                get::<c_int>(tg, off::TG_HORIZONTAL_OFFSET).max(0) as usize,
                get::<c_int>(tg, off::TG_VERTICAL_OFFSET).max(0) as usize,
                get::<c_int>(tg, off::TG_WIDTH) as usize,
                get::<c_int>(tg, off::TG_HEIGHT) as usize,
            ),
            tiles,
            display_matrix(
                get::<P>(tg, off::TG_CODED_SIDE_DATA),
                get::<c_int>(tg, off::TG_NB_CODED_SIDE_DATA),
            ),
        )
    };
    if cw.saturating_mul(ch) > MAX_PIXELS {
        return Err("This picture is too big to show.".into());
    }
    let mut canvas: Vec<u8> = bg.iter().copied().cycle().take(cw * ch * 4).collect();
    // Each tile is one packet: read in the file's order, decoded as it comes.
    let index_of = |s: P| unsafe { get::<c_int>(s, off::ST_INDEX) };
    let av = o.av;
    for s in o.streams() {
        let tile = tiles.iter().any(|t| t.0 == s);
        // SAFETY: a field of the open context's stream, for the caller to set.
        unsafe { put::<c_int>(s, off::ST_DISCARD, if tile { 0 } else { AVDISCARD_ALL }) };
    }
    let b = Buffers::new(av)?;
    let mut packets: Vec<(c_int, Packet)> = vec![];
    // SAFETY: ffmpeg's calls on what `o` and `b` hold; each packet kept takes the read one's data.
    unsafe {
        while (av.av_read_frame)(o.fmt, b.pkt) >= 0 {
            let i = get::<c_int>(b.pkt, off::PKT_STREAM_INDEX);
            if !packets.iter().any(|p| p.0 == i) && tiles.iter().any(|t| index_of(t.0) == i) {
                let p = Packet((av.av_packet_alloc)());
                if !p.0.is_null() {
                    (av.av_packet_move_ref)(p.0, b.pkt);
                    packets.push((i, p));
                }
            }
            (av.av_packet_unref)(b.pkt);
        }
    }
    let jobs: Vec<(SendP, Option<SendP>)> = tiles
        .iter()
        .map(|(s, _, _)| {
            let pkt = packets.iter().find(|p| p.0 == index_of(*s));
            (SendP(*s), pkt.map(|p| SendP(p.1.0)))
        })
        .collect();
    let per_thread = jobs.len().div_ceil(8).max(1);
    let decoded: Vec<Option<Picture>> = std::thread::scope(|sc| {
        let running: Vec<_> = jobs
            .chunks(per_thread)
            .map(|chunk| {
                sc.spawn(move || {
                    chunk
                        .iter()
                        .map(|(s, p)| tile_picture(av, s.0, p.as_ref()?.0))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        running
            .into_iter()
            .flat_map(|j| j.join().unwrap_or_default())
            .collect()
    });
    for ((_, x, y), pic) in tiles.iter().zip(decoded) {
        let Some((tw, th, px)) = pic else { continue };
        let (tw, th) = (tw as usize, th as usize);
        for row in 0..th {
            let cy = *y as isize + row as isize;
            if cy < 0 || cy as usize >= ch {
                continue;
            }
            let x0 = (*x).max(0) as usize;
            let skip = (x0 as isize - *x as isize) as usize;
            if x0 >= cw || skip >= tw {
                continue;
            }
            let n = (tw - skip).min(cw - x0);
            let from = &px[(row * tw + skip) * 4..][..n * 4];
            canvas[(cy as usize * cw + x0) * 4..][..n * 4].copy_from_slice(from);
        }
    }
    let (cx, cy, w, h) = crop;
    let (w, h) = (w.min(cw.saturating_sub(cx)), h.min(ch.saturating_sub(cy)));
    if w == 0 || h == 0 {
        return Err("There's no picture in this file.".into());
    }
    let px = if (cx, cy, w, h) == (0, 0, cw, ch) {
        canvas
    } else {
        let mut out = Vec::with_capacity(w * h * 4);
        for row in cy..cy + h {
            out.extend_from_slice(&canvas[(row * cw + cx) * 4..][..w * 4]);
        }
        out
    };
    Ok((w as u32, h as u32, px, m))
}

/// The most pixels a picture put together from tiles may have (16k × 16k).
pub(super) const MAX_PIXELS: usize = 1 << 28;

/// A pointer handed to a tile's thread: each tile's stream and packet are used by one thread.
pub(super) struct SendP(P);

// SAFETY: see `SendP`.
unsafe impl Send for SendP {}

// SAFETY: see `SendP`: the threads share the list, but each uses only its own tiles.
unsafe impl Sync for SendP {}

/// A packet of ours, freed when dropped.
pub(super) struct Packet(P);

impl Drop for Packet {
    fn drop(&mut self) {
        if let Some(av) = av() {
            // SAFETY: a packet made by `av_packet_alloc`, freed once.
            unsafe { (av.av_packet_free)(&mut self.0) };
        }
    }
}

/// One tile: its packet decoded with a decoder of its own, as BGRA.
pub(super) fn tile_picture(av: &'static Av, stream: P, pkt: P) -> Option<Picture> {
    let d = Decoder::of(av, stream, 1).ok()?;
    let frame = Buffers::new(av).ok()?;
    // SAFETY: ffmpeg's calls on the tile's own decoder, packet and frame.
    unsafe {
        (av.avcodec_send_packet)(d.ctx, pkt);
        (av.avcodec_send_packet)(d.ctx, null_mut());
        if (av.avcodec_receive_frame)(d.ctx, frame.frame) < 0 {
            return None;
        }
        let w = get::<c_int>(frame.frame, off::FRAME_WIDTH);
        let h = get::<c_int>(frame.frame, off::FRAME_HEIGHT);
        if w <= 0 || h <= 0 {
            return None;
        }
        let px = Scaler::new(av, w as u32, h as u32).scale(frame.frame)?;
        Some((w as u32, h as u32, px))
    }
}

/// The picture turned as ffmpeg's tool turns it for its display matrix (`autorotate`): by
/// quarter turns, flipped as the matrix says. Other angles are left as they are.
pub(super) fn upright(w: u32, h: u32, px: Vec<u8>, m: &[i32; 9]) -> (u32, u32, Vec<u8>) {
    let f = |v: i32| v as f64 / 65536.0;
    let (s0, s1) = (f(m[0]).hypot(f(m[3])), f(m[1]).hypot(f(m[4])));
    if s0 == 0.0 || s1 == 0.0 {
        return (w, h, px);
    }
    // av_display_rotation_get, and fftools' get_rotation.
    let mut theta = (f(m[1]) / s1).atan2(f(m[0]) / s0).to_degrees().round();
    theta -= 360.0 * (theta / 360.0 + 0.9 / 360.0).floor();
    let near = |a: f64| (theta - a).abs() < 1.0;
    let (wu, hu) = (w as usize, h as usize);
    // Each output pixel's source, for an output of `ow` columns.
    let remap = |ow: usize, oh: usize, src: &dyn Fn(usize, usize) -> (usize, usize)| {
        let mut out = vec![0u8; ow * oh * 4];
        for y in 0..oh {
            for x in 0..ow {
                let (sx, sy) = src(x, y);
                out[(y * ow + x) * 4..][..4].copy_from_slice(&px[(sy * wu + sx) * 4..][..4]);
            }
        }
        out
    };
    if near(90.0) {
        let out = if m[3] > 0 {
            remap(hu, wu, &|x, y| (y, x))
        } else {
            remap(hu, wu, &|x, y| (y, hu - 1 - x))
        };
        (h, w, out)
    } else if near(270.0) {
        let out = if m[3] < 0 {
            remap(hu, wu, &|x, y| (wu - 1 - y, hu - 1 - x))
        } else {
            remap(hu, wu, &|x, y| (wu - 1 - y, x))
        };
        (h, w, out)
    } else if near(180.0) || near(0.0) || near(360.0) {
        let hflip = near(180.0) && m[0] < 0;
        let vflip = m[4] < 0;
        if !hflip && !vflip {
            return (w, h, px);
        }
        let out = remap(wu, hu, &|x, y| {
            (
                if hflip { wu - 1 - x } else { x },
                if vflip { hu - 1 - y } else { y },
            )
        });
        (w, h, out)
    } else {
        (w, h, px)
    }
}
