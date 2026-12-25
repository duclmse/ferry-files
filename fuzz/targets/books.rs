//! Books. The first byte picks: XML and a chapter's HTML as they are, an EPUB, or an EPUB's text
//! files alone (a zero byte between them), which a ZIP's checksums would keep from being changed.
#![no_main]
use ferry_logic::books::{epub::Book, rich, xml};

fn chapters(book: &Book) {
    for c in book.chapters().into_iter().flatten().take(8) {
        if let Ok(text) = book.text(&c.path) {
            rich::parse(&text);
        }
    }
}

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let Some((&which, data)) = data.split_first() else {
        return;
    };
    match which % 3 {
        0 => {
            let Ok(s) = std::str::from_utf8(data) else {
                return;
            };
            let _ = xml::check(s);
            if let Ok(toks) = xml::tokenize(s) {
                xml::inner_text(s, &toks);
            }
            xml::unescape(s);
            assert_eq!(xml::unescape(&xml::escape_text(s)), s);
            rich::parse(s);
        }
        1 => {
            let Ok(book) = Book::open(data, String::new(), String::new()) else {
                return;
            };
            chapters(&book);
            if let Ok(b) = book.to_bytes() {
                let again = Book::open(&b, String::new(), String::new());
                assert!(again.is_ok(), "the EPUB written opens");
            }
        }
        _ => {
            let mut parts = data.split(|b| *b == 0);
            let mut get = |path: &str| {
                match path {
                "META-INF/container.xml" => Ok(
                    br#"<container><rootfiles><rootfile full-path="b/c.opf"/></rootfiles></container>"#
                        .to_vec(),
                ),
                _ => parts.next().map(<[u8]>::to_vec).ok_or("Missing.".into()),
            }
            };
            if let Ok(book) = Book::with_chapters(&mut get) {
                chapters(&book);
            }
        }
    }
});
