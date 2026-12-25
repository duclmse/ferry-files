use super::*;
use crate::preview::pdf::pdfium;
use crate::preview::pdf::shrink::tests::WATCH;
use std::io::Cursor;

/// A PDF of these objects, numbered from 1; the first is its catalog.
fn pdf(objs: &[String]) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut at = vec![];
    for (i, o) in objs.iter().enumerate() {
        at.push(out.len());
        out.extend(format!("{} 0 obj\n{o}\nendobj\n", i + 1).bytes());
    }
    let xref = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).bytes());
    for a in at {
        out.extend(format!("{a:010} 00000 n \n").bytes());
    }
    out.extend(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R /Info << /Title (T) >> >>\nstartxref\n{xref}\n%%EOF\n",
            objs.len() + 1
        )
        .bytes(),
    );
    out
}

/// Five pages, 100 wide and 201 to 205 high, saying "SAYS-1" to "SAYS-5", their size on the last
/// two from the list they're in. Page 1 links to 2, 4 (by a name) and the web; the headings are
/// One (1) > Part (2), Three (3) > Deep (4), Web, Five (5). Each page has a field and a tag.
pub(crate) fn sample(who: &str) -> Vec<u8> {
    let page = |n: usize, more: &str| {
        format!(
            "<< /Type /Page /Parent {} 0 R /Contents {} 0 R /StructParents {n} \
             /Resources << /Font << /F 30 0 R >> >> {more} >>",
            if n < 4 { 2 } else { 3 },
            10 + n
        )
    };
    let size = |n: usize| format!("/MediaBox [0 0 100 {}]", 200 + n);
    let text = |n: usize| {
        let s = format!("BT /F 12 Tf 10 50 Td ({who}SAYS-{n}) Tj ET");
        format!("<< /Length {} >>\nstream\n{s}\nendstream", s.len())
    };
    let field = |n: usize| {
        format!(
            "<< /Type /Annot /Subtype /Widget /FT /Tx /T (f{n}) /V (value{n}) \
             /Rect [0 0 9 9] /P {} 0 R >>",
            3 + n
        )
    };
    let tag = |n: usize| {
        format!(
            "<< /S /P /P 29 0 R /Pg {} 0 R /ActualText (tag{n}) /K 0 >>",
            3 + n
        )
    };
    pdf(&[
        "<< /Type /Catalog /Pages 2 0 R /Outlines 31 0 R /OpenAction [6 0 R /Fit] \
          /Names << /Dests 9 0 R >> /AcroForm << /Fields [16 0 R 17 0 R 18 0 R 19 0 R 20 0 R] >> \
          /MarkInfo << /Marked true >> /StructTreeRoot 29 0 R \
          /PageLabels << /Nums [0 << /S /r >> 2 << /S /D >>] >> >>"
            .into(),
        "<< /Type /Pages /Count 5 /Kids [4 0 R 5 0 R 6 0 R 3 0 R] >>".into(),
        "<< /Type /Pages /Parent 2 0 R /Count 2 /Kids [7 0 R 8 0 R] /MediaBox [0 0 100 204] \
          /Rotate 90 >>"
            .into(),
        page(
            1,
            &format!(
                "{} /Annots [16 0 R 21 0 R 22 0 R << /Type /Annot /Subtype /Link \
                 /Rect [0 0 9 9] /A << /S /URI /URI (https://example.com) >> >> 23 0 R]",
                size(1)
            ),
        ),
        page(2, &format!("{} /Annots [17 0 R]", size(2))),
        page(3, &format!("{} /Annots [18 0 R]", size(3))),
        page(4, "/Annots [19 0 R]"),
        page(5, "/Annots [20 0 R]"),
        "<< /Names [(four) << /D [7 0 R /Fit] >> (two) [5 0 R /Fit]] >>".into(),
        "null".into(),
        text(1),
        text(2),
        text(3),
        text(4),
        text(5),
        field(1),
        field(2),
        field(3),
        field(4),
        field(5),
        "<< /Type /Annot /Subtype /Link /Rect [0 0 9 9] /Dest [5 0 R /Fit] >>".into(),
        "<< /Type /Annot /Subtype /Link /Rect [0 0 9 9] /Dest (four) >>".into(),
        // To the third page, by its number.
        "<< /Type /Annot /Subtype /Link /Rect [0 0 9 9] /A << /S /GoTo /D [2 /Fit] >> >>".into(),
        tag(1),
        tag(2),
        tag(3),
        tag(4),
        tag(5),
        "<< /Type /StructTreeRoot /K [24 0 R 25 0 R 26 0 R 27 0 R 28 0 R] /ParentTree \
          << /Nums [1 [24 0 R] 2 [25 0 R] 3 [26 0 R] 4 [27 0 R] 5 [28 0 R]] >> >>"
            .into(),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into(),
        "<< /Type /Outlines /First 32 0 R /Last 37 0 R /Count 6 >>".into(),
        "<< /Title (One) /Parent 31 0 R /Next 34 0 R /First 33 0 R /Last 33 0 R /Count 1 \
          /Dest [4 0 R /Fit] >>"
            .into(),
        "<< /Title (Part) /Parent 32 0 R /Dest (two) >>".into(),
        "<< /Title (Three) /Parent 31 0 R /Prev 32 0 R /Next 36 0 R /First 35 0 R /Last 35 0 R \
          /Count 1 /Dest [6 0 R /Fit] >>"
            .into(),
        "<< /Title (Deep) /Parent 34 0 R /A << /S /GoTo /D (four) >> >>".into(),
        "<< /Title (Web) /Parent 31 0 R /Prev 34 0 R /Next 37 0 R /A << /S /URI \
          /URI (https://example.com) >> >>"
            .into(),
        "<< /Title (Five) /Parent 31 0 R /Prev 36 0 R /Dest [8 0 R /Fit] >>".into(),
    ])
}

/// Pages by number (from 1), of the first file, turned `turn` quarters.
fn picks(pages: &[usize], turn: u8) -> Vec<Pick> {
    (pages.iter())
        .map(|p| Pick {
            file: 0,
            page: p - 1,
            turn,
        })
        .collect()
}

fn temp(b: &[u8]) -> Temp {
    let t = Temp::new("pdf-test");
    std::fs::write(&t.0, b).unwrap();
    t
}

/// The PDF made, read back and checked as it's before a save.
fn done(from: &[Vec<u8>], picks: &[Pick], kind: Kind) -> Vec<u8> {
    let from: Vec<Temp> = from.iter().map(|b| temp(b)).collect();
    let to = made(&from, picks, kind, WATCH).unwrap();
    std::fs::read(&to.0).unwrap()
}

/// Every object of a PDF, unpacked and written out, for looking for words.
fn all(b: &[u8]) -> String {
    let doc = lopdf::Document::load_mem(b).unwrap();
    let mut out = String::new();
    for o in doc.objects.values() {
        out += &match o {
            lopdf::Object::Stream(s) => {
                format!(
                    "{:?} {}\n",
                    s.dict,
                    String::from_utf8_lossy(&s.get_plain_content().unwrap_or(s.content.clone()))
                )
            }
            o => format!("{o:?}\n"),
        };
    }
    out
}

/// "One 1 p1" and the like.
fn heads(b: &[u8]) -> Vec<String> {
    (outline::read(Cursor::new(b)).unwrap().iter())
        .map(|h| match h.page {
            Some(p) => format!("{} {} p{p}", h.title, h.level),
            None => format!("{} {} {}", h.title, h.level, h.link.as_deref().unwrap()),
        })
        .collect()
}

/// The page each link of a page goes to, or its address, and each page's words.
fn links(b: &[u8], page: usize) -> Vec<String> {
    let mut f = PdfFile::open(Cursor::new(b)).unwrap();
    let trailer = f.trailer.clone();
    let (_, cat) = catalog(&mut f, &trailer).unwrap();
    let pages: Vec<Ref> = (outline::pages(&mut f, &cat).unwrap().iter())
        .map(|p| p.at)
        .collect();
    let mut places = Places::new(&cat, &pages);
    let Obj::Dict(d) = f.object(pages[page - 1]).unwrap() else {
        panic!()
    };
    let mut out = vec![];
    for a in f.array(&d, "Annots").unwrap() {
        let Obj::Dict(a) = f.resolve(&a).unwrap() else {
            panic!("a note that isn't there")
        };
        if !a.get("Subtype").unwrap().is_name("Link") {
            continue;
        }
        let action = f.dict(&a, "A").unwrap();
        let to = a.get("Dest").or(action.get("D")).cloned();
        out.push(match to {
            Some(to) => places.find(&mut f, &to).unwrap().unwrap().0.to_string(),
            None => "web".into(),
        });
    }
    out
}

fn words(b: &[u8]) -> Vec<String> {
    let doc = pdfium::open_bytes(b).unwrap();
    (0..pdfium::sizes(&doc).len())
        .map(|i| pdfium::text_of(&doc, i).unwrap().text.trim().to_string())
        .collect()
}

/// `key` of the catalog, written out.
fn root(b: &[u8], key: &str) -> String {
    let mut f = PdfFile::open(Cursor::new(b)).unwrap();
    let trailer = f.trailer.clone();
    let (_, cat) = catalog(&mut f, &trailer).unwrap();
    let mut out = vec![];
    f.value(&cat, key).unwrap().write(&mut out);
    String::from_utf8(out).unwrap()
}

#[test]
fn the_same_pages_look_and_read_the_same() {
    let b = sample("");
    let out = done(
        std::slice::from_ref(&b),
        &picks(&[1, 2, 3, 4, 5], 0),
        Kind::Save,
    );
    assert_eq!(heads(&out), heads(&b));
    assert_eq!(links(&out, 1), ["2", "4", "web", "3"]);
    for n in 1..6 {
        assert!(all(&out).contains(&format!("tag{n}")));
    }
    if pdfium::pdfium().is_some() {
        let unlike = crate::preview::pdf::shrink::tests::unlike(&b, &out, 5);
        assert_eq!(unlike, None);
    }
}

#[test]
fn a_page_deleted_is_gone_with_all_that_led_to_it() {
    let b = sample("");
    let out = done(&[b], &picks(&[1, 3, 5], 0), Kind::Save);
    // Part's page went, and so did Deep's.
    assert_eq!(
        heads(&out),
        [
            "One 1 p1",
            "Three 1 p2",
            "Web 1 https://example.com",
            "Five 1 p3"
        ]
    );
    assert_eq!(links(&out, 1), ["web", "2"]);
    let said = all(&out);
    for n in [2, 4] {
        for gone in ["SAYS-", "value", "tag"] {
            assert!(!said.contains(&format!("{gone}{n}")), "{gone}{n}");
        }
    }
    for n in [1, 3, 5] {
        for there in ["SAYS-", "value", "tag"] {
            assert!(said.contains(&format!("{there}{n}")), "{there}{n}");
        }
    }
    assert!(!said.contains("four") && !said.contains("two"));
    // "i", then 1 and 3.
    assert_eq!(
        root(&out, "PageLabels"),
        "<< /Nums [ 0 << /S /r >> 1 << /S /D >> 2 << /S /D /St 3 >> ] >>"
            .replace("[ ", "[")
            .replace(" ]", "]")
    );
}

#[test]
fn a_heading_whose_page_goes_moves_to_what_is_left_of_its_part() {
    let b = sample("");
    let out = done(&[b], &picks(&[2, 4, 5], 0), Kind::Save);
    assert_eq!(
        heads(&out),
        [
            "One 1 p1",
            "Part 2 p1",
            "Three 1 p2",
            "Deep 2 p2",
            "Web 1 https://example.com",
            "Five 1 p3"
        ]
    );
    // It opened on the third page.
    assert_eq!(root(&out, "OpenAction"), "null");
}

#[test]
fn pages_are_moved_and_turned() {
    let b = sample("");
    let mut to = picks(&[5, 3, 1, 2, 4], 0);
    to[0].turn = 3;
    to[1].turn = 1;
    let out = done(&[b], &to, Kind::Save);
    assert_eq!(links(&out, 3), ["4", "5", "web", "2"]);
    assert_eq!(heads(&out)[0], "One 1 p3");
    let doc = lopdf::Document::load_mem(&out).unwrap();
    let turn = |n: u32| {
        let d = doc.get_dictionary(doc.get_pages()[&n]).unwrap();
        d.get(b"Rotate").and_then(|r| r.as_i64()).unwrap_or(0)
    };
    // The last two were turned already.
    assert_eq!([turn(1), turn(2), turn(3), turn(5)], [0, 90, 0, 90]);
    if pdfium::pdfium().is_some() {
        let said = [5, 3, 1, 2, 4].map(|n| format!("SAYS-{n}"));
        assert_eq!(words(&out), said);
    }
}

#[test]
fn pages_extracted_leave_the_rest_behind() {
    let b = sample("");
    let out = done(&[b], &picks(&[4], 0), Kind::Extract);
    assert_eq!(
        heads(&out),
        ["Three 1 p1", "Deep 2 p1", "Web 1 https://example.com"]
    );
    let said = all(&out);
    for n in [1, 2, 3, 5] {
        assert!(!said.contains(&format!("SAYS-{n}")) && !said.contains(&format!("value{n}")));
    }
    assert!(said.contains("SAYS-4") && said.contains("value4"));
}

#[test]
fn pdfs_joined_keep_their_own_links_headings_and_fields() {
    let names = ["a.pdf".to_string(), "b.PDF".to_string()];
    let mut to = picks(&[1, 2, 3, 4, 5], 0);
    to.extend(
        picks(&[1, 2, 3, 4, 5], 0)
            .into_iter()
            .map(|p| Pick { file: 1, ..p }),
    );
    let out = done(&[sample("A"), sample("B")], &to, Kind::Merge(&names));
    assert_eq!(links(&out, 1), ["2", "4", "web", "3"]);
    assert_eq!(links(&out, 6), ["7", "9", "web", "8"]);
    let h = heads(&out);
    assert_eq!(h[..4], ["a 1 p1", "One 2 p1", "Part 3 p2", "Three 2 p3"]);
    assert_eq!(h[7..10], ["b 1 p6", "One 2 p6", "Part 3 p7"]);
    let said = all(&out);
    assert!(said.contains("(f1)") && said.contains("(f1_2)"), "{said}");
    // Each file numbers its own tags.
    assert_eq!(root(&out, "StructTreeRoot"), "null");
    if pdfium::pdfium().is_some() {
        assert_eq!(words(&out)[..2], ["ASAYS-1", "ASAYS-2"]);
        assert_eq!(words(&out)[8..], ["BSAYS-4", "BSAYS-5"]);
    }
}

#[test]
fn layers_hidden_in_one_pdf_stay_hidden_joined() {
    let one = |how: &str| {
        pdf(&[
            format!(
                "<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [4 0 R 5 0 R] /D << {how} \
                 >> >> >>"
            ),
            "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".into(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] >>".into(),
            "<< /Type /OCG /Name (shown) >>".into(),
            "<< /Type /OCG /Name (hidden) >>".into(),
        ])
    };
    let names = ["a.pdf".to_string(), "b.pdf".to_string()];
    let mut to = picks(&[1, 1], 0);
    to[1].file = 1;
    let out = done(
        &[one("/OFF [5 0 R]"), one("/BaseState /OFF /ON [4 0 R]")],
        &to,
        Kind::Merge(&names),
    );
    let doc = lopdf::Document::load_mem(&out).unwrap();
    let all = (doc.catalog().unwrap().get(b"OCProperties"))
        .and_then(|o| o.as_dict())
        .unwrap();
    assert_eq!(all.get(b"OCGs").unwrap().as_array().unwrap().len(), 4);
    let off = all.get(b"D").and_then(|d| d.as_dict()).unwrap();
    let off = off.get(b"OFF").unwrap().as_array().unwrap();
    assert_eq!(off.len(), 2);
    for o in off {
        let d = doc.get_dictionary(o.as_reference().unwrap()).unwrap();
        assert_eq!(d.get(b"Name").unwrap().as_str().unwrap(), b"hidden");
    }
}

#[test]
fn a_pdf_needs_a_page_and_each_page_once() {
    let from = [temp(&sample(""))];
    for bad in [&[][..], &[1, 1], &[6]] {
        assert!(made(&from, &picks(bad, 0), Kind::Save, WATCH).is_err());
    }
}

#[test]
fn new_files_are_named_after_their_pages() {
    let said = |p: &[usize]| numbered(p.iter().copied());
    assert_eq!(said(&[3]), "page 3");
    assert_eq!(said(&[1, 3, 4, 5]), "pages 1, 3-5");
    let odd: Vec<usize> = (0..40).map(|n| n * 2 + 1).collect();
    assert_eq!(said(&odd), "40 pages");
    assert_eq!((stem("a.PDF"), stem("é"), stem(".pdf")), ("a", "é", ".pdf"));
}

#[test]
fn saved_extracted_and_merged_on_a_device() {
    let dir = tempfile::tempdir().unwrap();
    let dev = Device::new(Box::new(crate::local::Local));
    let file = |n: &str| crate::platform::app_path(&dir.path().join(n));
    std::fs::write(dir.path().join("a.pdf"), sample("A")).unwrap();
    std::fs::write(dir.path().join("b.pdf"), sample("B")).unwrap();
    let (a, b) = (file("a.pdf"), file("b.pdf"));

    let got = extract(&dev, &a, &picks(&[2, 3], 0), WATCH).unwrap();
    assert_eq!(got, file("a (pages 2-3).pdf"));
    let got = merge(&dev, &[b, a.clone()], WATCH).unwrap();
    assert_eq!(got, file("b (merged).pdf"));

    let version = open(&dev, &a).unwrap();
    let saved = save(&dev, &a, &picks(&[2, 1], 0), &version, WATCH).unwrap();
    assert_ne!(saved.version, version);
    let now = std::fs::read(dir.path().join("a.pdf")).unwrap();
    assert_eq!(heads(&now)[0], "One 1 p2");
    // Of the version before, it isn't saved again.
    assert!(save(&dev, &a, &picks(&[1], 0), &version, WATCH).is_err());
    assert_eq!(std::fs::read(dir.path().join("a.pdf")).unwrap(), now);

    let small = crate::preview::pdf::shrink::make(&dev, &a, WATCH).unwrap();
    let got = small.made.save_beside(&dev, &a, "smaller").unwrap();
    assert_eq!(got, file("a (smaller).pdf"));
    small.made.replace(&dev, &a).unwrap();
    assert_eq!(
        std::fs::metadata(dir.path().join("a.pdf")).unwrap().len(),
        small.now
    );
}

#[test]
fn pages_are_put_together_where_dropped() {
    let put = |picked: &[usize], to| {
        let mut p = picks(&[1, 2, 3, 4, 5], 0);
        let at = put(&mut p, &picked.iter().copied().collect(), to)?;
        let now: Vec<usize> = p.iter().map(|p| p.page + 1).collect();
        Some((now, at.into_iter().collect::<Vec<_>>()))
    };
    assert_eq!(put(&[0], 5), Some((vec![2, 3, 4, 5, 1], vec![4])));
    assert_eq!(put(&[1, 3], 0), Some((vec![2, 4, 1, 3, 5], vec![0, 1])));
    assert_eq!(put(&[1, 3], 3), Some((vec![1, 3, 2, 4, 5], vec![2, 3])));
    assert_eq!(put(&[2], 2), None);
    assert_eq!(put(&[2], 3), None);
}

/// Real PDFs (FERRY_TEST_PDFS names a folder, only read): with every other page left out and the
/// rest turned round in order, each page left must look as it did; and so must each PDF merged with
/// the one after it.
#[test]
#[ignore]
fn real_pdfs() {
    use rayon::prelude::*;
    let dir = std::env::var_os("FERRY_TEST_PDFS").unwrap();
    let most = std::env::var("FERRY_TEST_PAGES").map_or(20, |n| n.parse().unwrap());
    let mut files: Vec<_> = (std::fs::read_dir(dir).unwrap().flatten())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "pdf"))
        .collect();
    files.sort();
    /// The first page that looks different.
    fn unlike(from: &[&Path], to: &Temp, picks: &[Pick], most: usize) -> Option<String> {
        let open = |p: &Path| pdfium::open_input(pdfium::Input::Reader(Box::new(opened(p)?)));
        let from: Vec<_> = from.iter().map(|p| open(p).unwrap()).collect();
        let to = open(&to.0).unwrap();
        let step = picks.len().div_ceil(most).max(1);
        for (k, p) in picks.iter().enumerate().step_by(step) {
            let from = &from[p.file];
            if pdfium::render(from, p.page, 400, None) != pdfium::render(&to, k, 400, None) {
                return Some(format!("page {} looks different", p.page + 1));
            }
            let words = |d, n| pdfium::text_of(d, n).map(|t| t.text);
            if words(from, p.page) != words(&to, k) {
                return Some(format!("page {} says something else", p.page + 1));
            }
        }
        None
    }
    let count = |p: &Path| shown(p).map(|(s, _)| s.len()).unwrap_or(0);
    let done: Vec<_> = (files.par_iter().enumerate())
        .map(|(i, p)| {
            let name = |p: &Path| p.file_name().unwrap().to_string_lossy().into_owned();
            // `made` reads files it's lent: these aren't its to delete.
            let lent = |p: &Path| temp(&std::fs::read(p).unwrap());
            let start = std::time::Instant::now();
            let picks: Vec<Pick> = (0..count(p))
                .rev()
                .step_by(2)
                .map(|page| Pick {
                    file: 0,
                    page,
                    turn: 0,
                })
                .collect();
            let mut said = vec![];
            let mut bad = 0;
            match made(&[lent(p)], &picks, Kind::Save, WATCH) {
                Ok(to) => {
                    let odd = unlike(&[p], &to, &picks, most);
                    bad += odd.is_some() as usize;
                    let len = std::fs::metadata(&to.0).unwrap().len();
                    said.push(format!("half {len} {}", odd.unwrap_or("same".into())));
                }
                Err(e) => said.push(format!("half: {e}")),
            }
            let next = &files[(i + 1) % files.len()];
            let mut picks = vec![];
            for (file, p) in [p, next].into_iter().enumerate() {
                picks.extend((0..count(p)).map(|page| Pick {
                    file,
                    page,
                    turn: 0,
                }));
            }
            let names = [name(p), name(next)];
            match made(&[lent(p), lent(next)], &picks, Kind::Merge(&names), WATCH) {
                Ok(to) => {
                    let odd = unlike(&[p, next], &to, &picks, most);
                    bad += odd.is_some() as usize;
                    said.push(format!("merged {}", odd.unwrap_or("same".into())));
                }
                Err(e) => said.push(format!("merged: {e}")),
            }
            println!("{}\t{}\t{:.1?}", name(p), said.join("\t"), start.elapsed());
            bad
        })
        .collect();
    assert_eq!(done.into_iter().sum::<usize>(), 0);
}
