//! A picture's similar-pictures hashes, made from the file where it is so a client doesn't read
//! the whole photo over the network (gRPC `PictureHashes`). The decoding and hashing are
//! `fs_protocol::pictures`, Ferry's own, so Ferry keeps these beside the hashes it makes. The
//! picture decoded here is the AI model's too (`embedding`), as Ferry's is.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use fs_protocol::pictures::{self, Hashed, raw};

/// Pictures decoded no larger than this across for their hash: a JPEG at down to 1/8 of its
/// size, as Ferry decodes one.
const AT: u16 = 256;

/// The kinds hashed here, by extension; HEIF needs ffmpeg, which fsd hasn't.
const EXTS: &[&str] = &["jpg", "jpeg", "png", "gif", "webp", "bmp"];

/// The hashes of the picture at `path`, a file of `size` bytes.
pub fn hash(path: &Path, size: u64) -> Result<Hashed, String> {
    let (img, w, h) = decoded(path, size)?;
    Ok(pictures::hashed(&img, w, h))
}

/// The picture at `path` decoded small (`AT`) and upright, with its own size, upright.
pub fn decoded(path: &Path, size: u64) -> Result<(image::DynamicImage, u32, u32), String> {
    let name = path.to_string_lossy();
    let ext = name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    let mut file = File::open(path).map_err(|e| e.to_string())?;
    let (img, w, h) = if raw::is_raw(&name) {
        let mut read = |at: u64, len: usize| -> Option<Vec<u8>> { read_at(&mut file, at, len) };
        let p = raw::preview(size, &mut read).ok_or("this RAW file has no preview picture")?;
        let len = usize::try_from(p.len).map_err(|_| "the RAW's preview is too large")?;
        let jpeg = read_at(&mut file, p.at, len).ok_or("the RAW's preview couldn't be read")?;
        pictures::raw_image(&jpeg, raw::turn(&p, &jpeg), AT)
            .ok_or("the RAW's preview couldn't be decoded")?
    } else if EXTS.contains(&ext.as_str()) {
        if size > super::thumbnail::MOST_FILE {
            return Err("too large to hash".into());
        }
        let mut data = Vec::new();
        file.read_to_end(&mut data).map_err(|e| e.to_string())?;
        pictures::decode(&ext, &data, AT).ok_or("not a picture that could be decoded")?
    } else {
        return Err("not a kind of picture fsd hashes".into());
    };
    Ok((img, w, h))
}

fn read_at(file: &mut File, at: u64, len: usize) -> Option<Vec<u8>> {
    file.seek(SeekFrom::Start(at)).ok()?;
    let mut out = Vec::with_capacity(len.min(16 << 20));
    file.take(len as u64).read_to_end(&mut out).ok()?;
    Some(out)
}
