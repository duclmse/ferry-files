//! An EPUB read in the preview without opening it for editing: its title, contents list and
//! cover, then one chapter at a time. Only those files are unpacked, read by range from the ZIP,
//! not the whole book.

use crate::books::epub::{Book, ChapterRef, Found, Meta, Query};
use crate::device::Device;
use crate::preview::archive;
use crate::preview::media::Read;

/// A file in a book bigger than this unpacked isn't read.
pub const UNPACK_MAX: u64 = 64 * 1024 * 1024;

pub struct Contents {
    pub title: String,
    /// The package document's details (authors, publisher…); empty when it has none.
    pub meta: Meta,
    pub chapters: Vec<ChapterRef>,
    /// The cover's bytes and type, when asked for and the book names one.
    pub cover: Option<(Vec<u8>, String)>,
}

/// The book's title, chapters and (with `cover`) its cover, from its ZIP directory, package
/// document and table of contents (and the cover's file).
pub fn contents(dev: &Device, path: &str, size: u64, cover: bool) -> Result<Contents, String> {
    let mut read = |at: u64, len: u64| dev.read_range(path, at, len).map_err(|e| e.to_string());
    contents_in(size, &mut read, cover)
}

/// `contents` of a book `size` bytes long, read with `read`.
pub fn contents_in(size: u64, read: &mut Read, cover: bool) -> Result<Contents, String> {
    archive::unpack_each(size, read, UNPACK_MAX, |get| {
        let book = Book::contents_only(get)?;
        let cover = cover
            .then(|| book.cover_named())
            .flatten()
            .and_then(|at| get(&at).ok().map(|d| (d, book.media_type(&at))));
        let meta = book.meta().unwrap_or_default();
        Ok(Contents {
            title: meta.title.clone(),
            meta,
            chapters: book.chapters()?,
            cover,
        })
    })?
}

/// The chapter at `chapter` (its path in the book), as it is in the book.
pub fn chapter(dev: &Device, path: &str, size: u64, chapter: &str) -> Result<Vec<u8>, String> {
    let mut read = |at: u64, len: u64| dev.read_range(path, at, len).map_err(|e| e.to_string());
    archive::unpack(size, &mut read, chapter, UNPACK_MAX)
}

/// Files read from a book: each one's path and bytes.
pub type Files = Vec<(String, Vec<u8>)>;

/// The chapter at `chapter`, and those of the files `more` names from it (its pictures) that can
/// be read, by path; the ZIP's directory is read once.
pub fn chapter_with(
    dev: &Device,
    path: &str,
    size: u64,
    chapter: &str,
    more: impl FnOnce(&[u8]) -> Vec<String>,
) -> Result<(Vec<u8>, Files), String> {
    let mut read = |at: u64, len: u64| dev.read_range(path, at, len).map_err(|e| e.to_string());
    archive::unpack_each(size, &mut read, UNPACK_MAX, |get| {
        let ch = get(chapter)?;
        let files = more(&ch)
            .into_iter()
            .filter_map(|p| get(&p).ok().map(|d| (p, d)))
            .collect();
        Ok((ch, files))
    })?
}

/// Finds `query` in the book's chapters, reading only their text, by range.
pub fn find(dev: &Device, path: &str, size: u64, query: &Query) -> Result<Found, String> {
    let mut read = |at: u64, len: u64| dev.read_range(path, at, len).map_err(|e| e.to_string());
    find_in(size, &mut read, query)
}

/// `find` in a book `size` bytes long, read with `read`.
pub fn find_in(size: u64, read: &mut Read, query: &Query) -> Result<Found, String> {
    archive::unpack_each(size, read, UNPACK_MAX, |get| Book::with_chapters(get))??.find(query)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn book() -> Vec<u8> {
        let opf = r#"<package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Peeked</dc:title><meta name="cover" content="cv"/></metadata>
<manifest><item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/><item id="a" href="a.xhtml" media-type="application/xhtml+xml"/><item id="cv" href="c.png" media-type="image/png" properties="cover-image"/></manifest>
<spine><itemref idref="a"/></spine></package>"#;
        let nav = r#"<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops"><body><nav epub:type="toc"><ol><li><a href="a.xhtml">First</a></li></ol></nav></body></html>"#;
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let o = zip::write::SimpleFileOptions::default();
        for (n, d) in [
            ("mimetype", "application/epub+zip"),
            (
                "META-INF/container.xml",
                r#"<container><rootfiles><rootfile full-path="content.opf"/></rootfiles></container>"#,
            ),
            ("content.opf", opf),
            ("nav.xhtml", nav),
            ("a.xhtml", "<html><body><p>Hi</p></body></html>"),
            ("c.png", "PNG"),
        ] {
            w.start_file(n, o).unwrap();
            w.write_all(d.as_bytes()).unwrap();
        }
        w.finish().unwrap().into_inner()
    }

    #[test]
    fn a_book_is_peeked_at_without_its_chapters() {
        let data = book();
        let mut read = |at: u64, len: u64| {
            Ok(data[at as usize..(at + len).min(data.len() as u64) as usize].to_vec())
        };
        let c = contents_in(data.len() as u64, &mut read, true).unwrap();
        assert_eq!(c.title, "Peeked");
        assert_eq!(c.chapters.len(), 1);
        assert_eq!(c.chapters[0].label, "First");
        assert_eq!(c.cover, Some((b"PNG".to_vec(), "image/png".to_string())));
        let c = contents_in(data.len() as u64, &mut read, false).unwrap();
        assert!(c.cover.is_none());
    }

    #[test]
    fn a_book_is_searched_without_opening_it() {
        let data = book();
        let mut read = |at: u64, len: u64| {
            Ok(data[at as usize..(at + len).min(data.len() as u64) as usize].to_vec())
        };
        let q = Query {
            find: "hi".into(),
            replace: String::new(),
            match_case: false,
            whole_word: false,
            regex: false,
            preserve_case: false,
        };
        let f = find_in(data.len() as u64, &mut read, &q).unwrap();
        assert_eq!(f.total, 1);
        assert_eq!(f.hits[0].path, "a.xhtml");
    }
}
