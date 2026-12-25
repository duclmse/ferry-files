use super::*;
use crate::preview::pdf::file::DAMAGED;
use crate::preview::pdf::{self, pdfium};
use lopdf::{Document, Object, Stream, dictionary};
use std::io::Cursor;

static GO: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub(crate) const WATCH: Watch = Watch {
    stop: &GO,
    far: &|_| {},
};

fn shrunk(b: &[u8]) -> Result<(Vec<u8>, Shrunk), String> {
    let mut out = vec![];
    let s = smaller(Cursor::new(b), &mut out, WATCH)?;
    Ok((out, s))
}

/// Two pages that say the same, each with its own copy of one font, one picture and one text; an
/// object nothing uses, and a picture written as text.
fn sample() -> Document {
    let mut doc = Document::with_version("1.4");
    let pages = doc.new_object_id();
    let mut kids: Vec<Object> = vec![];
    for _ in 0..2 {
        let widths: Vec<Object> = (0..224).map(|_| 600.into()).collect();
        let widths = doc.add_object(widths);
        let font = doc.add_object(dictionary! {
            "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Courier",
            "FirstChar" => 32, "LastChar" => 255, "Widths" => widths,
        });
        let picture = doc.add_object(Stream::new(
            dictionary! {
                "Type" => "XObject", "Subtype" => "Image", "Width" => 60, "Height" => 60,
                "ColorSpace" => "DeviceGray", "BitsPerComponent" => 8,
                "Filter" => "ASCIIHexDecode",
            },
            (0..3600)
                .flat_map(|i| format!("{:02x}", i % 251).into_bytes())
                .chain(*b">")
                .collect(),
        ));
        let text = "BT /F 20 Tf 20 100 Td (Words) Tj ET q 90 0 0 90 50 5 cm /P Do Q ".repeat(9);
        let text = doc.add_object(Stream::new(dictionary! {}, text.into_bytes()));
        kids.push(
            doc.add_object(dictionary! {
                "Type" => "Page", "Parent" => pages, "Contents" => text,
                "Resources" => dictionary! {
                    "Font" => dictionary! { "F" => font }, "XObject" => dictionary! { "P" => picture },
                },
            })
            .into(),
        );
    }
    doc.add_object(Object::string_literal("not used ".repeat(500)));
    doc.objects.insert(
        pages,
        dictionary! {
            "Type" => "Pages", "Count" => 2, "Kids" => kids,
            "MediaBox" => vec![0.into(), 0.into(), 200.into(), 200.into()],
        }
        .into(),
    );
    let root = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
    doc.trailer.set("Root", root);
    doc
}

fn bytes(mut doc: Document) -> Vec<u8> {
    let mut b = vec![];
    doc.save_to(&mut b).unwrap();
    b
}

#[test]
fn what_is_unused_or_there_twice_goes_and_the_pages_stay() {
    let b = bytes(sample());
    let (out, s) = shrunk(&b).unwrap();
    // The widths, the font, the picture and the text.
    assert_eq!(s.merged, 4);
    assert!(out.len() * 5 < b.len(), "{} of {}", out.len(), b.len());
    let doc = Document::load_mem(&out).unwrap();
    assert_eq!(doc.get_pages().len(), 2);
    // Two pages that say the same are still two.
    assert_ne!(doc.get_pages()[&1], doc.get_pages()[&2]);
    if pdfium::pdfium().is_some() {
        assert_eq!(unlike(&b, &out, usize::MAX), None);
    }
    // Done again, there's no more to save.
    let (again, s) = shrunk(&out).unwrap();
    assert_eq!((again.len(), s.merged), (out.len(), 0));
}

#[test]
fn pdf_a_1_keeps_to_what_it_may_use() {
    let mut doc = sample();
    let xmp = b"<x><pdfaid:part>1</pdfaid:part></x>".to_vec();
    let m = doc.add_object(Stream::new(
        dictionary! { "Type" => "Metadata", "Subtype" => "XML" },
        xmp.clone(),
    ));
    let root = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
    doc.get_object_mut(root)
        .unwrap()
        .as_dict_mut()
        .unwrap()
        .set("Metadata", m);
    let mut b = bytes(doc);
    // lopdf raises it, for an index it may write.
    b[..8].copy_from_slice(b"%PDF-1.4");
    let (out, _) = shrunk(&b).unwrap();
    assert!(out.starts_with(b"%PDF-1.4"));
    let has = |w: &[u8]| out.windows(w.len()).any(|o| o == w);
    assert!(has(&xmp) && has(b"\nxref\n") && !has(b"ObjStm"));
    assert_eq!(Document::load_mem(&out).unwrap().get_pages().len(), 2);
}

#[test]
fn a_stream_whose_length_is_wrong_is_refused() {
    let b = bytes(sample());
    let at = b.windows(9).position(|w| w == b"\nendstrea").unwrap();
    let mut bad = b.clone();
    // As long, but the stream ends sooner than it says.
    bad[at..at + 10].copy_from_slice(b"\nXXXXXXXXX");
    assert_eq!(shrunk(&bad), Err(DAMAGED.into()));
}

#[test]
fn bytes_written_as_text_are_read() {
    assert_eq!(ascii85(b"87cUR D]i,\"Ebo80~>").unwrap(), b"Hello World!");
    assert_eq!(ascii85(b"z87cU~>").unwrap(), b"\0\0\0\0Hel");
    assert_eq!(hex(b"48 65 6C7>").unwrap(), b"Help");
    for bad in [&b"87c{R~>"[..], b"uuuuu~>", b"8~>"] {
        assert_eq!(ascii85(bad), None);
    }
    assert_eq!(hex(b"4x>"), None);
}

/// What differs in two PDFs, on up to `most` pages drawn from all over them.
pub(crate) fn unlike(a: &[u8], b: &[u8], most: usize) -> Option<String> {
    let (a, b) = match (pdfium::open_bytes(a), pdfium::open_bytes(b)) {
        (Ok(a), Ok(b)) => (a, b),
        (_, Err(e)) => return Some(format!("doesn't open: {e}")),
        (Err(e), _) => return Some(format!("the original doesn't open: {e}")),
    };
    let sizes = pdfium::sizes(&a);
    if sizes != pdfium::sizes(&b) {
        return Some("other pages".into());
    }
    if pdf::bookmarks(&a) != pdf::bookmarks(&b) {
        return Some("other contents".into());
    }
    let n = sizes.len();
    for k in 0..n.min(most) {
        let k = k * n / n.min(most);
        if pdfium::render(&a, k, 500, None) != pdfium::render(&b, k, 500, None) {
            return Some(format!("page {} looks different", k + 1));
        }
        let words = |d| pdfium::text_of(d, k).map(|t| t.text);
        if words(&a) != words(&b) {
            return Some(format!("page {} says something else", k + 1));
        }
    }
    None
}

/// Real PDFs (FERRY_TEST_PDFS names a folder, only read): each must look the same made smaller.
/// Prints what each saves. FERRY_TEST_PAGES is how many pages of each are drawn (20).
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
    let done: Vec<_> = (files.par_iter())
        .map(|p| {
            let to = tempfile::NamedTempFile::new().unwrap();
            let start = std::time::Instant::now();
            let s = shrink(p, to.path(), WATCH);
            let took = start.elapsed().as_secs_f32();
            let odd = s.as_ref().ok().and_then(|_| {
                unlike(
                    &std::fs::read(p).unwrap(),
                    &std::fs::read(to.path()).unwrap(),
                    most,
                )
            });
            (
                p.file_stem().unwrap().to_string_lossy().into_owned(),
                s,
                took,
                odd,
            )
        })
        .collect();
    let (mut before, mut after, mut odd) = (0, 0, 0);
    for (name, s, took, bad) in done {
        match s {
            Ok(s) => {
                before += s.before;
                // One that isn't smaller is left as it is.
                after += s.after.min(s.before);
                let pct = 100.0 - s.after as f64 * 100.0 / s.before as f64;
                println!(
                    "{name}\t{}\t{}\t{pct:.1}%\tstreams {}\tmerged {}\t{took:.1}s\t{}",
                    s.before,
                    s.after,
                    s.packed,
                    s.merged,
                    bad.as_deref().unwrap_or("same")
                );
                odd += bad.is_some() as usize;
            }
            Err(e) => println!("{name}\trefused: {e}"),
        }
    }
    println!("all\t{before}\t{after}");
    assert_eq!(odd, 0);
}
