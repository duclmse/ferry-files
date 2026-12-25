use super::*;
use lopdf::{Dictionary, Document, Object, ObjectId, dictionary};
use std::io::Cursor;

/// Four pages, the third turned, and:
/// One (page 1, with a colour, open) > Part (page 2, by a named place) ; Web ; Two (page 4, closed)
/// > Deep (page 4, an action).
fn sample() -> Document {
    let mut doc = Document::with_version("1.7");
    let pages: ObjectId = (1, 0);
    let kids: Vec<ObjectId> = (2..6).map(|n| (n, 0)).collect();
    for &k in &kids {
        let mut d = dictionary! { "Type" => "Page", "Parent" => pages };
        if k.0 == 4 {
            d.set("Rotate", 90);
        }
        doc.objects.insert(k, Object::Dictionary(d));
    }
    let kid = |k: usize| Object::Reference(kids[k]);
    let dict = |d: Dictionary| Object::Dictionary(d);
    let objects = [
        (
            1,
            dictionary! {
                "Type" => "Pages", "Count" => 4, "Kids" => (0..4).map(kid).collect::<Vec<_>>(),
                "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
            },
        ),
        (
            6,
            dictionary! {
                "Type" => "Catalog", "Pages" => pages, "Outlines" => (7, 0),
                "Names" => dictionary! { "Dests" => dictionary! { "Names" => vec![
                    Object::string_literal("part"),
                    dict(dictionary! { "D" => vec![kid(1), "Fit".into()] }),
                ] } },
            },
        ),
        (
            7,
            dictionary! { "Type" => "Outlines", "First" => (8, 0), "Last" => (11, 0), "Count" => 4 },
        ),
        (
            8,
            dictionary! {
                "Title" => Object::string_literal("One"), "Parent" => (7, 0), "Next" => (10, 0),
                "First" => (9, 0), "Last" => (9, 0), "Count" => 1,
                "Dest" => vec![kid(0), "XYZ".into(), 10.into(), 500.into(), Object::Null],
                "C" => vec![1.into(), 0.into(), 0.into()],
            },
        ),
        (
            9,
            dictionary! {
                "Title" => Object::string_literal("Part"), "Parent" => (8, 0),
                "Dest" => Object::string_literal("part"),
            },
        ),
        (
            10,
            dictionary! {
                "Title" => Object::string_literal("Web"), "Parent" => (7, 0), "Prev" => (8, 0),
                "Next" => (11, 0),
                "A" => dictionary! { "S" => "URI", "URI" => Object::string_literal("https://example.com") },
            },
        ),
        (
            11,
            dictionary! {
                "Title" => Object::string_literal("Two"), "Parent" => (7, 0), "Prev" => (10, 0),
                "First" => (12, 0), "Last" => (12, 0), "Count" => -1,
                "Dest" => vec![kid(3), "Fit".into()],
            },
        ),
        (
            12,
            dictionary! {
                "Title" => Object::string_literal("Deep"), "Parent" => (11, 0),
                "A" => dictionary! { "S" => "GoTo", "D" => vec![kid(3), "Fit".into()] },
            },
        ),
    ];
    for (n, d) in objects {
        doc.objects.insert((n, 0), dict(d));
    }
    doc.trailer.set("Root", (6, 0));
    doc.max_id = 12;
    doc
}

fn table(doc: &mut Document) -> Vec<u8> {
    let mut out = vec![];
    doc.save_to(&mut out).unwrap();
    out
}

/// With its index a stream and its objects in streams.
fn streams(doc: &mut Document) -> Vec<u8> {
    let mut out = vec![];
    doc.save_modern(&mut out).unwrap();
    assert!(out.windows(6).any(|w| w == b"ObjStm"));
    out
}

fn items(b: &[u8]) -> Vec<Item> {
    read(Cursor::new(b)).unwrap()
}

/// "One 1 p1" and the like: title, level, page.
fn said(items: &[Item]) -> Vec<String> {
    items
        .iter()
        .map(|h| match (h.page, &h.link) {
            (Some(p), _) => format!("{} {} p{p}", h.title, h.level),
            (None, l) => format!("{} {} {}", h.title, h.level, l.as_deref().unwrap_or("-")),
        })
        .collect()
}

/// `b` saved with `to`, checked to read back the same here, in PDFium and in lopdf.
fn saved(b: &[u8], to: &[Item]) -> Vec<u8> {
    let more = Parts::of(Cursor::new(b)).unwrap().update(to).unwrap();
    let out = [b, &more.unwrap()].concat();
    let f = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(f.path(), &out).unwrap();
    check(f.path(), to, 4).unwrap();
    assert_eq!(said(&items(&out)), said(to));
    let doc = Document::load_mem(&out).unwrap();
    assert_eq!(doc.get_pages().len(), 4);
    out
}

fn dict(b: &[u8], n: u32) -> String {
    let mut out = vec![];
    PdfFile::open(Cursor::new(b))
        .unwrap()
        .object((n, 0))
        .unwrap()
        .write(&mut out);
    String::from_utf8(out).unwrap()
}

#[test]
fn headings_are_read_with_where_they_go() {
    for b in [table(&mut sample()), streams(&mut sample())] {
        assert_eq!(
            said(&items(&b)),
            [
                "One 1 p1",
                "Part 2 p2",
                "Web 1 https://example.com",
                "Two 1 p4",
                "Deep 2 p4"
            ]
        );
    }
}

#[test]
fn a_list_left_alone_writes_nothing() {
    let b = table(&mut sample());
    let mut parts = Parts::of(Cursor::new(&b)).unwrap();
    let same = parts.items.clone();
    assert_eq!(parts.update(&same).unwrap(), None);
}

#[test]
fn changes_are_added_and_what_was_there_kept() {
    for b in [table(&mut sample()), streams(&mut sample())] {
        let mut h = items(&b);
        h[0].title = "Một (1)".into();
        let at = add(&mut h, "New".into(), 3);
        assert_eq!(at, 2);
        assert_eq!(h[at].level, 2);
        shift(&mut h, at, Move::Out).unwrap();
        let out = saved(&b, &h);
        assert_eq!(
            said(&h),
            [
                "Một (1) 1 p1",
                "Part 2 p2",
                "New 1 p3",
                "Web 1 https://example.com",
                "Two 1 p4",
                "Deep 2 p4"
            ]
        );
        let one = dict(&out, 8);
        assert!(
            one.contains("/C [1 0 0]") && one.contains("/XYZ 10 500 null"),
            "{one}"
        );
        assert!(dict(&out, 9).contains("(part)"));
        assert!(dict(&out, 11).contains("/Count -1"));
        assert!(dict(&out, 7).contains("/Count 5"));
        // Saved again on top of that, as a page turned is named without a place on it.
        let mut h = items(&out);
        assert!(dict(&out, h[2].was.as_ref().unwrap().at.0).contains("/XYZ null null null"));
        h[3].go_to(2);
        h.remove(5);
        let again = saved(&out, &h);
        let web = dict(&again, 10);
        assert!(
            web.contains("/XYZ null 792 null") && !web.contains("URI"),
            "{web}"
        );
        assert!(!dict(&again, 11).contains("/First"));
        assert!(!dict(&again, 11).contains("/Count"));
    }
}

#[test]
fn a_pdf_without_an_outline_gets_one_and_can_lose_it() {
    for save in [table, streams] {
        let mut doc = sample();
        for n in 7..=12 {
            doc.objects.remove(&(n, 0));
        }
        let root = doc.get_object_mut((6, 0)).unwrap();
        root.as_dict_mut().unwrap().remove(b"Outlines");
        let b = save(&mut doc);
        assert!(items(&b).is_empty());
        assert_eq!(
            Parts::of(Cursor::new(&b)).unwrap().update(&[]).unwrap(),
            None
        );
        let mut h = vec![];
        add(&mut h, "B".into(), 2);
        add(&mut h, "A".into(), 1);
        assert_eq!(said(&h), ["A 1 p1", "B 1 p2"]);
        shift(&mut h, 1, Move::In).unwrap();
        let out = saved(&b, &h);
        saved(&out, &[]);
    }
}

#[test]
fn headings_move_with_those_under_them() {
    let b = table(&mut sample());
    let start = items(&b);
    let titles = |h: &[Item]| {
        h.iter()
            .map(|h| format!("{}{}", h.title, h.level))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let moved = |i, m| {
        let mut h = start.clone();
        let at = shift(&mut h, i, m);
        assert_eq!(at.is_some(), can_move(&start, i, m));
        if let Some(at) = at {
            assert_eq!(h[at].title, start[i].title);
            assert_eq!(said(&items(&saved(&b, &h))), said(&h));
        }
        at.map(|_| titles(&h))
    };
    let is = |s: &str| Some(s.to_string());
    assert_eq!(titles(&start), "One1 Part2 Web1 Two1 Deep2");
    assert_eq!(moved(0, Move::Down), is("Web1 One1 Part2 Two1 Deep2"));
    assert_eq!(moved(3, Move::Up), is("One1 Part2 Two1 Deep2 Web1"));
    assert_eq!(moved(3, Move::In), is("One1 Part2 Web1 Two2 Deep3"));
    assert_eq!(moved(1, Move::Out), is("One1 Part1 Web1 Two1 Deep2"));
    for (i, m) in [
        (0, Move::Up),
        (0, Move::In),
        (0, Move::Out),
        (1, Move::Up),
        (1, Move::Down),
        (3, Move::Down),
    ] {
        assert_eq!(moved(i, m), None);
    }
    // Out of a heading with more under it: those stay under it.
    let mut h = start.clone();
    shift(&mut h, 2, Move::In).unwrap();
    assert_eq!(shift(&mut h, 1, Move::Out), Some(2));
    assert_eq!(titles(&h), "One1 Web2 Part1 Two1 Deep2");
}

#[test]
fn what_cannot_be_changed_safely_is_refused() {
    let said = |doc: &mut Document| read(Cursor::new(table(doc))).unwrap_err();
    let mut doc = sample();
    doc.trailer.set("Encrypt", dictionary! { "V" => 4 });
    assert!(said(&mut doc).contains("encrypted"));
    let mut doc = sample();
    let root = doc.get_object_mut((6, 0)).unwrap().as_dict_mut().unwrap();
    root.set("AcroForm", dictionary! { "SigFlags" => 3 });
    assert!(said(&mut doc).contains("signed"));
    // An outline that goes round in circles.
    let mut doc = sample();
    let two = doc.get_object_mut((11, 0)).unwrap().as_dict_mut().unwrap();
    two.set("Next", (8, 0));
    assert_eq!(said(&mut doc), DAMAGED);
    // An index whose places are wrong.
    let mut b = table(&mut sample());
    b.splice(20..20, *b"%moved\n");
    assert_eq!(read(Cursor::new(b)).unwrap_err(), DAMAGED);
}

#[test]
fn bytes_before_the_pdf_are_counted_out() {
    let b = [b"junk\n", &table(&mut sample())[..]].concat();
    let mut h = items(&b);
    h[0].title = "Uno".into();
    saved(&b, &h);
}

#[test]
fn letters_of_every_encoding() {
    assert_eq!(text(b"\xFE\xFF\x1E\xD9"), "ộ");
    assert_eq!(text(b"\xEF\xBB\xBF\xE1\xBB\x99"), "ộ");
    assert_eq!(text(b"a\x84\xE9\xA0\x92"), "a—é€™");
    for s in ["Plain (1)", "Mục lục 😀", "é"] {
        assert_eq!(text(&text_bytes(s)), s);
    }
}

#[test]
fn saving_checks_the_version_and_keeps_the_pages_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.pdf");
    let b = table(&mut sample());
    std::fs::write(&file, &b).unwrap();
    let dev = Device::new(Box::new(crate::local::Local));
    let path = crate::platform::app_path(&file);
    let (mut h, version) = open(&dev, &path).unwrap();
    h[1].title = "Changed".into();
    assert!(save(&dev, &path, &h, "another").is_err());
    assert_eq!(std::fs::read(&file).unwrap(), b);
    let done = save(&dev, &path, &h, &version).unwrap();
    let now = std::fs::read(&file).unwrap();
    assert!(now.starts_with(&b) && now.len() > b.len());
    assert_eq!(done.entry.unwrap().size, now.len() as u64);
    let (again, v) = open(&dev, &path).unwrap();
    assert_eq!((said(&again), v), (said(&h), done.version));
}

/// Real PDFs (FERRY_TEST_PDFS names a folder, only read): each that opens here must have the
/// headings PDFium finds, and take a change that reads back in both.
#[test]
#[ignore]
fn real_pdfs() {
    fn all(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = e.path();
            match e.file_type() {
                Ok(t) if t.is_dir() => all(&p, out),
                Ok(t) if t.is_file() && p.extension().is_some_and(|x| x == "pdf") => out.push(p),
                _ => {}
            }
        }
    }
    let mut files = vec![];
    all(
        std::env::var_os("FERRY_TEST_PDFS").unwrap().as_ref(),
        &mut files,
    );
    let (mut good, mut wrong) = (0, vec![]);
    let mut refused: BTreeMap<String, usize> = BTreeMap::new();
    let tmp = tempfile::NamedTempFile::new().unwrap();
    for (n, p) in files.iter().enumerate() {
        let Ok(b) = std::fs::read(p) else { continue };
        let Ok(doc) = crate::preview::pdf::pdfium::open_bytes(&b) else {
            continue;
        };
        let mut parts = match Parts::of(Cursor::new(&b)) {
            Ok(p) => p,
            Err(e) => {
                *refused.entry(e).or_default() += 1;
                continue;
            }
        };
        let ours: Vec<_> = (parts.items.iter())
            .map(|h| (h.title.clone(), h.level, h.page))
            .collect();
        let theirs = crate::preview::pdf::bookmarks(&doc);
        // Not in the call below: PDFium would stay locked there while it's asked again.
        let there = doc.hold().page_count(&doc);
        if ours != theirs {
            let odd = ours.iter().zip(&theirs).filter(|(a, b)| a != b).count();
            wrong.push(format!(
                "{n}: {} and {} headings, {odd} differ",
                ours.len(),
                theirs.len()
            ));
        }
        let pages = parts.pages.len();
        let mut h = parts.items.clone();
        let at = add(&mut h, "Thêm".into(), pages.div_ceil(2));
        shift(&mut h, at, Move::Up);
        let done = parts.update(&h).and_then(|more| {
            std::fs::write(tmp.path(), [&b[..], &more.unwrap()].concat()).unwrap();
            check(tmp.path(), &h, there)
        });
        match done {
            Ok(()) => good += 1,
            Err(e) => wrong.push(format!("{n}: {e}")),
        }
    }
    println!(
        "{} files, {good} changed, refused {refused:#?}",
        files.len()
    );
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn headings_dragged_land_where_they_fit() {
    let start = items(&table(&mut sample()));
    let titles = |h: &[Item]| {
        (h.iter().map(|h| format!("{}{}", h.title, h.level)))
            .collect::<Vec<_>>()
            .join(" ")
    };
    assert_eq!(titles(&start), "One1 Part2 Web1 Two1 Deep2");
    let put = |i, to, level| {
        let mut h = start.clone();
        let at = put(&mut h, i, to, level)?;
        assert_eq!(h[at].title, start[i].title);
        let mut last = 0;
        for h in &h {
            assert!((1..=last + 1).contains(&h.level), "{}", h.title);
            last = h.level;
        }
        Some(titles(&h))
    };
    let is = |s: &str| Some(s.to_string());
    assert_eq!(put(3, 0, 1), is("Two1 Deep2 One1 Part2 Web1"));
    assert_eq!(put(3, 0, 5), is("Two1 Deep2 One1 Part2 Web1"));
    assert_eq!(put(3, 2, 2), is("One1 Part2 Two2 Deep3 Web1"));
    // Above Part, it's under One as Part is.
    assert_eq!(put(3, 1, 1), is("One1 Two2 Deep3 Part2 Web1"));
    assert_eq!(put(0, 5, 3), is("Web1 Two1 Deep2 One3 Part4"));
    assert_eq!(put(0, 5, 1), is("Web1 Two1 Deep2 One1 Part2"));
    // Where it is, or among its own: only its level.
    for to in 3..=5 {
        assert_eq!(put(3, to, 1), None);
        assert_eq!(put(3, to, 2), is("One1 Part2 Web1 Two2 Deep3"));
    }
    assert_eq!(put(1, 2, 1), is("One1 Part1 Web1 Two1 Deep2"));
    for i in 0..5 {
        for to in 0..=5 {
            for level in 0..5 {
                put(i, to, level);
            }
        }
    }
}
