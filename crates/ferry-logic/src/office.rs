//! Spreadsheets (.xlsx, .xlsm) and Word documents (.docx) for the preview: enough to show the
//! content right, not to match Office. Both are ZIPs of XML, read here with the `zip` crate and a
//! small scanner (`scan`), so there is no library to build and the file is read once, in memory,
//! with every part capped (a small ZIP can unpack to gigabytes).
//!
//! Not read: the old binary .xls and .doc, and OpenDocument's .ods and .odt. They keep showing as
//! any other file.
//!
//! CSV and other delimited text can be read as a sheet too (`delimited`), to be shown as a table.

use std::io::{Cursor, Read};

mod delimited;
mod docx;
mod picture_size;
mod scan;
mod xlsx;

pub use delimited::{is_delimited, read_delimited, DELIMITED_MAX};
pub use docx::{
    Align, Block, Doc, Line, ListMark, Page, Para, Pic, Picture, Run, Table, TableCell,
};
pub use xlsx::{Cell, Kind, Merge, More, Sheet, Workbook, ROWS_MAX};

/// Whether a file of this extension (lower case) is read here.
pub fn is_sheet(ext: &str) -> bool {
    matches!(ext, "xlsx" | "xlsm")
}

pub fn is_doc(ext: &str) -> bool {
    ext == "docx"
}

/// The biggest file read at all, packed.
pub const MAX_FILE: u64 = 100 * 1024 * 1024;
/// What one small XML part may unpack to, a sheet's, and all the parts read together.
const PART_MAX: u64 = 24 * 1024 * 1024;
const SHEET_MAX: u64 = 96 * 1024 * 1024;
const TOTAL_MAX: u64 = 256 * 1024 * 1024;

/// Why a file is too big to read, in words for the preview.
pub fn too_big(what: &str, size: u64) -> String {
    format!(
        "This {what} is too big to preview ({} MB).",
        size.div_ceil(1024 * 1024)
    )
}

/// What a ZIP is read from: bytes in memory, or a reader over a file on a device.
pub trait Source: Read + std::io::Seek {}
impl<T: Read + std::io::Seek> Source for T {}

/// The ZIP inside a file.
type Zip<'a> = zip::ZipArchive<Box<dyn Source + 'a>>;

fn open_zip<'a>(mut src: Box<dyn Source + 'a>, what: &str) -> Result<Zip<'a>, String> {
    // Password-protected Office files are not ZIPs but an old "compound file".
    let mut head = [0u8; 4];
    let got = src.read(&mut head).unwrap_or(0);
    if head[..got].starts_with(&[0xD0, 0xCF, 0x11, 0xE0]) && got == 4 {
        return Err(format!(
            "This {what} is password protected, so it can't be previewed."
        ));
    }
    src.rewind()
        .map_err(|_| format!("This {what} can't be read; it may be damaged."))?;
    zip::ZipArchive::new(src).map_err(|_| format!("This {what} can't be read; it may be damaged."))
}

/// What has been unpacked so far, against the total allowed.
struct Budget {
    left: u64,
    what: &'static str,
    packed: u64,
}

impl Budget {
    fn new(what: &'static str, packed: u64) -> Budget {
        Budget {
            left: TOTAL_MAX,
            what,
            packed,
        }
    }

    /// The part `name` as bytes, none if the file has no such part. Past `cap` (or the total
    /// budget) it's an error, since cutting XML or a picture short would only show garbage.
    fn bytes(
        &mut self,
        zip: &mut Zip<'_>,
        name: &str,
        cap: u64,
    ) -> Result<Option<Vec<u8>>, String> {
        let f = match zip.by_name(name) {
            Ok(f) => f,
            Err(zip::result::ZipError::FileNotFound) => return Ok(None),
            Err(e) if e.to_string().to_lowercase().contains("password") => {
                return Err(format!(
                    "This {} is password protected, so it can't be previewed.",
                    self.what
                ))
            }
            Err(_) => {
                return Err(format!(
                    "This {} can't be read; it may be damaged.",
                    self.what
                ))
            }
        };
        let cap = cap.min(self.left);
        let mut out = Vec::new();
        f.take(cap + 1)
            .read_to_end(&mut out)
            .map_err(|_| format!("This {} can't be read; it may be damaged.", self.what))?;
        if out.len() as u64 > cap {
            return Err(too_big(self.what, self.packed));
        }
        self.left -= out.len() as u64;
        Ok(Some(out))
    }

    fn text(&mut self, zip: &mut Zip<'_>, name: &str, cap: u64) -> Result<Option<String>, String> {
        Ok(self.bytes(zip, name, cap)?.map(|b| {
            let s = String::from_utf8_lossy(&b).into_owned();
            s.strip_prefix('\u{feff}').map(String::from).unwrap_or(s)
        }))
    }
}

/// Reads a spreadsheet's sheets: their cells as shown, merged ranges and column widths.
pub fn read_sheet(data: Vec<u8>) -> Result<Workbook, String> {
    let packed = data.len() as u64;
    read_sheet_from(Cursor::new(data), packed)
}

/// As `read_sheet`, reading the file (`packed` bytes) from `src`, a part at a time.
pub fn read_sheet_from(src: impl Source, packed: u64) -> Result<Workbook, String> {
    xlsx::read(open_zip(Box::new(src), "spreadsheet")?, packed)
}

/// Reads a Word document's text, tables and pictures.
pub fn read_doc(data: Vec<u8>) -> Result<Doc, String> {
    let packed = data.len() as u64;
    read_doc_from(Cursor::new(data), packed)
}

/// As `read_doc`, reading the file (`packed` bytes) from `src`, a part at a time.
pub fn read_doc_from(src: impl Source, packed: u64) -> Result<Doc, String> {
    docx::read(open_zip(Box::new(src), "document")?, packed)
}

/// A part's relationships (`_rels/x.rels`): id, target and whether the target is outside the file.
fn rels(xml: &str) -> Vec<(String, String, bool)> {
    use scan::{attr, Ev, Scan};
    Scan::new(xml)
        .filter_map(|e| match e {
            Ev::Open {
                name: "Relationship",
                attrs,
                ..
            } => Some((
                attr(attrs, "Id")?,
                attr(attrs, "Target")?,
                attr(attrs, "TargetMode").is_some_and(|m| m.eq_ignore_ascii_case("External")),
            )),
            _ => None,
        })
        .collect()
}

/// Where `target`, a relationship's target, is in the ZIP, from the folder of the part that names
/// it ("xl", "word"): "../media/a.png" from "word/x" is "word/media/a.png", and "/xl/a.xml" is
/// from the root.
fn resolve(dir: &str, target: &str) -> String {
    let mut parts: Vec<&str> = if target.starts_with('/') {
        vec![]
    } else {
        dir.split('/').filter(|p| !p.is_empty()).collect()
    };
    for p in target.split('/') {
        match p {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    parts.join("/")
}

#[cfg(test)]
mod tests;
