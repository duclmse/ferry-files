//! A JPEG's EXIF block, the little of it pictures need: how the camera was held, the photo's
//! size and where the camera's own small picture is.

/// What a JPEG's EXIF block says: where its embedded picture is in the file (start, length), the
/// photo's size in pixels as stored (before turning), and its orientation (1 when upright).
#[derive(Debug, Default, PartialEq)]
pub struct Exif {
    pub thumb: Option<(usize, usize)>,
    pub size: Option<(u32, u32)>,
    pub orientation: u8,
}

/// The EXIF block of the JPEG starting `data`, if there's one before the image data.
pub fn exif(data: &[u8]) -> Option<Exif> {
    if data.get(..2)? != [0xFF, 0xD8] {
        return None;
    }
    let mut at = 2;
    loop {
        if *data.get(at)? != 0xFF {
            return None;
        }
        let marker = *data.get(at + 1)?;
        match marker {
            0xFF => at += 1, // Padding.
            0x01 | 0xD0..=0xD7 => at += 2,
            0xD9 | 0xDA => return None, // The image itself: no EXIF before it.
            _ => {
                let len = u16::from_be_bytes([*data.get(at + 2)?, *data.get(at + 3)?]) as usize;
                if marker == 0xE1 {
                    let body = data.get(at + 4..at + 2 + len)?;
                    if let Some(tiff) = body.strip_prefix(b"Exif\0\0") {
                        return read_tiff(tiff, at + 10);
                    }
                }
                at += 2 + len;
            }
        }
    }
}

/// The EXIF fields `Exif` has, from its TIFF structure `t`, which starts at `base` in the file.
fn read_tiff(t: &[u8], base: usize) -> Option<Exif> {
    let le = match t.get(..2)? {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let u16_at = |o: usize| {
        t.get(o..o + 2).map(|b| {
            if le {
                u16::from_le_bytes([b[0], b[1]])
            } else {
                u16::from_be_bytes([b[0], b[1]])
            }
        })
    };
    let u32_at = |o: usize| {
        t.get(o..o + 4).map(|b| {
            let b = [b[0], b[1], b[2], b[3]];
            if le {
                u32::from_le_bytes(b)
            } else {
                u32::from_be_bytes(b)
            }
        })
    };
    // A directory's (tag, value) pairs (a SHORT's or LONG's value; offsets for the rest), and
    // where the next directory is (0 for none).
    let dir = |o: usize| -> Option<(Vec<(u16, u32)>, usize)> {
        let n = u16_at(o)? as usize;
        let fields = (0..n.min(512))
            .filter_map(|i| {
                let f = o + 2 + i * 12;
                let v = if u16_at(f + 2)? == 3 {
                    u16_at(f + 8)? as u32
                } else {
                    u32_at(f + 8)?
                };
                Some((u16_at(f)?, v))
            })
            .collect();
        Some((fields, u32_at(o + 2 + n * 12).unwrap_or(0) as usize))
    };
    let get = |fields: &[(u16, u32)], tag: u16| fields.iter().find(|f| f.0 == tag).map(|f| f.1);
    let (ifd0, next) = dir(u32_at(4)? as usize)?;
    let mut x = Exif {
        orientation: get(&ifd0, 0x0112).map_or(1, |o| o as u8),
        ..Exif::default()
    };
    if let Some((sub, _)) = get(&ifd0, 0x8769).and_then(|o| dir(o as usize)) {
        x.size = get(&sub, 0xA002)
            .zip(get(&sub, 0xA003))
            .filter(|&(w, h)| w > 0 && h > 0);
    }
    if next != 0 {
        if let Some((ifd1, _)) = dir(next) {
            if let Some((o, n)) = get(&ifd1, 0x0201).zip(get(&ifd1, 0x0202)) {
                let (o, n) = (o as usize, n as usize);
                if n > 0 && t.get(o..o + n).is_some() {
                    x.thumb = Some((base + o, n));
                }
            }
        }
    }
    Some(x)
}

/// The EXIF orientation of the JPEG starting `data` (1, upright, when it has none).
pub fn orientation(data: &[u8]) -> u8 {
    exif(data).map_or(1, |x| x.orientation)
}
