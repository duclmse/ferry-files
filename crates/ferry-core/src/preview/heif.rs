//! What a HEIC, HEIF or AVIF photo carries beside its picture, which ffmpeg doesn't give: its
//! EXIF block and its colour profile, read from the file's boxes. Every size read from the file
//! is checked against it.

/// A box's kind and body, and what follows it.
fn next_box(d: &[u8]) -> Option<([u8; 4], &[u8], &[u8])> {
    let len = u32::from_be_bytes(d.get(..4)?.try_into().ok()?);
    let kind = d.get(4..8)?.try_into().ok()?;
    let (head, len) = match len {
        // To the end of the file.
        0 => (8, d.len()),
        1 => {
            let long = u64::from_be_bytes(d.get(8..16)?.try_into().ok()?);
            (16, usize::try_from(long).ok()?)
        }
        n => (8, n as usize),
    };
    Some((kind, d.get(head..len)?, &d[len..]))
}

/// The bodies of the boxes in `d` of this kind.
fn boxes<'a>(mut d: &'a [u8], kind: &[u8; 4]) -> Vec<&'a [u8]> {
    let mut out = vec![];
    while let Some((k, body, rest)) = next_box(d) {
        if &k == kind {
            out.push(body);
        }
        d = rest;
    }
    out
}

fn first<'a>(d: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    boxes(d, kind).first().copied()
}

/// Numbers read one after another.
struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    /// The next `n` bytes (8 at most) as a number, the biggest first; 0 for none.
    fn num(&mut self, n: usize) -> Option<u64> {
        let (b, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(b.iter().fold(0, |v, b| v << 8 | *b as u64))
    }
}

/// The boxes of the file's `meta` box, past its version.
fn meta(data: &[u8]) -> Option<&[u8]> {
    first(data, b"meta")?.get(4..)
}

/// The number of the item that holds the EXIF block.
fn exif_item(meta: &[u8]) -> Option<u64> {
    let iinf = first(meta, b"iinf")?;
    let entries = iinf.get(if *iinf.first()? == 0 { 6 } else { 8 }..)?;
    boxes(entries, b"infe").into_iter().find_map(|e| {
        let mut r = Reader(e);
        let version = r.num(1)?;
        r.num(3)?;
        let id = r.num(if version >= 3 { 4 } else { 2 })?;
        r.num(2)?;
        (version >= 2 && r.0.starts_with(b"Exif")).then_some(id)
    })
}

/// Where the item `want` is in the file, when it's in one piece there.
fn place(meta: &[u8], want: u64) -> Option<(u64, u64)> {
    let mut r = Reader(first(meta, b"iloc")?);
    let version = r.num(1)?;
    r.num(3)?;
    let (a, b) = (r.num(1)? as usize, r.num(1)? as usize);
    let (offset, length, base) = (a >> 4, a & 15, b >> 4);
    let index = if version > 0 { b & 15 } else { 0 };
    if [offset, length, base, index].iter().any(|n| *n > 8) {
        return None;
    }
    let wide = if version < 2 { 2 } else { 4 };
    for _ in 0..r.num(wide)? {
        let id = r.num(wide)?;
        let how = if version > 0 { r.num(2)? & 15 } else { 0 };
        r.num(2)?;
        let from = r.num(base)?;
        let pieces = r.num(2)?;
        let mut at = None;
        for _ in 0..pieces {
            r.num(index)?;
            at = Some((from.checked_add(r.num(offset)?)?, r.num(length)?));
        }
        if id == want {
            return at.filter(|_| how == 0 && pieces == 1);
        }
    }
    None
}

/// The EXIF block (a TIFF structure) of the photo in `data`, a whole file.
pub fn exif(data: &[u8]) -> Option<Vec<u8>> {
    let meta = meta(data)?;
    let (at, len) = place(meta, exif_item(meta)?)?;
    let at = usize::try_from(at).ok()?;
    let item = data.get(at..at.checked_add(usize::try_from(len).ok()?)?)?;
    // How far on the TIFF structure starts ("Exif\0\0" is before it), then that many bytes.
    let skip = u32::from_be_bytes(item.get(..4)?.try_into().ok()?) as usize;
    let tiff = item.get(skip.checked_add(4)?..)?;
    (tiff.starts_with(b"II\x2a\0") || tiff.starts_with(b"MM\0\x2a")).then(|| tiff.to_vec())
}

/// The colour profile of the photo in `data`: the one in the file, or one made from the numbers
/// that name its colours (a Display P3 photo can have only those). None for sRGB, which is what
/// a picture without a profile is taken for, and for colours not known.
pub fn icc(data: &[u8]) -> Option<Vec<u8>> {
    let props = first(first(meta(data)?, b"iprp")?, b"ipco")?;
    let colr = boxes(props, b"colr");
    // The first one for a colour picture: the photo's tiles share theirs, and the others are of
    // what goes with it (a depth or gain map).
    let whole = |c: &&[u8]| {
        let icc = c.strip_prefix(b"prof").or(c.strip_prefix(b"rICC"))?;
        (icc.get(16..20)? == b"RGB ").then(|| icc.to_vec())
    };
    if let Some(icc) = colr.iter().find_map(whole) {
        return Some(icc);
    }
    let named = colr.iter().find_map(|c| {
        let mut r = Reader(c.strip_prefix(b"nclx")?);
        Some((r.num(2)?, r.num(2)?))
    })?;
    // Display P3's colours, with sRGB's curve.
    (named == (12, 13))
        .then(|| moxcms::ColorProfile::new_display_p3().encode().ok())
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boxed(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let len = (body.len() + 8) as u32;
        [&len.to_be_bytes()[..], kind, body].concat()
    }

    /// A HEIC without a picture: an EXIF block and `colr`.
    fn photo(tiff: &[u8], colr: &[u8]) -> Vec<u8> {
        let infe = boxed(b"infe", b"\x02\0\0\0\0\x07\0\0Exif\0");
        let iinf = boxed(b"iinf", &[&b"\0\0\0\0\0\x01"[..], &infe].concat());
        let iprp = boxed(b"iprp", &boxed(b"ipco", &boxed(b"colr", colr)));
        let item = [&b"\0\0\0\x06Exif\0\0"[..], tiff].concat();
        let make = |at: u32| {
            let mut iloc = b"\0\0\0\0\x44\0\0\x01\0\x07\0\0\0\x01".to_vec();
            iloc.extend(at.to_be_bytes());
            iloc.extend((item.len() as u32).to_be_bytes());
            let body = [&b"\0\0\0\0"[..], &iinf, &iprp, &boxed(b"iloc", &iloc)].concat();
            [boxed(b"ftyp", b"heic\0\0\0\0"), boxed(b"meta", &body)].concat()
        };
        let at = make(0).len() as u32 + 8;
        [make(at), boxed(b"mdat", &item)].concat()
    }

    #[test]
    fn details_and_colours_are_found() {
        let mut icc_block = vec![0; 128];
        icc_block[16..20].copy_from_slice(b"RGB ");
        let p = photo(b"MM\0\x2a\0\0\0\x08", &[&b"prof"[..], &icc_block].concat());
        assert_eq!(exif(&p).unwrap(), b"MM\0\x2a\0\0\0\x08");
        assert_eq!(icc(&p).unwrap(), icc_block);
        // Every way of cutting it short is only a no.
        for n in 0..p.len() {
            let _ = (exif(&p[..n]), icc(&p[..n]));
        }
        let named = |a: u8| photo(b"", &[b'n', b'c', b'l', b'x', 0, a, 0, 13, 0, 1, 128]);
        assert!(moxcms::ColorProfile::new_from_slice(&icc(&named(12)).unwrap()).is_ok());
        assert_eq!(icc(&named(1)), None);
        assert_eq!(exif(&named(1)), None);
    }
}
