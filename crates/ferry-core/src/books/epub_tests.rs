//! The EPUB tests that need ferry-core: shrinking pictures and changing books in bulk
//! (`books::batch`), and reading a book from an archive a piece at a time.

use ferry_logic::books::epub::sample::sample_bytes;
use ferry_logic::books::epub::{Book, Query};

#[test]
fn shrinks_and_changes_books() {
    let mut b = Book::open(&sample_bytes(), "/sdcard/b.epub".into(), "v1".into()).unwrap();
    // A large photo, to be scaled down.
    let img = image::RgbImage::from_fn(2400, 1200, |x, y| {
        image::Rgb([(x % 256) as u8, (y % 256) as u8, 90])
    });
    let mut jpg = vec![];
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpg, 98)
        .encode_image(&img)
        .unwrap();
    b.put_file("OEBPS/images/photo.jpg", jpg);
    let bytes = b.to_bytes().unwrap();
    assert!(crate::books::batch::check(&bytes, "b.epub")
        .iter()
        .all(|i| !i.text.contains("mimetype")));
    let (small, s) = crate::books::batch::shrink(&bytes, "b.epub", 1200, 75).unwrap();
    assert_eq!(s.images, 1);
    assert!(s.after < s.before / 2, "{s:?}");
    let sb = Book::open(&small, "x".into(), "".into()).unwrap();
    let photo = image::load_from_memory(sb.file("OEBPS/images/photo.jpg").unwrap()).unwrap();
    assert_eq!((photo.width(), photo.height()), (1200, 600));
    assert_eq!(
        sb.file("OEBPS/images/pic.png").unwrap(),
        b"PNG",
        "not an image: left alone"
    );
    // Changing info in bulk: only the given fields.
    let c = crate::books::batch::Change {
        language: Some("fr".into()),
        add_subjects: vec!["Poetry".into()],
        ..Default::default()
    };
    let changed = crate::books::batch::change(&small, "x", &c)
        .unwrap()
        .unwrap();
    let m = Book::open(&changed, "x".into(), "".into())
        .unwrap()
        .meta()
        .unwrap();
    assert_eq!(
        (m.language.as_str(), m.subjects.as_slice(), m.creators.len()),
        ("fr", &["Poetry".to_string()][..], 2)
    );
    assert!(
        crate::books::batch::change(&changed, "x", &c)
            .unwrap()
            .is_none(),
        "nothing left to change"
    );
    assert_eq!(
        crate::books::batch::smaller_name("A.b.epub"),
        "A.b (smaller).epub"
    );
}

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
