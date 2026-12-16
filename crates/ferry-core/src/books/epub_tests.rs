//! The EPUB test that needs ferry-core: reading a book from an archive a piece at a time.

use ferry_logic::books::epub::sample::sample_bytes;
use ferry_logic::books::epub::{Book, Query};

#[test]
fn lists_chapters_from_a_few_files() {
    let bytes = sample_bytes();
    let mut asked = vec![];
    let mut read = |at: u64, len: u64| {
        Ok(bytes
            .iter()
            .skip(at as usize)
            .take(len as usize)
            .copied()
            .collect())
    };
    let b = crate::preview::archive::unpack_each(bytes.len() as u64, &mut read, 1 << 20, |get| {
        Book::contents_only(&mut |name: &str| {
            asked.push(name.to_string());
            get(name)
        })
    })
    .unwrap()
    .unwrap();
    assert_eq!(
        asked,
        [
            "META-INF/container.xml",
            "OEBPS/content.opf",
            "OEBPS/nav.xhtml"
        ]
    );
    // Searching while reading reads the chapters' text as well, and no pictures.
    let mut asked = vec![];
    let mut read = |at: u64, len: u64| {
        Ok(bytes
            .iter()
            .skip(at as usize)
            .take(len as usize)
            .copied()
            .collect())
    };
    let found =
        crate::preview::archive::unpack_each(bytes.len() as u64, &mut read, 1 << 20, |get| {
            Book::with_chapters(&mut |name: &str| {
                asked.push(name.to_string());
                get(name)
            })
        })
        .unwrap()
        .unwrap()
        .find(&Query {
            find: "cat".into(),
            replace: String::new(),
            match_case: false,
            whole_word: true,
            regex: false,
            preserve_case: false,
        })
        .unwrap();
    assert_eq!(found.total, 2);
    assert!(!asked.iter().any(|n| n.ends_with(".png")), "{asked:?}");
    assert_eq!(b.meta().unwrap().title, "Old & Tired");
    let ch = b.chapters().unwrap();
    assert_eq!(
        (ch[0].path.as_str(), ch[0].label.as_str()),
        ("OEBPS/text/ch 1.xhtml", "Chapter One")
    );
}
