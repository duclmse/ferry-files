//! Find in folder in documents, when that's asked for: a PDF, a book, a Word document or a
//! spreadsheet is searched for the words the preview shows of it, not for its bytes. They're only
//! read: Replace in folder never changes one.
//!
//! A piece of a document (a page, a paragraph, a row) is searched whole, so that a text a PDF
//! goes to a new line in is found; what's listed is the lines the match is on. A regular
//! expression stays within a line, as in other files.

use super::{MOST_LINES, MOST_MATCHES, Match, Passed, Query, Stamp, readable, show};
use crate::books::epub::{Book, find_all};
use crate::books::rich;
use crate::preview::office::Block;
use crate::preview::pdf::pdfium;
use crate::preview::{archive, office, peek};
use std::fs::File;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

/// A document bigger than this isn't read, as in the preview.
const TOO_BIG: u64 = office::MAX_FILE;

/// Where in a document a line is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    /// A PDF's page, from 1.
    Page(usize),
    /// A book's chapter: its path in the book, its number from 1, and its name in the contents.
    Chapter {
        path: String,
        number: usize,
        label: String,
    },
    /// A spreadsheet's row, from 1.
    Row { sheet: String, row: usize },
    /// A Word document's paragraph or table row, from 1.
    Paragraph(usize),
}

impl Place {
    /// As short as a line's number.
    pub fn short(&self) -> String {
        match self {
            Place::Page(n) => format!("p. {n}"),
            Place::Chapter { number, .. } => format!("ch. {number}"),
            Place::Row { row, .. } => format!("row {row}"),
            Place::Paragraph(n) => format!("¶ {n}"),
        }
    }

    /// In words, for a screen reader.
    pub fn words(&self) -> String {
        match self {
            Place::Page(n) => format!("page {n}"),
            Place::Chapter { number, label, .. } => format!("chapter {number}, {label}"),
            Place::Row { sheet, row } => format!("sheet {sheet}, row {row}"),
            Place::Paragraph(n) => format!("paragraph {n}"),
        }
    }

    /// The name of the sheet or chapter it's in.
    pub fn name(&self) -> Option<&str> {
        match self {
            Place::Chapter { label, .. } => Some(label),
            Place::Row { sheet, .. } => Some(sheet),
            Place::Page(_) | Place::Paragraph(_) => None,
        }
    }
}

impl super::Found {
    /// How many matches come before line `l`'s in its page or chapter, or in all of a Word
    /// document: which match a reader that finds the same text there goes to.
    pub fn before(&self, l: usize) -> usize {
        let Some(place) = self.lines.get(l).and_then(|l| l.place.as_ref()) else {
            return 0;
        };
        let whole = matches!(place, Place::Paragraph(_));
        self.lines[..l]
            .iter()
            .filter(|l| whole || l.place.as_ref() == Some(place))
            .map(|l| l.matches.len())
            .sum()
    }
}

#[derive(Clone, Copy)]
pub(super) enum Kind {
    Pdf,
    Book,
    Word,
    Sheet,
}

/// What kind of document the file at `path` is by its name, if it's one that's searched.
pub(super) fn kind(path: &str) -> Option<Kind> {
    let name = path.rsplit('/').next().unwrap_or(path);
    let ext = name.rsplit_once('.')?.1.to_ascii_lowercase();
    match ext.as_str() {
        "pdf" => Some(Kind::Pdf),
        "epub" => Some(Kind::Book),
        e if office::is_doc(e) => Some(Kind::Word),
        e if office::is_sheet(e) => Some(Kind::Sheet),
        _ => None,
    }
}

#[cfg_attr(not(feature = "fsd"), allow(dead_code))]
pub(super) fn is_document(path: &str) -> bool {
    kind(path).is_some()
}

/// What was found in a document.
pub(super) struct Looked {
    pub lines: Vec<super::Line>,
    pub stamp: Stamp,
    /// Some of it couldn't be read, or is more than the preview reads.
    pub partly: bool,
}

/// Looks for `query` in the document at the native path `p`. `Unreadable` is also one that's
/// damaged, locked with a password or not what its name says.
pub(super) fn look(
    p: &Path,
    kind: Kind,
    query: &Query,
    stop: &AtomicBool,
) -> Result<Looked, Passed> {
    let (file, m) = readable(p, TOO_BIG)?;
    let mut to = Lines {
        query,
        stop,
        lines: vec![],
        number: 0,
        matches: 0,
    };
    let size = m.len();
    // A damaged document that a reader fails on is one not read, not the end of the search.
    let read = catch_unwind(AssertUnwindSafe(|| match kind {
        Kind::Pdf => pdf(file, &mut to),
        Kind::Book => book(file, size, &mut to),
        Kind::Word => word(file, size, &mut to),
        Kind::Sheet => sheets(file, size, &mut to),
    }));
    match read {
        Ok(Ok(partly)) => Ok(Looked {
            lines: to.lines,
            stamp: Stamp::of(&m),
            partly,
        }),
        Ok(Err(_)) | Err(_) => Err(Passed::Unreadable),
    }
}

/// The lines found so far in a document.
struct Lines<'a> {
    query: &'a Query,
    stop: &'a AtomicBool,
    lines: Vec<super::Line>,
    /// The next piece's first line's number.
    number: usize,
    matches: usize,
}

impl Lines<'_> {
    /// Whether no more is to be read.
    fn over(&self) -> bool {
        self.lines.len() > MOST_LINES
            || self.matches > MOST_MATCHES
            || self.stop.load(Ordering::Relaxed)
    }

    /// Looks in a piece of the document: `text`, which is at `place`.
    fn piece(&mut self, text: &str, place: impl Fn() -> Place) {
        let bytes = text.as_bytes();
        let ends = |b: &u8| matches!(b, b'\n' | b'\r');
        let breaks = |to: &[u8]| to.iter().filter(|b| ends(b)).count();
        let mut found = self.query.in_piece(text).into_iter().peekable();
        // Line breaks up to `at` are in `passed`.
        let (mut passed, mut at) = (0, 0);
        while let Some((a, b)) = found.next() {
            if self.over() {
                break;
            }
            let from = bytes[..a].iter().rposition(&ends).map_or(0, |i| i + 1);
            let to_end = |b: usize| {
                bytes[b..]
                    .iter()
                    .position(&ends)
                    .map_or(text.len(), |i| b + i)
            };
            let (mut to, mut all) = (to_end(b), vec![(a, b)]);
            // Those that start on these lines too, which can end on a later one.
            while let Some((a, b)) = found.next_if(|m| m.0 < to) {
                to = to.max(to_end(b));
                all.push((a, b));
            }
            passed += breaks(&bytes[at..from]);
            at = from;
            self.matches += all.len();
            let line: String = text[from..to]
                .chars()
                .map(|c| if c.is_ascii_control() { ' ' } else { c })
                .collect();
            let matches: Vec<Match> = all
                .into_iter()
                .map(|(a, b)| Match {
                    cols: a - from..b - from,
                    bytes: a..b,
                })
                .collect();
            let (shown, marks) = show(&line, matches.iter().map(|m| m.cols.clone()));
            self.lines.push(super::Line {
                number: self.number + passed,
                text: line.into(),
                shown,
                marks,
                matches,
                place: Some(place()),
            });
        }
        self.number += breaks(bytes) + 1;
    }
}

impl Query {
    /// The matches in a piece of a document. A plain text is found as the preview's own find
    /// does, white space of any kind and length for a space.
    fn in_piece(&self, text: &str) -> Vec<(usize, usize)> {
        if self.plain {
            return find_all(text, &self.text, self.opts.case, self.opts.word);
        }
        let mut at = 0;
        std::iter::from_fn(|| {
            let m = self.lines.next(text, at)?;
            at = m.1;
            Some(m)
        })
        .collect()
    }
}

/// Each reads a document into `to`, and says whether that was only a part of it.
fn pdf(file: File, to: &mut Lines) -> Result<bool, String> {
    let doc = pdfium::open_locked(pdfium::Input::Reader(Box::new(file)), None)?;
    let pages = doc.hold().page_count(&doc);
    let mut partly = false;
    // PDFium is let go between pages, for one to be drawn meanwhile.
    for n in 0..pages {
        if to.over() {
            break;
        }
        match pdfium::text_of(&doc, n) {
            Ok(t) => to.piece(&t.text, || Place::Page(n + 1)),
            Err(_) => partly = true,
        }
    }
    Ok(partly)
}

fn book(mut file: File, size: u64, to: &mut Lines) -> Result<bool, String> {
    let mut read = |at: u64, len: u64| {
        let mut out = vec![];
        file.seek(SeekFrom::Start(at))
            .and_then(|_| (&mut file).take(len).read_to_end(&mut out))
            .map_err(|e| e.to_string())?;
        Ok(out)
    };
    archive::unpack_each(size, &mut read, peek::UNPACK_MAX, |get| {
        let book = Book::contents_only(get)?;
        let mut partly = false;
        for (i, ch) in book.chapters()?.into_iter().enumerate() {
            if to.over() {
                break;
            }
            let Ok(data) = get(&ch.path) else {
                partly = true;
                continue;
            };
            let read = rich::parse(&String::from_utf8_lossy(&data));
            for b in 0..read.blocks.len() {
                to.piece(&read.text_of(b), || Place::Chapter {
                    path: ch.path.clone(),
                    number: i + 1,
                    label: ch.label.clone(),
                });
            }
        }
        Ok(partly)
    })?
}

/// Word documents and spreadsheets are held whole in memory: one at a time.
static WHOLE: Mutex<()> = Mutex::new(());

fn word(file: File, size: u64, to: &mut Lines) -> Result<bool, String> {
    let _one = WHOLE.lock().unwrap_or_else(|e| e.into_inner());
    let doc = office::read_doc_from(file, size)?;
    let mut number = 0;
    for b in &doc.blocks {
        let rows = match b {
            Block::Table(t) => t.rows.len(),
            _ => 1,
        };
        for r in 0..rows {
            if to.over() {
                return Ok(false);
            }
            let text = match b {
                Block::Table(t) => t.rows[r]
                    .iter()
                    .map(|c| words(&c.blocks))
                    .collect::<Vec<_>>()
                    .join("\t"),
                b => words(std::slice::from_ref(b)),
            };
            if !text.is_empty() {
                number += 1;
                to.piece(&text, || Place::Paragraph(number));
            }
        }
    }
    Ok(false)
}

/// The text of `blocks`, a line each.
fn words(blocks: &[Block]) -> String {
    let mut out = String::new();
    for b in blocks {
        let text = match b {
            Block::Para(p) => p.runs.iter().map(|r| r.text.as_str()).collect(),
            Block::Table(t) => t
                .rows
                .iter()
                .flatten()
                .map(|c| words(&c.blocks))
                .collect::<Vec<_>>()
                .join("\t"),
            Block::PageBreak => String::new(),
        };
        if !out.is_empty() && !text.is_empty() {
            out.push('\n');
        }
        out.push_str(&text);
    }
    out
}

fn sheets(file: File, size: u64, to: &mut Lines) -> Result<bool, String> {
    let _one = WHOLE.lock().unwrap_or_else(|e| e.into_inner());
    let book = office::read_sheet_from(file, size)?;
    let mut partly = false;
    for sheet in &book.sheets {
        partly |= sheet.more_rows > 0;
        for (r, row) in sheet.rows.iter().enumerate() {
            if to.over() {
                return Ok(partly);
            }
            let cells: Vec<&str> = row.iter().map(|c| c.text.as_str()).collect();
            to.piece(&cells.join("\t").replace(['\n', '\r'], " "), || {
                Place::Row {
                    sheet: sheet.name.clone(),
                    row: r + 1,
                }
            });
        }
    }
    Ok(partly)
}

#[cfg(test)]
mod tests;
