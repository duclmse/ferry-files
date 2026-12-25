//! A PDF with its password taken off. PDFium, which knows every way a PDF is encrypted that Ferry
//! can open, writes it with nothing encrypted; it writes each object apart, with those not in use,
//! so it's then written again as Ferry writes PDFs (`pdf_write.rs`), and read back.

use super::pdf_file::{Dict, PdfFile, catalog, encrypted};
use super::pdf_outline::{Temp, signed};
use super::pdf_pages::fetch;
use super::pdf_write::{Files, Job, Made, Watch, write};
use super::pdfium::{Doc, Input, PdfRead, open_input, open_locked};
use super::{password, pdf, pdfium};
use crate::Device;
use std::fs::File;
use std::io::{BufReader, BufWriter, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;

/// A PDF without its password.
pub struct Unlocked {
    pub made: Made,
    /// It's digitally signed, which holds only for the file with its password.
    pub signed: bool,
}

/// Whether the PDF at `path`, of `size` bytes, is encrypted: it has a password, to open it or to
/// do more than read it. Only what says so is read, from any device; false when it can't be read.
pub fn is_locked(dev: &Arc<Device>, path: &str, size: u64) -> bool {
    let reader = || -> Option<Box<dyn PdfRead>> {
        if dev.kind() == "pc" && !crate::inside::is_inside(path) {
            return Some(Box::new(opened(&crate::platform::native(path)).ok()?));
        }
        let part = crate::device_reader::PartReader::new(dev.clone(), path, 0, size);
        Some(Box::new(part))
    };
    let Some(r) = reader() else {
        return false;
    };
    if let Ok(f) = PdfFile::open(r) {
        return encrypted(&f.trailer);
    }
    // A damaged one, which PDFium may still open.
    match reader().map(|r| open_input(Input::Reader(r))) {
        Some(Ok(doc)) => doc.hold().encrypted(&doc),
        Some(Err(why)) => password::asks_for_pdf(&why),
        None => false,
    }
}

/// Makes the PDF at `path` without its password, in the temporary folder, and checks that it still
/// has the same pages. It's opened with the password kept for it (`password::of`): the error is
/// one that `password::asks` for one when it needs another.
pub fn make(dev: &Device, path: &str, watch: Watch) -> Result<Unlocked, String> {
    let size = dev.stat(path).ok().flatten().map_or(0, |e| e.size);
    let from = Temp::new("pdf-from");
    let version = fetch(dev, path, &from, size, watch, (0.0, 0.4))?;
    let far = |f: f64| (watch.far)(0.4 + 0.6 * f);
    let given = password::of(dev, path);
    let (file, signed) = unlock(&from.0, given.as_deref(), Watch { far: &far, ..watch })?;
    Ok(Unlocked {
        made: Made { file, version },
        signed,
    })
}

/// Stops PDFium's writing when it's asked to.
struct Stopping<'a, W>(W, Watch<'a>);

impl<W: Write> Write for Stopping<'_, W> {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        if self.1.stop.load(Ordering::Relaxed) {
            return Err(std::io::Error::other("stopped."));
        }
        self.0.write(b)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

fn opened(p: &Path) -> Result<BufReader<File>, String> {
    File::open(p)
        .map(BufReader::new)
        .map_err(|e| format!("Couldn't read the PDF: {e}"))
}

fn reader(p: &Path) -> Result<Input, String> {
    Ok(Input::Reader(Box::new(opened(p)?)))
}

/// The PDF at `from` without its password, and whether it's signed.
fn unlock(from: &Path, given: Option<&str>, watch: Watch) -> Result<(Temp, bool), String> {
    let failed = |e: std::io::Error| format!("Couldn't write the PDF without its password: {e}");
    let created = |t: &Temp| File::create(&t.0).map(BufWriter::new).map_err(failed);
    let doc = open_locked(reader(from)?, given)?;
    if !doc.hold().encrypted(&doc) {
        return Err("This PDF has no password, and isn't encrypted.".into());
    }
    let plain = Temp::new("pdf-plain");
    let mut out = Stopping(created(&plain)?, watch);
    let wrote = doc.hold().write_unlocked(&doc, &mut out);
    watch.go_on()?;
    wrote.map_err(|e| format!("Couldn't write the PDF without its password: {e}"))?;
    out.flush().map_err(failed)?;
    drop(out);
    (watch.far)(0.4);

    let mut files = Files::default();
    let (was, version) = files.add_file(PdfFile::open(opened(&plain.0)?)?)?;
    let (_, root) = catalog(&mut files, &was)?;
    let signed = signed(&mut files, &root)?;
    let mut trailer = Dict::default();
    for k in ["Root", "Info", "ID"] {
        trailer.put(k, was.get(k).cloned());
    }
    let job = Job {
        trailer,
        version,
        tight: false,
    };
    let made = Temp::new("pdf-unlocked");
    let far = |f: f64| (watch.far)(0.4 + 0.5 * f);
    write(
        &mut files,
        job,
        created(&made)?,
        Watch { far: &far, ..watch },
    )?;
    drop(files);

    let now = open_input(reader(&made.0)?)?;
    let still = encrypted(&PdfFile::open(opened(&made.0)?)?.trailer);
    if still || said(&doc) != said(&now) {
        return Err(
            "The PDF without its password didn't read back right, so it wasn't saved. Your PDF \
             is as it was."
                .into(),
        );
    }
    Ok((made, signed))
}

/// What must be the same in both.
fn said(doc: &Doc) -> impl PartialEq + use<> {
    let i = pdf::info(doc);
    let named = (i.title, i.author, i.subject, i.attachments);
    (pdfium::sizes(doc), pdf::bookmarks(doc), named)
}

#[cfg(test)]
mod tests;
