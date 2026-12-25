//! A PDF's page count and outline (its bookmarks), for the bar above the PDF preview; finding text
//! in it, for the preview's Search tab; and each page's text, to select. All read by PDFium
//! (`pdfium.rs`): without it there's none of these, and no PDF preview.

use crate::books::epub::{Book, Found, Hit, Query, find_all, snippet};
use serde::Serialize;

#[derive(Serialize, Debug, PartialEq)]
pub struct Heading {
    pub title: String,
    /// 1 for the top level.
    pub level: usize,
    /// From 1.
    pub page: usize,
}

#[derive(Serialize, Debug, PartialEq)]
pub struct Outline {
    pub pages: usize,
    /// Empty when the PDF has none.
    pub headings: Vec<Heading>,
}

use super::pdfium::Doc;

/// An outline can be built to loop, or be huge: past these it's cut off.
pub(super) const HEADINGS_MAX: usize = 20_000;
pub(super) const LEVELS_MAX: usize = 64;

pub fn outline(doc: &Doc) -> Result<Outline, String> {
    // One that goes nowhere in the PDF (a link to a web page, say) is left out; what's under it
    // isn't.
    let headings = bookmarks(doc)
        .into_iter()
        .filter_map(|(title, level, page)| {
            Some(Heading {
                title,
                level,
                page: page?,
            })
        })
        .collect();
    Ok(Outline {
        pages: doc.hold().page_count(doc),
        headings,
    })
}

/// Every heading of the outline, in order: its title, level (from 1) and page (from 1; None when
/// it goes nowhere in the PDF).
pub fn bookmarks(doc: &Doc) -> Vec<(String, usize, Option<usize>)> {
    use super::pdfium::Bookmark;
    type Found = Vec<(String, usize, Option<usize>)>;
    fn walk(first: Option<Bookmark>, level: usize, out: &mut Found) {
        let mut at = first;
        while let Some(b) = at {
            if out.len() >= HEADINGS_MAX {
                return;
            }
            let title = b.title().unwrap_or_default().trim().to_string();
            out.push((title, level, b.page().map(|p| p + 1)));
            if level < LEVELS_MAX {
                walk(b.first_child(), level + 1, out);
            }
            at = b.next();
        }
    }
    let pdf = doc.hold();
    let mut out = vec![];
    walk(pdf.first_bookmark(doc), 1, &mut out);
    out
}

/// What a PDF says about itself, for the preview's Info tab. Text fields are None when the PDF
/// leaves them out (or empty).
#[derive(Serialize, Debug, PartialEq, Default)]
pub struct Info {
    pub title: Option<String>,
    pub author: Option<String>,
    pub subject: Option<String>,
    pub keywords: Option<String>,
    pub creator: Option<String>,
    pub producer: Option<String>,
    /// As "2024-03-01 14:05", in the time zone the PDF gives (named after it when it does).
    pub created: Option<String>,
    pub modified: Option<String>,
    pub pages: usize,
    /// The first page's size in points, as shown (turned when the page is).
    pub page_size: Option<[f32; 2]>,
    /// "1.7"; None when the file doesn't say.
    pub version: Option<String>,
    /// Encrypted: a password to open it, or limits on what may be done with it.
    pub encrypted: bool,
    /// The files attached: name and size in bytes.
    pub attachments: Vec<(String, u64)>,
}

pub fn info(doc: &Doc) -> Info {
    let sizes = super::pdfium::sizes(doc);
    let pdf = doc.hold();
    let text = |tag| {
        pdf.meta(doc, tag)
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    };
    let date = |tag| text(tag).map(|d| pdf_date(&d).unwrap_or(d));
    Info {
        title: text(c"Title"),
        author: text(c"Author"),
        subject: text(c"Subject"),
        keywords: text(c"Keywords"),
        creator: text(c"Creator"),
        producer: text(c"Producer"),
        created: date(c"CreationDate"),
        modified: date(c"ModDate"),
        pages: sizes.len(),
        page_size: sizes.first().copied(),
        version: (pdf.version(doc)).map(|n| format!("{}.{}", n / 10, n % 10)),
        encrypted: pdf.encrypted(doc),
        attachments: pdf.attachments(doc),
    }
}

impl Info {
    /// The Info tab's rows, as label and value, the ones the PDF leaves out left out.
    pub fn rows(&self) -> Vec<(&'static str, String)> {
        let mut rows = vec![];
        for (k, v) in [
            ("Title", &self.title),
            ("Author", &self.author),
            ("Subject", &self.subject),
            ("Keywords", &self.keywords),
        ] {
            if let Some(v) = v {
                rows.push((k, v.clone()));
            }
        }
        rows.push(("Pages", self.pages.to_string()));
        if let Some([w, h]) = self.page_size {
            rows.push(("Page size", page_size(w, h)));
        }
        for (k, v) in [
            ("Created", &self.created),
            ("Modified", &self.modified),
            ("Made with", &self.creator),
            ("PDF made by", &self.producer),
        ] {
            if let Some(v) = v {
                rows.push((k, v.clone()));
            }
        }
        if let Some(v) = &self.version {
            rows.push(("PDF version", v.clone()));
        }
        rows.push((
            "Encrypted",
            if self.encrypted { "Yes" } else { "No" }.into(),
        ));
        rows
    }
}

/// A page size in points as millimetres, named when it's a usual paper size (either way up).
pub fn page_size(w: f32, h: f32) -> String {
    const PAPER: [(&str, f32, f32); 7] = [
        ("A3", 297.0, 420.0),
        ("A4", 210.0, 297.0),
        ("A5", 148.0, 210.0),
        ("Letter", 215.9, 279.4),
        ("Legal", 215.9, 355.6),
        ("Tabloid", 279.4, 431.8),
        ("B5", 176.0, 250.0),
    ];
    let mm = |pt: f32| pt * 25.4 / 72.0;
    let (wm, hm) = (mm(w), mm(h));
    let near = |a: f32, b: f32| (a - b).abs() < 2.0;
    let name = PAPER
        .iter()
        .find(|(_, pw, ph)| (near(wm, *pw) && near(hm, *ph)) || (near(wm, *ph) && near(hm, *pw)));
    let size = format!("{wm:.0} × {hm:.0} mm");
    match name {
        Some((n, ..)) => format!("{n}, {size}"),
        None => size,
    }
}

/// A PDF date ("D:20240301140500+01'00'") as "2024-03-01 14:05 +01:00"; None when it isn't one.
/// Everything after the year may be left out, and is then the first month, day and so on.
fn pdf_date(d: &str) -> Option<String> {
    let d = d.strip_prefix("D:").unwrap_or(d);
    let digits = d.bytes().take_while(u8::is_ascii_digit).count();
    if digits < 4 || digits % 2 == 1 || digits > 14 {
        return None;
    }
    let part = |at: usize, or: &str| {
        d.get(at..at + 2)
            .filter(|_| at + 2 <= digits)
            .unwrap_or(or)
            .to_string()
    };
    let (y, mo, da, h, mi) = (
        &d[..4],
        part(4, "01"),
        part(6, "01"),
        part(8, "00"),
        part(10, "00"),
    );
    let mut out = format!("{y}-{mo}-{da}");
    if digits >= 12 {
        out += &format!(" {h}:{mi}");
    }
    let zone = d[digits..].replace('\'', "");
    match zone.as_bytes().first() {
        Some(b'Z') => out += " UTC",
        Some(b'+' | b'-') if zone.len() >= 3 => {
            let (sign, rest) = zone.split_at(1);
            let (zh, zm) = (rest.get(..2)?, rest.get(2..4).unwrap_or("00"));
            if !(zh.bytes().chain(zm.bytes())).all(|b| b.is_ascii_digit()) {
                return None;
            }
            out += &format!(" {sign}{zh}:{zm}");
        }
        _ => {}
    }
    Some(out)
}

/// A page's matches listed with their text around them; past this, only counted.
const SNIPPETS_MAX: usize = 200;

fn matches(text: &str, q: &Query, re: &Option<regex::Regex>) -> Vec<(usize, usize)> {
    match re {
        Some(re) => re
            .find_iter(text)
            .filter(|m| !m.is_empty())
            .map(|m| (m.start(), m.end()))
            .collect(),
        None => find_all(text, &q.find, q.match_case, q.whole_word),
    }
}

fn add_hit(found: &mut Found, n: usize, text: &str, ms: &[(usize, usize)]) {
    if !ms.is_empty() {
        found.total += ms.len();
        let snippets = ms
            .iter()
            .take(SNIPPETS_MAX)
            .map(|&m| snippet(text, m))
            .collect();
        found.hits.push(Hit {
            path: n.to_string(),
            label: format!("Page {n}"),
            count: ms.len(),
            snippets,
        });
    }
}

/// The matches of `q` in the PDF's text, a page at a time (each hit's `path` is its page number,
/// from 1). Pages whose text can't be read are listed in `skipped`. A scanned PDF has no text, so
/// nothing is found in it. `marks` finds the matches in the same text, so those listed are those
/// marked.
pub fn find(doc: &Doc, q: &Query) -> Result<Found, String> {
    let mut found = Found::default();
    if q.find.trim().is_empty() {
        return Ok(found);
    }
    let re = Book::regex(q)?;
    super::pdfium::each_text(doc, |i, text| match text {
        Ok(t) => add_hit(&mut found, i + 1, &t.text, &matches(&t.text, q, &re)),
        Err(_) => found.skipped.push(format!("Page {}", i + 1)),
    });
    Ok(found)
}

/// Where the matches of `q` are on page `n` (from 1), in the order `find` lists them: for each,
/// a box a line, as fractions of the page shown (left, top, width, height).
pub fn marks(doc: &Doc, n: usize, q: &Query) -> Result<Vec<Vec<[f32; 4]>>, String> {
    if q.find.trim().is_empty() {
        return Ok(vec![]);
    }
    let re = Book::regex(q)?;
    let t = super::pdfium::text_of(doc, n.checked_sub(1).ok_or("No such page.")?)?;
    Ok(matches(&t.text, q, &re)
        .into_iter()
        .map(|m| t.boxes(m))
        .collect())
}

/// The text of page `n` (from 1), in runs along its lines (`PageText::runs`), and its links.
pub fn layer(doc: &Doc, n: usize) -> Result<super::pdfium::Layer, String> {
    super::pdfium::layer_of(doc, n.checked_sub(1).ok_or("No such page.")?)
}

/// Page `n`'s (from 1) links alone, without its text: reading a page's text for its links took
/// about 20 ms a page of small print (its links, under 1 ms), and held up drawing pages, which
/// wait for PDFium meanwhile.
pub fn links(doc: &Doc, n: usize) -> Result<Vec<super::pdfium::Link>, String> {
    super::pdfium::links_of(doc, n.checked_sub(1).ok_or("No such page.")?)
}

#[cfg(test)]
mod tests {
    use lopdf::{Bookmark, Document, Object, ObjectId, dictionary};

    #[test]
    fn page_sizes_are_named() {
        assert_eq!(super::page_size(595.0, 842.0), "A4, 210 × 297 mm");
        assert_eq!(super::page_size(792.0, 612.0), "Letter, 279 × 216 mm");
        assert_eq!(super::page_size(100.0, 100.0), "35 × 35 mm");
    }

    #[test]
    fn info_rows_leave_out_what_is_missing() {
        let i = super::Info {
            title: Some("T".into()),
            pages: 3,
            ..Default::default()
        };
        let rows = i.rows();
        assert_eq!(rows[0], ("Title", "T".to_string()));
        assert_eq!(rows[1], ("Pages", "3".to_string()));
        assert_eq!(rows.last().unwrap(), &("Encrypted", "No".to_string()));
        assert_eq!(rows.len(), 3);
    }

    /// These need PDFium (scripts/ferry.sh libs); without it there's nothing to test.
    fn no_pdfium() -> bool {
        crate::preview::pdfium::pdfium().is_none()
    }

    fn opened(file: &[u8]) -> super::Doc {
        crate::preview::pdfium::open_bytes(file).unwrap()
    }

    #[test]
    fn pages_and_headings() {
        if no_pdfium() {
            return;
        }
        let mut doc = Document::with_version("1.7");
        let pages: ObjectId = (1, 0);
        let kids: Vec<ObjectId> = vec![(2, 0), (3, 0), (4, 0)];
        for &k in &kids {
            doc.objects.insert(
                k,
                Object::Dictionary(dictionary! { "Type" => "Page", "Parent" => pages }),
            );
        }
        doc.objects.insert(
            pages,
            Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => kids.iter().map(|&k| k.into()).collect::<Vec<Object>>(), "Count" => 3 }),
        );
        doc.objects.insert(
            (5, 0),
            Object::Dictionary(dictionary! { "Type" => "Catalog", "Pages" => pages }),
        );
        doc.trailer.set("Root", (5, 0));
        doc.max_id = 5;
        let one = doc.add_bookmark(Bookmark::new("One".into(), [0.0; 3], 0, kids[0]), None);
        doc.add_bookmark(
            Bookmark::new("One, part two".into(), [0.0; 3], 0, kids[1]),
            Some(one),
        );
        doc.add_bookmark(Bookmark::new("Two".into(), [0.0; 3], 0, kids[2]), None);
        let at = doc.build_outline().unwrap();
        doc.get_object_mut((5, 0))
            .unwrap()
            .as_dict_mut()
            .unwrap()
            .set("Outlines", at);
        let mut file = Vec::new();
        doc.save_to(&mut file).unwrap();

        let o = super::outline(&opened(&file)).unwrap();
        assert_eq!(o.pages, 3);
        let got: Vec<_> = o
            .headings
            .iter()
            .map(|h| (h.title.as_str(), h.level, h.page))
            .collect();
        assert_eq!(got, [("One", 1, 1), ("One, part two", 2, 2), ("Two", 1, 3)]);

        assert!(crate::preview::pdfium::open_bytes(b"not a pdf").is_err());
    }

    /// A PDF with one page per text, in Courier.
    fn with_text(texts: &[&str]) -> Vec<u8> {
        use lopdf::content::{Content, Operation};
        let mut doc = Document::with_version("1.5");
        let pages: ObjectId = doc.new_object_id();
        let font = doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Courier", "Encoding" => "WinAnsiEncoding" });
        let resources = doc.add_object(dictionary! { "Font" => dictionary! { "F1" => font } });
        let mut kids: Vec<Object> = vec![];
        for t in texts {
            let content = Content {
                operations: vec![
                    Operation::new("BT", vec![]),
                    Operation::new("Tf", vec!["F1".into(), 12.into()]),
                    Operation::new("Td", vec![72.into(), 700.into()]),
                    Operation::new("Tj", vec![Object::string_literal(*t)]),
                    Operation::new("ET", vec![]),
                ],
            };
            let stream = doc.add_object(lopdf::Stream::new(
                dictionary! {},
                content.encode().unwrap(),
            ));
            kids.push(
                doc.add_object(
                    dictionary! { "Type" => "Page", "Parent" => pages, "Contents" => stream, "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()] },
                )
                .into(),
            );
        }
        let count = kids.len() as i64;
        doc.objects.insert(pages, Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => count, "Resources" => resources }));
        let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
        doc.trailer.set("Root", catalog);
        let mut file = Vec::new();
        doc.save_to(&mut file).unwrap();
        file
    }

    fn query(find: &str) -> super::Query {
        serde_json::from_value(serde_json::json!({ "find": find })).unwrap()
    }

    #[test]
    fn finds_text_by_page() {
        if no_pdfium() {
            return;
        }
        let file = with_text(&["The cat sat.", "No match here.", "A cat and a Cat."]);
        let file = opened(&file);
        let f = super::find(&file, &query("cat")).unwrap();
        assert_eq!(f.total, 3);
        let got: Vec<_> = f
            .hits
            .iter()
            .map(|h| (h.path.as_str(), h.label.as_str(), h.count))
            .collect();
        assert_eq!(got, [("1", "Page 1", 1), ("3", "Page 3", 2)]);
        assert_eq!(f.hits[0].snippets[0].text, "cat");

        let mut q = query("Cat");
        q.match_case = true;
        assert_eq!(super::find(&file, &q).unwrap().total, 1);
        let mut q = query("c.t");
        q.regex = true;
        assert_eq!(super::find(&file, &q).unwrap().total, 3);
        assert_eq!(super::find(&file, &query("  ")).unwrap().total, 0);
    }

    #[test]
    fn pdf_dates() {
        use super::pdf_date;
        assert_eq!(
            pdf_date("D:20240301140500+01'00'").unwrap(),
            "2024-03-01 14:05 +01:00"
        );
        assert_eq!(
            pdf_date("D:20240301140500Z").unwrap(),
            "2024-03-01 14:05 UTC"
        );
        assert_eq!(pdf_date("D:2024").unwrap(), "2024-01-01");
        assert_eq!(pdf_date("20240301").unwrap(), "2024-03-01");
        assert_eq!(
            pdf_date("D:199912311259-05'30").unwrap(),
            "1999-12-31 12:59 -05:30"
        );
        assert_eq!(pdf_date("yesterday"), None);
        assert_eq!(pdf_date("D:202"), None);
    }

    #[test]
    fn info_of_a_pdf() {
        if no_pdfium() {
            return;
        }
        let mut doc = lopdf::Document::load_mem(&with_text(&["One", "Two"])).unwrap();
        let at = doc.add_object(dictionary! {
            "Title" => Object::string_literal("A title"),
            "Author" => Object::string_literal("Someone"),
            "CreationDate" => Object::string_literal("D:20240301140500Z"),
            "Producer" => Object::string_literal(""),
        });
        doc.trailer.set("Info", at);
        let mut file = Vec::new();
        doc.save_to(&mut file).unwrap();
        let i = super::info(&opened(&file));
        assert_eq!(i.title.as_deref(), Some("A title"));
        assert_eq!(i.author.as_deref(), Some("Someone"));
        assert_eq!(i.created.as_deref(), Some("2024-03-01 14:05 UTC"));
        assert_eq!(i.producer, None);
        assert_eq!(i.pages, 2);
        assert_eq!(i.page_size, Some([612.0, 792.0]));
        assert_eq!(i.version.as_deref(), Some("1.5"));
        assert!(!i.encrypted);
        assert!(i.attachments.is_empty());
    }

    #[test]
    fn finds_whole_words() {
        if no_pdfium() {
            return;
        }
        let file = with_text(&["cat concat cats (cat)", "Cat_1 cat."]);
        let file = opened(&file);
        let mut q = query("cat");
        q.whole_word = true;
        let f = super::find(&file, &q).unwrap();
        let got: Vec<_> = f.hits.iter().map(|h| (h.path.as_str(), h.count)).collect();
        assert_eq!(got, [("1", 2), ("2", 1)]);
        // The marks are of the same matches.
        assert_eq!(super::marks(&file, 1, &q).unwrap().len(), 2);
        q.regex = true;
        q.find = "c.t".into();
        assert_eq!(super::find(&file, &q).unwrap().total, 3);
        q.whole_word = false;
        assert_eq!(super::find(&file, &q).unwrap().total, 6);
    }

    #[test]
    fn pages_drawn_and_matches_marked() {
        if no_pdfium() {
            return;
        }
        let bytes = with_text(&["The cat sat.", "A cat and a Cat."]);
        let file = opened(&bytes);
        assert_eq!(
            crate::preview::pdfium::sizes(&file),
            [[612.0, 792.0], [612.0, 792.0]]
        );

        let drawn = crate::preview::pdfium::render(&file, 0, 300, None).unwrap();
        let (w, h) = (
            u32::from_le_bytes(drawn[..4].try_into().unwrap()),
            u32::from_le_bytes(drawn[4..8].try_into().unwrap()),
        );
        assert_eq!((w, h), (300, 388));
        assert_eq!(drawn.len(), 8 + 300 * 388 * 4);
        // White and opaque in the corner, with the text drawn somewhere.
        assert_eq!(drawn[8..12], [255, 255, 255, 255]);
        assert!(drawn[8..].as_chunks::<4>().0.iter().all(|p| p[3] == 255));
        assert!(drawn[8..].as_chunks::<4>().0.iter().any(|p| p[0] < 200));
        assert!(crate::preview::pdfium::render(&file, 5, 300, None).is_err());

        // A piece of the page drawn 3000 wide: the text's corner, 72 points in and 92 down, is
        // as dark as where it is in the whole page drawn that wide.
        let whole = crate::preview::pdfium::render(&file, 0, 3000, None).unwrap();
        let piece =
            crate::preview::pdfium::render(&file, 0, 3000, Some([300, 300, 400, 200])).unwrap();
        assert_eq!(piece[..8], [144, 1, 0, 0, 200, 0, 0, 0]);
        assert_eq!(piece.len(), 8 + 400 * 200 * 4);
        let at = |px: &[u8], w: usize, x: usize, y: usize| px[8 + (y * w + x) * 4];
        let mut same = 0;
        for y in 0..200 {
            for x in 0..400 {
                same += usize::from(at(&piece, 400, x, y) == at(&whole, 3000, 300 + x, 300 + y));
            }
        }
        assert!(same > 400 * 200 * 99 / 100, "{same}");
        assert!(piece[8..].as_chunks::<4>().0.iter().any(|p| p[0] < 200));

        let marks = super::marks(&file, 2, &query("cat")).unwrap();
        assert_eq!(marks.len(), 2);
        // One box each, on the line drawn 72 points in and 92 down (of 612 × 792).
        for m in &marks {
            assert_eq!(m.len(), 1);
            let [x, y, w, h] = m[0];
            assert!(
                x > 72.0 / 612.0 - 0.01
                    && y > 80.0 / 792.0
                    && y < 100.0 / 792.0
                    && w > 0.0
                    && h > 0.0,
                "{m:?}"
            );
        }
        assert!(marks[0][0][0] < marks[1][0][0]);
        assert!(super::marks(&file, 9, &query("cat")).is_err());
    }

    #[test]
    fn text_in_runs() {
        if no_pdfium() {
            return;
        }
        let file = with_text(&["The cat sat.", "A cat and a Cat."]);
        let file = opened(&file);
        let runs = super::layer(&file, 2).unwrap().runs;
        let t: String = runs.iter().map(|r| format!("{}{}", r.t, r.e)).collect();
        assert_eq!(t.trim_end(), "A cat and a Cat.");
        for r in &runs {
            let [x, y, w, h] = r.b;
            assert!(
                x > 0.1 && y > 0.1 && y < 0.13 && w > 0.0 && h > 0.0,
                "{r:?}"
            );
        }
        assert!(super::layer(&file, 0).is_err() && super::layer(&file, 3).is_err());
    }

    #[test]
    fn links_to_pages_and_the_web() {
        if no_pdfium() {
            return;
        }
        let mut doc = Document::with_version("1.5");
        let pages: ObjectId = doc.new_object_id();
        let second: ObjectId = doc.new_object_id();
        let box_of =
            |x: i64| -> Object { vec![x.into(), 600.into(), (x + 100).into(), 620.into()].into() };
        let web = doc.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Link", "Rect" => box_of(72),
        "A" => dictionary! { "S" => "URI", "URI" => Object::string_literal("https://example.com/a") } });
        let to_page = doc.add_object(
            dictionary! { "Type" => "Annot", "Subtype" => "Link", "Rect" => box_of(200),
            "Dest" => vec![second.into(), "Fit".into()] },
        );
        let file = doc.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Link", "Rect" => box_of(330),
        "A" => dictionary! { "S" => "URI", "URI" => Object::string_literal("file:///etc/passwd") } });
        let media: Object = vec![0.into(), 0.into(), 612.into(), 792.into()].into();
        let first = doc.add_object(
            dictionary! { "Type" => "Page", "Parent" => pages, "MediaBox" => media.clone(),
            "Annots" => vec![web.into(), to_page.into(), file.into()] },
        );
        doc.objects.insert(second, Object::Dictionary(dictionary! { "Type" => "Page", "Parent" => pages, "MediaBox" => media, "Rotate" => 90 }));
        doc.objects.insert(pages, Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![first.into(), second.into()], "Count" => 2 }));
        let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
        doc.trailer.set("Root", catalog);
        let mut bytes = Vec::new();
        doc.save_to(&mut bytes).unwrap();

        let bytes = opened(&bytes);
        // The second page is turned on its side.
        assert_eq!(
            crate::preview::pdfium::sizes(&bytes),
            [[612.0, 792.0], [792.0, 612.0]]
        );
        let links = super::links(&bytes, 1).unwrap();
        assert_eq!(super::layer(&bytes, 1).unwrap().links, links);
        let to: Vec<_> = links.iter().map(|l| (l.page, l.uri.as_deref())).collect();
        assert_eq!(to, [(None, Some("https://example.com/a")), (Some(2), None)]);
        let [x, y, w, h] = links[0].b;
        assert!(
            (x - 72.0 / 612.0).abs() < 0.01 && (y - 172.0 / 792.0).abs() < 0.01,
            "{:?}",
            links[0]
        );
        assert!(
            (w - 100.0 / 612.0).abs() < 0.01 && (h - 20.0 / 792.0).abs() < 0.01,
            "{:?}",
            links[0]
        );
        assert!(super::layer(&bytes, 2).unwrap().links.is_empty());
        assert!(
            crate::preview::pdfium::openable("MAILTO:a@b.c")
                && !crate::preview::pdfium::openable("javascript:x")
        );
    }

    /// PDFium takes any answer but none for a whole block, so a read cut short where the
    /// reader's window ends would leave the rest of the block as it was.
    #[test]
    fn a_pdf_stored_in_a_zip_reads_as_its_bytes_do() {
        if no_pdfium() {
            return;
        }
        // Many small pages, so objects lie across the ends of several of the reader's windows:
        // PDFium reads them 512 bytes at a time (a big stream it reads whole, after looking at its
        // end, which moves the window).
        let texts: Vec<String> = (0..4000).map(|p| format!("This is page {p}.")).collect();
        let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
        let pdf = with_text(&texts);
        assert!(pdf.len() > 3 * crate::device_reader::CHUNK);
        let dir = tempfile::tempdir().unwrap();
        let at = dir.path().join("a.zip");
        std::fs::write(
            &at,
            ferry_zip::write([("in/a.pdf", &pdf[..], false)]).unwrap(),
        )
        .unwrap();
        let dev = std::sync::Arc::new(crate::Device::new(Box::new(crate::local::Local)));
        let path = crate::platform::app_path(&at);
        let size = std::fs::metadata(&at).unwrap().len();
        assert!(
            crate::preview::zipped::stored_span(&dev, &path, size, "in/a.pdf")
                .unwrap()
                .is_some()
        );
        let key = crate::preview::pdfium::Key {
            src: "test".into(),
            path: path.clone(),
            size,
            mtime: 0,
            inner: Some("in/a.pdf".into()),
        };
        let zipped = crate::preview::pdfium::doc(key, None, || {
            crate::preview::pdfium::zipped_reader(&dev, &path, size, "in/a.pdf")
        })
        .unwrap();
        let whole = opened(&pdf);
        for n in 0..texts.len() {
            let a = crate::preview::pdfium::text_of(&zipped, n).unwrap().text;
            let b = crate::preview::pdfium::text_of(&whole, n).unwrap().text;
            assert_eq!(a, b, "page {}", n + 1);
        }
    }

    #[test]
    fn a_link_after_a_note_is_listed_once() {
        if no_pdfium() {
            return;
        }
        let mut doc = Document::load_mem(&with_text(&["One"])).unwrap();
        let rect =
            |x: i64| -> Object { vec![x.into(), 600.into(), (x + 50).into(), 620.into()].into() };
        let note = |x: i64| dictionary! { "Type" => "Annot", "Subtype" => "Text", "Rect" => rect(x), "Contents" => Object::string_literal("A note") };
        let link = |x: i64| {
            dictionary! { "Type" => "Annot", "Subtype" => "Link", "Rect" => rect(x),
            "A" => dictionary! { "S" => "URI", "URI" => Object::string_literal("https://example.com/a") } }
        };
        // Two links to one place, side by side, are still two.
        let annots: Vec<Object> = [
            note(10),
            note(70),
            link(130),
            link(190),
            note(250),
            link(310),
        ]
        .into_iter()
        .map(|a| doc.add_object(a).into())
        .collect();
        let page = doc.get_pages()[&1];
        doc.get_object_mut(page)
            .unwrap()
            .as_dict_mut()
            .unwrap()
            .set("Annots", annots);
        let mut file = Vec::new();
        doc.save_to(&mut file).unwrap();
        let links = super::links(&opened(&file), 1).unwrap();
        let at: Vec<i64> = links
            .iter()
            .map(|l| (l.b[0] * 612.0).round() as i64)
            .collect();
        assert_eq!(at, [130, 190, 310]);
    }

    #[test]
    fn a_pdf_locked_with_aes_256_that_opens_without_a_password_is_encrypted() {
        use lopdf::encryption::crypt_filters::{Aes256CryptFilter, CryptFilter};
        if no_pdfium() {
            return;
        }
        let mut doc = Document::load_mem(&with_text(&["One"])).unwrap();
        let id = || Object::string_literal("0123456789abcdef");
        doc.trailer.set("ID", vec![id(), id()]);
        let filter: std::sync::Arc<dyn CryptFilter> = std::sync::Arc::new(Aes256CryptFilter);
        let state = lopdf::EncryptionState::try_from(lopdf::EncryptionVersion::V5 {
            encrypt_metadata: true,
            crypt_filters: [(b"StdCF".to_vec(), filter)].into(),
            file_encryption_key: &[7u8; 32],
            stream_filter: b"StdCF".to_vec(),
            string_filter: b"StdCF".to_vec(),
            owner_password: "owner",
            user_password: "",
            permissions: lopdf::Permissions::all(),
        })
        .unwrap();
        doc.encrypt(&state).unwrap();
        let mut file = Vec::new();
        doc.save_to(&mut file).unwrap();
        let file = opened(&file);
        assert_eq!(
            crate::preview::pdfium::text_of(&file, 0)
                .unwrap()
                .text
                .trim_end(),
            "One"
        );
        assert!(super::info(&file).encrypted);
    }
    /// The document `read` reads, through the cache.
    fn read_from(
        name: &str,
        read: impl std::io::Read + std::io::Seek + Send + 'static,
    ) -> Result<std::sync::Arc<super::Doc>, String> {
        use crate::preview::pdfium::{Input, Key, doc};
        let key = Key {
            src: "test".into(),
            path: name.into(),
            size: 0,
            mtime: 0,
            inner: None,
        };
        doc(key, None, || Ok(Input::Reader(Box::new(read))))
    }

    type Answer = fn() -> std::io::Result<usize>;

    /// A reader of `pdf` that gives at most `most` bytes at a time, and after `good` reads
    /// answers as `then` does.
    struct Odd {
        pdf: std::io::Cursor<Vec<u8>>,
        most: usize,
        good: usize,
        then: Answer,
    }

    impl std::io::Read for Odd {
        fn read(&mut self, to: &mut [u8]) -> std::io::Result<usize> {
            if self.good == 0 {
                return (self.then)();
            }
            self.good -= 1;
            let most = self.most.min(to.len());
            self.pdf.read(&mut to[..most])
        }
    }

    impl std::io::Seek for Odd {
        fn seek(&mut self, to: std::io::SeekFrom) -> std::io::Result<u64> {
            self.pdf.seek(to)
        }
    }

    #[test]
    fn a_pdf_read_a_few_bytes_at_a_time_is_whole() {
        if no_pdfium() {
            return;
        }
        let few = Odd {
            pdf: std::io::Cursor::new(with_text(&["One page.", "Another."])),
            most: 3,
            good: usize::MAX,
            then: || Ok(0),
        };
        let doc = read_from("few", few).unwrap();
        let text = |n| crate::preview::pdfium::text_of(&doc, n).unwrap().text;
        assert_eq!((text(0).trim(), text(1).trim()), ("One page.", "Another."));
    }

    #[test]
    fn a_reader_that_fails_or_panics_stops_only_its_pdf() {
        if no_pdfium() {
            return;
        }
        let texts: Vec<String> = (0..300).map(|p| format!("This is page {p}.")).collect();
        let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
        let pdf = with_text(&texts);
        let fails: [(&str, Answer, &str); 3] = [
            (
                "gone",
                || Err(std::io::Error::other("the phone is gone")),
                "Couldn't read the PDF: the phone is gone",
            ),
            (
                "short",
                || Ok(0),
                "Couldn't read the PDF: the file ended too soon.",
            ),
            (
                "panics",
                || panic!("a reader's panic, as the test asks for"),
                "Couldn't read the PDF: reading the file stopped with an error in Ferry.",
            ),
        ];
        for (name, then, why) in fails {
            let odd = |good| Odd {
                pdf: std::io::Cursor::new(pdf.clone()),
                most: usize::MAX,
                good,
                then,
            };
            assert_eq!(read_from(name, odd(0)).err().as_deref(), Some(why));
            // Opened, then failing at some page: an error or an empty page, and Ferry goes on.
            let opened = (1..500).find_map(|good| read_from(name, odd(good)).ok());
            let doc = opened.unwrap();
            let lost = (0..texts.len())
                .filter(|&n| {
                    let _ = crate::preview::pdfium::render(&doc, n, 100, None);
                    crate::preview::pdfium::text_of(&doc, n)
                        .map_or(true, |t| t.text.trim() != texts[n])
                })
                .count();
            assert!(lost > 0, "{name}");
        }
        assert_eq!(super::outline(&opened(&pdf)).unwrap().pages, texts.len());
    }

    #[test]
    fn many_threads_draw_read_and_let_go_of_more_pdfs_than_are_kept() {
        use crate::preview::pdfium::{render, text_of};
        if no_pdfium() {
            return;
        }
        let words = ["Apples", "Pears", "Plums"];
        let pdfs = words.map(|w| with_text(&[w, w]));
        std::thread::scope(|s| {
            for thread in 0..8 {
                let pdfs = &pdfs;
                s.spawn(move || {
                    for turn in 0..30 {
                        let (of, page) = ((thread + turn) % 3, turn % 2);
                        let read = std::io::Cursor::new(pdfs[of].clone());
                        let doc = read_from(words[of], read).unwrap();
                        assert_eq!(text_of(&doc, page).unwrap().text.trim(), words[of]);
                        let drawn = render(&doc, page, 120, None).unwrap();
                        assert_eq!(drawn[..4], 120u32.to_le_bytes());
                        assert_eq!(super::info(&doc).pages, 2);
                    }
                });
            }
        });
    }

    /// Run with AddressSanitizer too, which sees PDFium use what a `Doc` had freed.
    #[test]
    fn a_form_read_from_a_reader_is_drawn_and_let_go() {
        if no_pdfium() {
            return;
        }
        let mut doc = Document::load_mem(&with_text(&["A form."])).unwrap();
        let page = doc.get_pages()[&1];
        let field = doc.add_object(dictionary! {
            "Type" => "Annot", "Subtype" => "Widget", "FT" => "Tx", "F" => 4,
            "T" => Object::string_literal("name"), "V" => Object::string_literal("Ferry"),
            "Rect" => vec![72.into(), 600.into(), 300.into(), 630.into()], "P" => page,
        });
        doc.get_object_mut(page)
            .unwrap()
            .as_dict_mut()
            .unwrap()
            .set("Annots", vec![field.into()]);
        doc.catalog_mut().unwrap().set(
            "AcroForm",
            dictionary! { "Fields" => vec![field.into()], "DA" => Object::string_literal("/Helv 12 Tf 0 g") },
        );
        let mut pdf = vec![];
        doc.save_to(&mut pdf).unwrap();
        for turn in 0..3 {
            let read = std::io::Cursor::new(pdf.clone());
            let doc = read_from(&format!("form {turn}"), read).unwrap();
            assert!(doc.has_form());
            assert!(crate::preview::pdfium::render(&doc, 0, 300, None).is_ok());
        }
    }
}
