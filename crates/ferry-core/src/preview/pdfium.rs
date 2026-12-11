//! PDF pages drawn by PDFium, for the preview's own PDF viewer: each page's size, a page as a
//! picture at the width it's shown at, and the text on a page with where each letter is, for
//! finding text, marking what's found and laying the text over the page to select.
//!
//! PDFium is loaded when first needed, from the app bundle (or `libs/pdfium`, put there
//! by `scripts/ferry.sh libs`, in a debug build). Without it there's no PDF preview.

use pdfium_render::prelude::*;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

static PDFIUM: OnceLock<Option<Pdfium>> = OnceLock::new();

/// Where PDFium may be: in the bundle first, then the source tree (debug builds), then the
/// system's library path.
fn candidates() -> Vec<PathBuf> {
    let name = Pdfium::pdfium_platform_library_name();
    let mut out = vec![];
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(PathBuf::from))
    {
        #[cfg(target_os = "macos")]
        out.push(dir.join("../Frameworks").join(&name));
        // Linux packages put the bundle's resources in /usr/lib/<product name>.
        #[cfg(all(unix, not(target_os = "macos")))]
        out.push(dir.join("../lib/Ferry Files").join(&name));
        out.push(dir.join(&name));
    }
    #[cfg(debug_assertions)]
    out.push(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../libs/pdfium")
            .join(&name),
    );
    out.push(PathBuf::from(name));
    out
}

/// PDFium, or None when it isn't there (or won't load). Tried once.
pub fn pdfium() -> Option<&'static Pdfium> {
    PDFIUM
        .get_or_init(|| {
            candidates()
                .into_iter()
                .find_map(|c| Pdfium::bind_to_library(&c).ok())
                .map(Pdfium::new)
        })
        .as_ref()
}

/// Which file a PDF's bytes came from. The size and modification time are in it, so a changed
/// file is read again.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Key {
    pub src: String,
    pub path: String,
    pub size: u64,
    pub mtime: i64,
    pub inner: Option<String>,
}

/// A PDF opened by PDFium, which keeps its bytes.
pub type Doc = PdfDocument<'static>;

/// The last PDFs opened, so each page drawn, text read or search doesn't read the file (a
/// phone's is slow to read) and parse it again.
const KEPT: usize = 2;
static DOCS: Mutex<Vec<(Key, Arc<Doc>)>> = Mutex::new(Vec::new());

/// What PDFium reads a PDF from: bytes in memory, or a reader it takes the parts it needs from
/// (so a big PDF isn't held in memory).
pub enum Input {
    Bytes(Vec<u8>),
    Reader(Box<dyn PdfRead>),
}

pub trait PdfRead: std::io::Read + std::io::Seek + Send {}
impl<T: std::io::Read + std::io::Seek + Send> PdfRead for T {}

/// A copy of a file in the temporary folder, deleted when this is dropped (also on Windows,
/// where a file open can't be deleted, so it can't be removed right after opening).
struct Spool {
    file: std::fs::File,
    path: PathBuf,
}

impl std::io::Read for Spool {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.file.read(buf)
    }
}

impl std::io::Seek for Spool {
    fn seek(&mut self, to: std::io::SeekFrom) -> std::io::Result<u64> {
        self.file.seek(to)
    }
}

impl Drop for Spool {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// The PDF at `path` on `dev` as a reader: the file itself when it's on this computer, else a
/// copy made a piece at a time in the temporary folder (a phone is slow at the many small reads
/// PDFium makes). Never the whole file in memory.
pub fn reader_of(dev: &crate::Device, path: &str) -> Result<Input, String> {
    if dev.kind() == "pc" && !crate::inside::is_inside(path) {
        let f = std::fs::File::open(crate::platform::native(path))
            .map_err(|e| format!("Couldn't read {path}: {e}"))?;
        return Ok(Input::Reader(Box::new(std::io::BufReader::new(f))));
    }
    spooled(|tmp| {
        dev.read_to(
            path,
            tmp,
            &mut |_| {},
            &std::sync::atomic::AtomicBool::new(false),
        )
        .map(|_| ())
        .map_err(|e| e.to_string())
    })
}

/// A reader over a file in the temporary folder that `fill` writes, deleted when the reader is
/// dropped or `fill` fails.
pub fn spooled(fill: impl FnOnce(&std::path::Path) -> Result<(), String>) -> Result<Input, String> {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = std::env::temp_dir().join(format!("ferry-files-pdf-{}-{n}", std::process::id()));
    // Owned from here on, so the copy goes if it fails.
    let mut spool = Spool {
        file: std::fs::File::create(&tmp).map_err(|e| format!("Couldn't make a copy: {e}"))?,
        path: tmp.clone(),
    };
    fill(&tmp)?;
    spool.file = std::fs::File::open(&tmp).map_err(|e| format!("Couldn't read the copy: {e}"))?;
    Ok(Input::Reader(Box::new(spool)))
}

/// The PDF `name` packed in the ZIP at `path` on `dev` (`size` bytes) as a reader. One stored as
/// it is is read in place, the parts PDFium asks for; a compressed one is unpacked as it's read
/// into the temporary folder. Never the whole file in memory.
pub fn zipped_reader(
    dev: &Arc<crate::Device>,
    path: &str,
    size: u64,
    name: &str,
) -> Result<Input, String> {
    crate::preview::password::with(dev, path, || zipped_reader_now(dev, path, size, name))
}

fn zipped_reader_now(
    dev: &Arc<crate::Device>,
    path: &str,
    size: u64,
    name: &str,
) -> Result<Input, String> {
    use crate::preview::{archive, packed, zipped};
    if let Some((at, len)) = zipped::stored_span(dev, path, size, name)? {
        return Ok(Input::Reader(Box::new(
            crate::device_reader::PartReader::new(dev.clone(), path, at, len),
        )));
    }
    if packed::is_packed(path) {
        // Unpacked beside the spool and copied in: UnRAR opens the file it writes by itself,
        // and the spool already holds `tmp` open.
        return spooled(|tmp| {
            let out = tmp.with_extension("unpacked");
            packed::extract(dev, path, size, name, &out)?;
            let copied = (|| {
                let mut from = std::fs::File::open(&out)?;
                let mut to = std::fs::OpenOptions::new().write(true).open(tmp)?;
                std::io::copy(&mut from, &mut to).map(|_| ())
            })();
            let _ = std::fs::remove_file(&out);
            copied.map_err(|e| format!("Couldn't make a copy: {e}"))
        });
    }
    spooled(|tmp| {
        let mut out = std::io::BufWriter::new(
            std::fs::File::create(tmp).map_err(|e| format!("Couldn't make a copy: {e}"))?,
        );
        archive::unpack_to(
            size,
            &mut |at, len| dev.read_range(path, at, len).map_err(|e| e.to_string()),
            name,
            &mut out,
        )?;
        std::io::Write::flush(&mut out).map_err(|e| format!("Couldn't make a copy: {e}"))
    })
}

/// The PDF opened, from the input `read` gives unless it's kept. Held locked while reading, so
/// the pages asked for at once open the file once.
pub fn doc(key: Key, read: impl FnOnce() -> Result<Input, String>) -> Result<Arc<Doc>, String> {
    let pdfium = pdfium().ok_or_else(|| NO_PDFIUM.to_string())?;
    let mut docs = DOCS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(k) = docs.iter().position(|(k, _)| *k == key) {
        let kept = docs.remove(k);
        let doc = kept.1.clone();
        docs.push(kept);
        return Ok(doc);
    }
    let doc = Arc::new(
        match read()? {
            Input::Bytes(b) => pdfium.load_pdf_from_byte_vec(b, None),
            Input::Reader(r) => pdfium.load_pdf_from_reader(r, None),
        }
        .map_err(unread)?,
    );
    if docs.len() >= KEPT {
        docs.remove(0);
    }
    docs.push((key, doc.clone()));
    Ok(doc)
}

pub const NO_PDFIUM: &str = "PDFium isn't there to read the PDF.";
pub const NOT_PDF: &str =
    "This isn't a PDF that can be read: it's damaged, or another kind of file.";

fn unread(e: PdfiumError) -> String {
    match e {
        PdfiumError::PdfiumLibraryInternalError(PdfiumInternalError::PasswordError) => {
            "This PDF is locked with a password.".to_string()
        }
        // What PDFium found isn't a PDF's structure: a damaged file, or another kind named .pdf.
        PdfiumError::PdfiumLibraryInternalError(PdfiumInternalError::FormatError) => {
            NOT_PDF.to_string()
        }
        e => format!("Couldn't read the PDF: {e}"),
    }
}

pub fn open<'a>(pdfium: &'a Pdfium, data: &'a [u8]) -> Result<PdfDocument<'a>, String> {
    pdfium.load_pdf_from_byte_slice(data, None).map_err(unread)
}

pub fn page<'a>(doc: &'a PdfDocument, n: usize) -> Result<PdfPage<'a>, String> {
    let i = PdfPageIndex::try_from(n).map_err(|_| "No such page.".to_string())?;
    doc.pages().get(i).map_err(|_| "No such page.".to_string())
}

/// Each page's width and height in points, as it's shown (its own turn applied).
pub fn sizes(doc: &PdfDocument) -> Vec<[f32; 2]> {
    let pages = doc.pages();
    // Without loading each page, which took most of a second for a long PDF.
    pages
        .as_range()
        .map(|i| match pages.page_size(i) {
            Ok(r) => [r.width().value, r.height().value],
            Err(_) => pages
                .get(i)
                .map_or([612.0, 792.0], |p| [p.width().value, p.height().value]),
        })
        .collect()
}

/// Most pixels in a page drawn whole (about 8000 × 5000): past that, it's drawn smaller.
const PIXELS_MAX: f32 = 40e6;
/// Widest a page is drawn a piece at a time (zoomed in): only the piece is in memory.
const TILED_WIDTH_MAX: u32 = 30_000;

/// Page `n` (from 0) drawn about `width` pixels wide on white, for the preview to put on a
/// canvas as it is: its width and height (u32, little-endian), then its pixels, RGBA. No PNG to
/// make and decode, which took longer than drawing the page.
///
/// With `tile` (left, top, width, height in pixels of the page drawn `width` wide), only that
/// piece of it is drawn, so a page zoomed in isn't drawn whole.
pub fn render(
    doc: &PdfDocument,
    n: usize,
    width: u32,
    tile: Option<[u32; 4]>,
) -> Result<Vec<u8>, String> {
    let page = page(doc, n)?;
    let (pw, ph) = (page.width().value.max(1.0), page.height().value.max(1.0));
    let w = match tile {
        None => (width.clamp(16, 10_000) as f32)
            .min((PIXELS_MAX * pw / ph).sqrt())
            .max(1.0)
            .round() as Pixels,
        Some(_) => width.clamp(16, TILED_WIDTH_MAX) as Pixels,
    };
    // PDFium swaps its BGRA to RGBA as it draws, so the pixels need no converting after.
    let config = PdfRenderConfig::new()
        .set_target_width(w)
        .set_format(PdfBitmapFormat::BGRA)
        .set_reverse_byte_order(true)
        .set_clear_color(PdfColor::WHITE)
        .render_form_data(true)
        .render_annotations(true);
    let failed = |e: PdfiumError| format!("Couldn't draw the page: {e}");
    let bitmap = match tile {
        None => page.render_with_config(&config).map_err(failed)?,
        Some([x, y, tw, th]) => {
            let h = (w as f32 * ph / pw).round() as u32;
            let (x, y) = (x.min(w as u32 - 1), y.min(h.saturating_sub(1)));
            let (tw, th) = (
                tw.clamp(1, w as u32 - x),
                th.clamp(1, h.saturating_sub(y).max(1)),
            );
            if tw as f32 * th as f32 > PIXELS_MAX {
                return Err("Too big a piece to draw.".into());
            }
            let mut bitmap = PdfBitmap::empty(tw as Pixels, th as Pixels, PdfBitmapFormat::BGRA)
                .map_err(failed)?;
            // The whole page laid out, moved so the piece is at the corner: PDFium draws only
            // what falls in the bitmap.
            page.render_into_bitmap_with_config(
                &mut bitmap,
                &config.set_origin(-(x as Pixels), -(y as Pixels)),
            )
            .map_err(failed)?;
            bitmap
        }
    };
    let (bw, bh) = (bitmap.width() as usize, bitmap.height() as usize);
    let px = bitmap.as_rgba_bytes();
    let row = bw * 4;
    let stride = px.len().checked_div(bh).unwrap_or(0);
    if stride < row {
        return Err("Couldn't draw the page.".into());
    }
    let mut out = Vec::with_capacity(8 + row * bh);
    out.extend_from_slice(&(bw as u32).to_le_bytes());
    out.extend_from_slice(&(bh as u32).to_le_bytes());
    if stride == row {
        out.extend_from_slice(&px[..row * bh]);
    } else {
        for r in px.chunks(stride).take(bh) {
            out.extend_from_slice(&r[..row]);
        }
    }
    Ok(out)
}

/// A page's text, and for each character in it (by its byte offset), its box on the page as
/// fractions of the page shown: (left, top, width, height). Characters PDFium adds itself
/// (spaces and line ends, "\r\n", between runs of text) have no box; a space in a search matches
/// any run of white space, so a phrase across a line end is still found.
#[derive(Default)]
pub struct PageText {
    pub text: String,
    boxes: Vec<(usize, Option<[f32; 4]>)>,
}

/// Points to fractions of the page shown: a fixed size this big, as PDFium maps page points to
/// pixels with the page's own turn.
const UNIT: Pixels = 10_000;

/// A box on the page in points as fractions of the page shown (left, top, width, height), with
/// `config` a `UNIT` square.
fn shown_box(page: &PdfPage, r: &PdfRect, config: &PdfRenderConfig) -> Option<[f32; 4]> {
    let (x0, y0) = page.points_to_pixels(r.left(), r.top(), config).ok()?;
    let (x1, y1) = page.points_to_pixels(r.right(), r.bottom(), config).ok()?;
    let (l, t, rr, b) = (x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1));
    let u = UNIT as f32;
    (rr > l && b > t).then(|| {
        [
            l as f32 / u,
            t as f32 / u,
            (rr - l) as f32 / u,
            (b - t) as f32 / u,
        ]
    })
}

/// A link on a page: its box (as `PageText`'s), and where it goes: a page in the PDF (from 1),
/// or a web or mail address (`openable`).
#[derive(serde::Serialize, Debug, PartialEq)]
pub struct Link {
    pub b: [f32; 4],
    pub page: Option<usize>,
    pub uri: Option<String>,
}

/// Addresses a link may open: web and mail ones, not files or apps.
pub fn openable(uri: &str) -> bool {
    let scheme = uri.split_once(':').map_or("", |(s, _)| s);
    ["http", "https", "mailto"]
        .iter()
        .any(|s| s.eq_ignore_ascii_case(scheme))
}

/// The links on a page that go somewhere the preview can take you.
pub fn links(page: &PdfPage) -> Vec<Link> {
    let config = PdfRenderConfig::new().set_fixed_size(UNIT, UNIT);
    page.links()
        .iter()
        .filter_map(|l| {
            let b = l.rect().ok().and_then(|r| shown_box(page, &r, &config))?;
            let to = l
                .destination()
                .and_then(|d| d.page_index().ok())
                .or_else(|| {
                    let a = l.action()?;
                    let d = a.as_local_destination_action()?.destination().ok()?;
                    d.page_index().ok()
                });
            let page = to.and_then(|i| usize::try_from(i).ok()).map(|i| i + 1);
            let uri = match page {
                Some(_) => None,
                None => l
                    .action()
                    .and_then(|a| a.as_uri_action().and_then(|u| u.uri().ok()))
                    .map(|u| u.trim().to_string())
                    .filter(|u| openable(u)),
            };
            (page.is_some() || uri.is_some()).then_some(Link { b, page, uri })
        })
        .collect()
}

pub fn page_text(page: &PdfPage) -> Result<PageText, String> {
    let text = page
        .text()
        .map_err(|e| format!("Couldn't read the page's text: {e}"))?;
    let config = PdfRenderConfig::new().set_fixed_size(UNIT, UNIT);
    let mut out = PageText {
        text: String::new(),
        boxes: vec![],
    };
    for c in text.chars().iter() {
        let ch = c.unicode_char().unwrap_or('\u{FFFD}');
        let generated = c.is_generated().unwrap_or(false);
        let at = if generated {
            None
        } else {
            c.loose_bounds()
                .ok()
                .and_then(|r| shown_box(page, &r, &config))
        };
        out.boxes.push((out.text.len(), at));
        out.text.push(ch);
    }
    Ok(out)
}

/// On the same line: overlapping a half of each other's height.
fn same_line(a: &[f32; 4], b: &[f32; 4]) -> bool {
    (a[1] + a[3]).min(b[1] + b[3]) - a[1].max(b[1]) > 0.5 * a[3].min(b[3])
}

fn join(a: &mut [f32; 4], b: &[f32; 4]) {
    let (x0, y0) = (a[0].min(b[0]), a[1].min(b[1]));
    let (x1, y1) = (
        (a[0] + a[2]).max(b[0] + b[2]),
        (a[1] + a[3]).max(b[1] + b[3]),
    );
    *a = [x0, y0, x1 - x0, y1 - y0];
}

/// Text that runs along one line, for the preview to lay over the page drawn (transparent, so it
/// can be selected): `t`, stretched across the box `b` (as `PageText`'s), then `e`, what comes
/// between it and the next run when copied ("", a space or a line end).
#[derive(serde::Serialize, Debug, PartialEq)]
pub struct Run {
    pub t: String,
    pub b: [f32; 4],
    pub e: &'static str,
}

impl PageText {
    /// The boxes a match (byte offsets in `text`) covers, joined into one box a line.
    pub fn boxes(&self, (s, e): (usize, usize)) -> Vec<[f32; 4]> {
        let mut out: Vec<[f32; 4]> = vec![];
        let from = self.boxes.partition_point(|(at, _)| *at < s);
        for (_, b) in self.boxes[from..].iter().take_while(|(at, _)| *at < e) {
            let Some(b) = *b else { continue };
            match out.last_mut() {
                Some(l) if same_line(l, &b) => join(l, &b),
                _ => out.push(b),
            }
        }
        out
    }

    /// Where in `text` (a byte offset) a selection reaching the point (`x`, `y`, fractions of
    /// the page) ends: before the letter there, or after it when the point is on its right half.
    /// Off the text, the letter nearest it, by the line first.
    pub fn at(&self, x: f32, y: f32) -> usize {
        let away = |lo: f32, len: f32, v: f32| (lo - v).max(v - lo - len).max(0.0);
        let mut best: Option<(f32, usize, [f32; 4])> = None;
        for (k, &(_, b)) in self.boxes.iter().enumerate() {
            let Some(b) = b else { continue };
            let score = away(b[1], b[3], y) * 1000.0 + away(b[0], b[2], x);
            if best.is_none_or(|(s, ..)| score < s) {
                best = Some((score, k, b));
            }
        }
        let Some((_, k, b)) = best else {
            return 0;
        };
        if x < b[0] + b[2] / 2.0 {
            self.boxes[k].0
        } else {
            self.boxes.get(k + 1).map_or(self.text.len(), |n| n.0)
        }
    }

    /// The word round the byte offset `off` (a caret as `at` gives it) as a byte range: the run of
    /// letters and digits (or of spaces, or of marks) at the letter after it, else before it.
    pub fn word_at(&self, off: usize) -> (usize, usize) {
        #[derive(PartialEq, Clone, Copy)]
        enum Class {
            Word,
            Space,
            Mark,
        }
        let class = |c: char| {
            if c.is_alphanumeric() || c == '_' {
                Class::Word
            } else if c.is_whitespace() {
                Class::Space
            } else {
                Class::Mark
            }
        };
        let off = off.min(self.text.len());
        let after = self.text[off..].chars().next();
        let before = self.text[..off].chars().next_back();
        // The letter under the caret, a space only when there is nothing else.
        let (start, c) = match (before, after) {
            (_, Some(c)) if class(c) != Class::Space => (off, c),
            (Some(b), _) if class(b) != Class::Space => (off - b.len_utf8(), b),
            (_, Some(c)) => (off, c),
            (Some(b), None) => (off - b.len_utf8(), b),
            (None, None) => return (off, off),
        };
        let k = class(c);
        let mut s = start;
        for ch in self.text[..start].chars().rev() {
            if class(ch) != k {
                break;
            }
            s -= ch.len_utf8();
        }
        let mut e = start + c.len_utf8();
        for ch in self.text[e..].chars() {
            if class(ch) != k {
                break;
            }
            e += ch.len_utf8();
        }
        (s, e)
    }

    /// The line round the byte offset `off` as a byte range, without its line end.
    pub fn line_at(&self, off: usize) -> (usize, usize) {
        let off = off.min(self.text.len());
        let end = |c: char| c == '\n' || c == '\r';
        let s = self.text[..off].rfind(end).map_or(0, |i| i + 1);
        let e = self.text[off..]
            .find(end)
            .map_or(self.text.len(), |i| off + i);
        (s, e)
    }

    /// The text in runs along its lines. A run ends at a line end, or where the next letter
    /// isn't just after it on the same line (another column, or text drawn out of order).
    pub fn runs(&self) -> Vec<Run> {
        fn close(out: &mut Vec<Run>, run: &mut Option<Run>, e: &'static str) {
            if let Some(mut r) = run.take() {
                let kept = r.t.trim_end().len();
                let e = if e.is_empty() && kept < r.t.len() {
                    " "
                } else {
                    e
                };
                r.t.truncate(kept);
                r.e = e;
                if !r.t.is_empty() {
                    out.push(r);
                }
            }
        }
        let mut out = vec![];
        let mut run: Option<Run> = None;
        for (k, &(at, b)) in self.boxes.iter().enumerate() {
            let end = self.boxes.get(k + 1).map_or(self.text.len(), |n| n.0);
            let ch = &self.text[at..end];
            match b {
                None if ch.contains(['\r', '\n']) => close(&mut out, &mut run, "\n"),
                None => {
                    if let Some(r) = &mut run {
                        r.t.push(' ');
                    }
                }
                Some(b) => {
                    let goes_on = run.as_ref().is_some_and(|r| {
                        same_line(&r.b, &b)
                            && b[0] >= r.b[0] + r.b[2] - 0.5 * b[3]
                            && b[0] - (r.b[0] + r.b[2]) < 2.0 * b[3]
                    });
                    if !goes_on {
                        let next_line = run.as_ref().is_some_and(|r| !same_line(&r.b, &b));
                        close(&mut out, &mut run, if next_line { "\n" } else { " " });
                    }
                    match &mut run {
                        Some(r) => {
                            r.t.push_str(ch);
                            join(&mut r.b, &b);
                        }
                        None => {
                            run = Some(Run {
                                t: ch.to_string(),
                                b,
                                e: "",
                            })
                        }
                    }
                }
            }
        }
        close(&mut out, &mut run, "");
        out
    }
}

/// Every page's text, a page at a time (`each(page from 0, text)`). A page whose text can't be
/// read is passed `Err`.
pub fn each_text(doc: &PdfDocument, mut each: impl FnMut(usize, Result<PageText, String>)) {
    for (n, p) in doc.pages().iter().enumerate() {
        each(n, page_text(&p));
    }
}

/// What's laid over page `n` (from 0) drawn: its text in runs, and its links.
#[derive(serde::Serialize, Debug)]
pub struct Layer {
    pub runs: Vec<Run>,
    pub links: Vec<Link>,
}

pub fn layer_of(doc: &PdfDocument, n: usize) -> Result<Layer, String> {
    let p = page(doc, n)?;
    Ok(Layer {
        runs: page_text(&p)?.runs(),
        links: links(&p),
    })
}

/// The text of page `n` (from 0).
pub fn text_of(doc: &PdfDocument, n: usize) -> Result<PageText, String> {
    page_text(&page(doc, n)?)
}

#[cfg(test)]
mod tests {
    use super::PageText;

    #[test]
    fn a_point_is_before_or_after_the_letter_under_it() {
        // "ab" on one line, "c" on the next.
        let t = PageText {
            text: "ab\nc".into(),
            boxes: vec![
                (0, Some([0.1, 0.1, 0.1, 0.05])),
                (1, Some([0.2, 0.1, 0.1, 0.05])),
                (2, None),
                (3, Some([0.1, 0.2, 0.1, 0.05])),
            ],
        };
        assert_eq!(t.at(0.11, 0.12), 0);
        assert_eq!(t.at(0.19, 0.12), 1);
        assert_eq!(t.at(0.29, 0.12), 2);
        // Right of the line's end: after its last letter.
        assert_eq!(t.at(0.9, 0.12), 2);
        assert_eq!(t.at(0.19, 0.22), 4);
        // Below everything: the last line.
        assert_eq!(t.at(0.0, 0.9), 3);
    }

    #[test]
    fn a_word_and_a_line_are_found_round_a_caret() {
        let t = PageText {
            text: "ab cd, ef\r\ngh".into(),
            boxes: vec![],
        };
        assert_eq!(t.word_at(0), (0, 2));
        // Before a space, the word before it.
        assert_eq!(t.word_at(2), (0, 2));
        assert_eq!(t.word_at(4), (3, 5));
        // On the comma, from either side of it.
        assert_eq!(t.word_at(5), (5, 6));
        assert_eq!(t.word_at(6), (5, 6));
        assert_eq!(t.word_at(7), (7, 9));
        // The line end.
        assert_eq!(t.line_at(3), (0, 9));
        assert_eq!(t.line_at(12), (11, 13));
        assert_eq!(t.line_at(13), (11, 13));
        assert_eq!(PageText::default().word_at(0), (0, 0));
    }
}

#[cfg(test)]
mod reader_tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn a_file_that_isnt_a_pdf_says_so_plainly() {
        let Some(p) = pdfium() else {
            return; // No PDFium here (scripts/ferry.sh libs).
        };
        let e = open(p, b"[Mock S3 content] 2379Nik-rest.pdf")
            .err()
            .unwrap();
        assert_eq!(e, NOT_PDF);
    }

    #[test]
    fn a_local_pdf_is_read_from_its_file_and_a_spool_is_deleted_when_dropped() {
        let dir = std::env::temp_dir().join(format!("ferry-pdf-reader-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("a.pdf");
        std::fs::write(&f, b"%PDF-fake").unwrap();
        let dev = crate::Device::new(Box::new(crate::local::Local));
        let Input::Reader(mut r) = reader_of(&dev, &crate::platform::app_path(&f)).unwrap() else {
            panic!("a reader");
        };
        let mut got = vec![];
        r.read_to_end(&mut got).unwrap();
        assert_eq!(got, b"%PDF-fake");
        assert!(reader_of(&dev, &crate::platform::app_path(&dir.join("none.pdf"))).is_err());
        let spooled = dir.join("spool");
        std::fs::write(&spooled, b"x").unwrap();
        drop(Spool {
            file: std::fs::File::open(&spooled).unwrap(),
            path: spooled.clone(),
        });
        assert!(!spooled.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
