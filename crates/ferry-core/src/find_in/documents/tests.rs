use super::super::{Ask, Done, Found, Query, Unsaved, in_folder};
use super::*;
use crate::find::FindOpts;
use crate::preview::pdf::tests::{no_pdfium, with_text};
use crate::preview::peek::tests::book_with;
use crate::{platform, walk};
use std::collections::HashMap;

const W: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;
const S: &str = r#"xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships""#;

fn zipped(parts: &[(&str, &str)]) -> Vec<u8> {
    ferry_zip::write(parts.iter().map(|(n, d)| (*n, d.as_bytes(), true))).unwrap()
}

fn word_file() -> Vec<u8> {
    let p = |t: &str| format!("<w:p><w:r><w:t>{t}</w:t></w:r></w:p>");
    let doc = format!(
        "<w:document {W}><w:body>{}{}<w:tbl><w:tr><w:tc>{}</w:tc><w:tc>{}</w:tc></w:tr></w:tbl></w:body></w:document>",
        p("Nothing here"),
        // A word in two runs.
        "<w:p><w:r><w:t>A nee</w:t></w:r><w:r><w:t>dle</w:t></w:r></w:p>",
        p("left"),
        p("needle right"),
    );
    zipped(&[("word/document.xml", &doc)])
}

fn workbook(rows: &str) -> Vec<u8> {
    zipped(&[
        (
            "xl/workbook.xml",
            &format!(
                r#"<workbook {S}><sheets><sheet name="Costs" sheetId="1" r:id="rId1"/></sheets></workbook>"#
            ),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            r#"<Relationships><Relationship Id="rId1" Target="worksheets/sheet1.xml"/></Relationships>"#,
        ),
        (
            "xl/worksheets/sheet1.xml",
            &format!("<worksheet {S}><sheetData>{rows}</sheetData></worksheet>"),
        ),
    ])
}

fn cell(at: &str, text: &str) -> String {
    format!(r#"<c r="{at}" t="inlineStr"><is><t>{text}</t></is></c>"#)
}

fn search(root: &str, ask: &Ask, unsaved: &HashMap<String, Unsaved>) -> (Vec<Found>, Done) {
    let options = walk::Options {
        hidden: false,
        ignore_rules: true,
        skip: walk::SKIPPED,
        max_files: walk::MOST_FILES,
        follow_links: false,
    };
    let out = Mutex::new(vec![]);
    let done = in_folder(
        root,
        options,
        unsaved,
        &Query::new(ask).unwrap(),
        &AtomicBool::new(false),
        &|f| out.lock().unwrap().push(f),
    )
    .unwrap();
    let mut out = out.into_inner().unwrap();
    out.sort_by(|a, b| a.path.cmp(&b.path));
    (out, done)
}

fn ask(text: &str) -> Ask {
    Ask {
        text: text.into(),
        documents: true,
        ..Ask::default()
    }
}

/// Each line found as "file: place: text".
fn listed(found: &[Found]) -> Vec<String> {
    let line = |f: &Found, l: &super::super::Line| {
        let place = l.place.as_ref().map_or("line".into(), Place::short);
        format!("{}: {place}: {}", f.path, l.text)
    };
    found
        .iter()
        .flat_map(|f| f.lines.iter().map(move |l| line(f, l)))
        .collect()
}

#[test]
fn documents_are_searched_for_their_words_only_when_asked() {
    let dir = tempfile::tempdir().unwrap();
    let w = |name: &str, data: &[u8]| std::fs::write(dir.path().join(name), data).unwrap();
    w("a.txt", b"a needle\n");
    w(
        "b.epub",
        &book_with("<html><body><p>None</p><p>A <b>nee</b>dle, a needle</p></body></html>"),
    );
    w("c.docx", &word_file());
    let rows = format!(
        r#"<row r="1">{}</row><row r="3">{}{}</row>"#,
        cell("A1", "Name"),
        cell("A3", "A needle"),
        cell("B3", "12")
    );
    w("d.xlsx", &workbook(&rows));
    // A text file with a document's name, and a damaged document.
    w("e.docx", b"plain needle\n");
    w("f.docx", b"PK\x03\x04\0\0needle\0");
    let pdf = !no_pdfium();
    if pdf {
        w(
            "g.PDF",
            &with_text(&["Nothing", "One needle and a Needle", "needle"]),
        );
    }
    let root = platform::app_path(dir.path());
    let none = HashMap::new();

    let (found, done) = search(
        &root,
        &Ask {
            documents: false,
            ..ask("needle")
        },
        &none,
    );
    assert_eq!(
        listed(&found),
        ["a.txt: line: a needle", "e.docx: line: plain needle"]
    );
    assert!(found.iter().all(|f| !f.document));
    // A small PDF is text to the encodings' own test, so it's counted as binary or not by that.
    assert!(done.binary >= 4, "{done:?}");

    let (found, done) = search(&root, &ask("needle"), &none);
    let mut want = vec![
        "a.txt: line: a needle",
        "b.epub: ch. 1: A needle, a needle",
        "c.docx: ¶ 2: A needle",
        "c.docx: ¶ 3: left needle right",
        "d.xlsx: row 3: A needle 12",
        "e.docx: line: plain needle",
    ];
    if pdf {
        want.push("g.PDF: p. 2: One needle and a Needle");
        want.push("g.PDF: p. 3: needle");
    }
    assert_eq!(listed(&found), want);
    assert_eq!((done.unreadable, done.binary, done.partly), (1, 0, 0));
    assert_eq!(found[1].lines[0].matches.len(), 2);
    assert_eq!(
        found[1].lines[0].place.as_ref().unwrap().name(),
        Some("First")
    );
    for f in &found {
        assert_eq!(f.document, f.lines[0].place.is_some(), "{}", f.path);
        assert!(f.lines.windows(2).all(|l| l[0].number < l[1].number));
        for l in &f.lines {
            for m in &l.matches {
                assert_eq!(l.text[m.cols.clone()].to_lowercase(), "needle");
            }
        }
    }

    // Case, regular expressions and file names work as in text files.
    let with = |text: &str, case, word, regex| Ask {
        opts: FindOpts { case, word, regex },
        include: "*.docx, *.xlsx".into(),
        ..ask(text)
    };
    let (found, _) = search(&root, &with(r"^a n\w+$", false, false, true), &none);
    assert_eq!(listed(&found), ["c.docx: ¶ 2: A needle"]);
    let (found, _) = search(&root, &with("Needle", true, false, false), &none);
    assert!(found.is_empty());
    let (found, _) = search(&root, &with("need", false, true, false), &none);
    assert!(found.is_empty());
}

#[test]
fn matches_before_a_line_are_counted_in_its_place() {
    let line = |place: Option<Place>, n: usize| super::super::Line {
        number: 0,
        place,
        text: "".into(),
        shown: String::new(),
        marks: vec![],
        matches: vec![
            super::super::Match {
                cols: 0..1,
                bytes: 0..1
            };
            n
        ],
    };
    let found = |lines| Found {
        path: String::new(),
        encoding: crate::encoding::Encoding::Utf8,
        stamp: Stamp::default(),
        unsaved: false,
        document: true,
        lines,
    };
    let page = |n| Some(Place::Page(n));
    let pdf = found(vec![
        line(page(1), 2),
        line(page(2), 1),
        line(page(2), 3),
        line(page(2), 1),
    ]);
    assert_eq!([0, 1, 2, 3, 9].map(|l| pdf.before(l)), [0, 0, 1, 4, 0]);
    // Word's text is one: its paragraphs all count.
    let word = found(vec![
        line(Some(Place::Paragraph(1)), 2),
        line(Some(Place::Paragraph(4)), 1),
    ]);
    assert_eq!(word.before(1), 2);
    assert_eq!(found(vec![line(None, 1), line(None, 1)]).before(1), 0);
}

#[test]
fn a_match_over_a_line_break_lists_both_lines() {
    let query = Query::new(&ask("two  words")).unwrap();
    let stop = AtomicBool::new(false);
    let mut to = Lines {
        query: &query,
        stop: &stop,
        lines: vec![],
        number: 0,
        matches: 0,
    };
    to.piece("none\r\nhas two\r\nwords here\r\nnone", || Place::Page(1));
    to.piece("two words, two\nwords", || Place::Page(2));
    let lines: Vec<_> = to
        .lines
        .iter()
        .map(|l| (l.number, &*l.text, l.matches.len()))
        .collect();
    // "\r\n" is two breaks here: a number only has to grow from line to line.
    assert_eq!(
        lines,
        [
            (2, "has two  words here", 1),
            (7, "two words, two words", 2)
        ]
    );
    let m = &to.lines[0].matches[0];
    assert_eq!(&to.lines[0].text[m.cols.clone()], "two  words");
}

#[test]
fn rows_the_preview_leaves_out_are_told() {
    let rows: String = (1..=office::ROWS_MAX + 1)
        .map(|r| format!(r#"<row r="{r}"><c r="A{r}"><v>{r}</v></c></row>"#))
        .collect();
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("long.xlsx"), workbook(&rows)).unwrap();
    let root = platform::app_path(dir.path());
    let (found, done) = search(&root, &ask("9999"), &HashMap::new());
    assert_eq!(listed(&found), ["long.xlsx: row 9999: 9999"]);
    assert_eq!(done.partly, 1);
}
