use super::*;

use super::sample::{NAV, sample_bytes};

fn sample() -> Book {
    Book::open(&sample_bytes(), "/sdcard/b.epub".into(), "v1".into()).unwrap()
}

#[test]
fn checks_books() {
    let b = sample();
    let issues = b.check();
    let texts: Vec<&str> = issues.iter().map(|i| i.text.as_str()).collect();
    assert!(
        texts
            .iter()
            .any(|t| t.contains("style.css") && t.contains("isn't in the book")),
        "{texts:?}"
    );
    assert!(texts.contains(&"No cover image is marked."));
    assert!(!texts.iter().any(|t| t.contains("no title")));
}

#[test]
fn reads_book() {
    let b = sample();
    let m = b.meta().unwrap();
    assert_eq!(m.title, "Old & Tired");
    assert_eq!(m.creators, ["Ann", "Bob"]);
    assert_eq!(m.identifier, "urn:uuid:1234");
    let ch = b.chapters().unwrap();
    assert_eq!(ch.len(), 2);
    assert_eq!(
        (ch[0].path.as_str(), ch[0].label.as_str()),
        ("OEBPS/text/ch 1.xhtml", "Chapter One")
    );
    assert_eq!(ch[1].label, "Two");
    assert_eq!(b.stats().unwrap().images, 1);
    assert_eq!(b.cover_path(), None);
    assert_eq!(
        resolve("OEBPS/text/a.xhtml", "../images/x.png#f").as_deref(),
        Some("OEBPS/images/x.png")
    );
    assert_eq!(resolve("a.xhtml", "https://x.org/"), None);
    assert_eq!(
        relative("OEBPS/content.opf", "OEBPS/images/c.png"),
        "images/c.png"
    );
    assert_eq!(
        relative("OEBPS/text/a.xhtml", "OEBPS/images/c.png"),
        "../images/c.png"
    );
}

#[test]
fn edits_meta() {
    let mut b = sample();
    let mut m = b.meta().unwrap();
    m.title = "New <Title>".into();
    m.creators = vec!["Ann".into()];
    m.subjects = vec!["Fiction".into(), "Cats".into()];
    m.publisher = "Pub".into();
    b.set_meta(&m).unwrap();
    assert!(b.dirty);
    let opf = b.text("OEBPS/content.opf").unwrap();
    assert!(
        opf.contains("<dc:title>New &lt;Title&gt;</dc:title>"),
        "{opf}"
    );
    assert!(
        !opf.contains("Bob") && !opf.contains("#c2"),
        "creator and its refines removed: {opf}"
    );
    assert!(opf.contains(r##"<meta refines="#c1" property="role">aut</meta>"##));
    assert!(
        opf.contains("<dc:subject>Fiction</dc:subject>\n    <dc:subject>Cats</dc:subject>"),
        "{opf}"
    );
    assert_eq!(
        b.meta().unwrap(),
        Meta {
            creators: vec!["Ann".into()],
            ..m.clone()
        }
    );
    // Untouched lines keep their exact text.
    assert!(opf.contains(
        r#"<item id="c1" href="text/ch%201.xhtml" media-type="application/xhtml+xml"/>"#
    ));
    assert!(
        b.set_meta(&Meta {
            title: " ".into(),
            ..m
        })
        .is_err()
    );
    b.touch_modified();
    assert!(!b.text("OEBPS/content.opf").unwrap().contains("2020-01-01"));
}

#[test]
fn an_empty_search_needs_no_readable_package() {
    // The package is gone, so the chapters can't be listed.
    let mut b = sample();
    b.files.retain(|(n, _)| n != "OEBPS/content.opf");
    b.opf.clear();
    let q = |find: &str, regex| Query {
        find: find.into(),
        replace: String::new(),
        match_case: false,
        whole_word: false,
        regex,
        preserve_case: false,
    };
    let f = b.find(&q("  ", false)).unwrap();
    assert_eq!(f.total, 0);
    assert!(
        b.find(&q("(", true)).is_err(),
        "a bad pattern is still told"
    );
    assert!(b.find(&q("cat", false)).is_err());
}

#[test]
fn finds_and_replaces_text_only() {
    let mut b = sample();
    let q = Query {
        find: "cat".into(),
        replace: "dog".into(),
        match_case: false,
        whole_word: true,
        regex: false,
        preserve_case: false,
    };
    let f = b.find(&q).unwrap();
    assert_eq!(f.total, 2, "{f:?}"); // not "Concatenate", not inside <style>
    assert_eq!(f.hits[0].snippets[0].before, "The ");
    assert_eq!(b.replace_all(&q).unwrap(), 2);
    let ch1 = b.text("OEBPS/text/ch 1.xhtml").unwrap();
    assert!(
        ch1.contains("<p>The dog &amp; the hat.<a id=\"p1\"/></p>"),
        "{ch1}"
    );
    assert!(ch1.contains("p{color:cat}"));
    assert!(
        b.text("OEBPS/text/ch2.xhtml")
            .unwrap()
            .contains("Concatenate the dog.")
    );
    let q = Query {
        find: "THE".into(),
        replace: String::new(),
        match_case: true,
        whole_word: false,
        regex: false,
        preserve_case: false,
    };
    assert_eq!(b.find(&q).unwrap().total, 0);
    // A regular expression, its groups in the replacement.
    let q = Query {
        find: r"(\w+) &".into(),
        replace: "$1 and".into(),
        match_case: false,
        whole_word: false,
        regex: true,
        preserve_case: false,
    };
    assert_eq!(b.find(&q).unwrap().total, 1);
    assert_eq!(b.replace_all(&q).unwrap(), 1);
    assert!(
        b.text("OEBPS/text/ch 1.xhtml")
            .unwrap()
            .contains("<p>The dog and the hat.")
    );
    // One at a time, going on after each replacement (so "dog" → "dogs" isn't replaced again).
    let q = Query {
        find: "dog".into(),
        replace: "dogs".into(),
        match_case: false,
        whole_word: false,
        regex: false,
        preserve_case: false,
    };
    let c2 = "OEBPS/text/ch2.xhtml";
    let at = b.replace_one(&q, c2, 0).unwrap().unwrap();
    assert!(b.text(c2).unwrap().contains("Concatenate the dogs."));
    assert_eq!(b.replace_one(&q, c2, at).unwrap(), None);
    // Preserve case: each match's case goes to its replacement.
    let c1 = "OEBPS/text/ch 1.xhtml";
    b.set_source(c1, "<html xmlns=\"http://www.w3.org/1999/xhtml\"><head><title>t</title></head><body><p>Cat cat CAT</p></body></html>").unwrap();
    // One match alone, by its number in the chapter: the others stay.
    let one = Query {
        find: "cat".into(),
        replace: "dog".into(),
        match_case: false,
        whole_word: true,
        regex: false,
        preserve_case: false,
    };
    assert!(b.replace_nth(&one, c1, 1).unwrap());
    assert!(b.text(c1).unwrap().contains("<p>Cat dog CAT</p>"));
    assert!(!b.replace_nth(&one, c1, 5).unwrap());
    b.set_source(c1, "<html xmlns=\"http://www.w3.org/1999/xhtml\"><head><title>t</title></head><body><p>Cat cat CAT</p></body></html>").unwrap();
    let q = Query {
        find: "cat".into(),
        replace: "dog".into(),
        match_case: false,
        whole_word: true,
        regex: false,
        preserve_case: true,
    };
    assert_eq!(b.replace_all(&q).unwrap(), 3);
    assert!(
        b.text(c1).unwrap().contains("<p>Dog dog DOG</p>"),
        "{}",
        b.text(c1).unwrap()
    );
    let bad = Query {
        find: "(".into(),
        replace: String::new(),
        match_case: false,
        whole_word: false,
        regex: true,
        preserve_case: false,
    };
    assert!(b.find(&bad).unwrap_err().contains("regular expression"));
}

#[test]
fn finds_across_formatting_and_keeps_entities() {
    let mut b = sample();
    let c2 = "OEBPS/text/ch2.xhtml";
    let src = "<html xmlns=\"http://www.w3.org/1999/xhtml\"><head><title>2</title></head><body>\
        <p>Caf&eacute; <b>au</b>\n   <i>lait</i> &custom; &#8212; caf&eacute;</p><p>au</p><p>lait</p></body></html>";
    b.set_source(c2, src).unwrap();
    let q = |find: &str, replace: &str| Query {
        find: find.into(),
        replace: replace.into(),
        match_case: false,
        whole_word: true,
        regex: false,
        preserve_case: false,
    };
    // Across <b> and <i>, a line break as a space, an entity as its letter; not from one
    // paragraph into the next.
    let f = b.find(&q("café au lait", "")).unwrap();
    assert_eq!(f.total, 1, "{f:?}");
    assert_eq!(f.hits[0].snippets[0].after, " &custom; — café");
    assert_eq!(b.find(&q("au lait", "")).unwrap().total, 1);
    assert_eq!(b.replace_all(&q("café au lait", "tea")).unwrap(), 1);
    let t = b.text(c2).unwrap();
    // The match is replaced in its first text and taken out of the rest; the entities after it
    // keep their bytes.
    assert!(
        t.contains("<p>tea<b></b><i></i> &custom; &#8212; caf&eacute;</p>"),
        "{t}"
    );
    // Inside an entity the book defines itself, nothing is matched.
    assert_eq!(b.find(&q("custom", "")).unwrap().total, 0);
    assert_eq!(b.replace_all(&q("café", "x < y")).unwrap(), 1);
    assert!(b.text(c2).unwrap().contains("&#8212; x &lt; y</p>"));
}

#[test]
fn body_and_source() {
    let mut b = sample();
    let path = "OEBPS/text/ch 1.xhtml";
    assert!(b.body_inner(path).unwrap().starts_with("<p>The cat"));
    assert!(b.set_source(path, "<html><body>").is_err());
}

#[test]
fn covers_and_round_trip() {
    let mut b = sample();
    b.set_cover(b"JPG".to_vec(), "jpg").unwrap();
    assert_eq!(b.cover_path().as_deref(), Some("OEBPS/images/cover.jpg"));
    let opf = b.text("OEBPS/content.opf").unwrap();
    assert!(opf.contains(r#"<item id="cover-image" href="images/cover.jpg" media-type="image/jpeg" properties="cover-image"/>"#), "{opf}");
    assert!(opf.contains(r#"<meta name="cover" content="cover-image"/>"#));
    let c2 = "OEBPS/text/ch2.xhtml";
    let page = r#"<html xmlns="http://www.w3.org/1999/xhtml"><head><title>2</title><style>p{background:url( "../images/cover.jpg" )}</style></head><body><img src="../images/cover.jpg" alt=""/><p style="background:url(../images/cover.jpg#x)">x</p><a href="../images/pic.png">p</a></body></html>"#;
    b.set_source(c2, page).unwrap();
    // A new type renames the file to match, and what names it.
    b.set_cover(b"PNG2".to_vec(), "png").unwrap();
    assert_eq!(b.cover_path().as_deref(), Some("OEBPS/images/cover.png"));
    assert_eq!(b.media_type("OEBPS/images/cover.png"), "image/png");
    assert_eq!(b.file("OEBPS/images/cover.png"), Some(&b"PNG2"[..]));
    assert!(b.file("OEBPS/images/cover.jpg").is_none());
    assert!(b
        .text("OEBPS/content.opf")
        .unwrap()
        .contains(r#"<item id="cover-image" href="images/cover.png" media-type="image/png" properties="cover-image"/>"#));
    assert_eq!(b.text(c2).unwrap(), page.replace("cover.jpg", "cover.png"));
    let bytes = b.to_bytes().unwrap();
    assert_eq!(&bytes[30..38], b"mimetype");
    let again = Book::open(&bytes, String::new(), String::new()).unwrap();
    assert_eq!(again.meta().unwrap(), b.meta().unwrap());
    assert_eq!(again.file("OEBPS/images/cover.png"), Some(&b"PNG2"[..]));
    assert_eq!(again.chapters().unwrap().len(), 2);
}

#[test]
fn a_cover_is_removed_with_its_picture_unless_a_page_shows_it() {
    let mut b = sample();
    let before = b.text("OEBPS/content.opf").unwrap();
    assert!(b.remove_cover().unwrap_err().contains("no cover"));
    b.set_cover(b"JPG".to_vec(), "jpg").unwrap();
    assert_eq!(b.remove_cover().unwrap(), None);
    // As it was, to the byte.
    assert_eq!(b.text("OEBPS/content.opf").unwrap(), before);
    assert!(b.file("OEBPS/images/cover.jpg").is_none());
    assert_eq!(b.cover_named(), None);

    // Shown by a page, however it names it: the picture stays, no longer the cover.
    let c2 = "OEBPS/text/ch2.xhtml";
    for how in [
        r#"<img src="../images/cover.jpg" alt=""/>"#,
        r#"<img src="../images/pic.png" srcset="../images/pic.png 1x, ../images/cover.jpg 2x" alt=""/>"#,
        r#"<p style="background:url(../images/cover.jpg)">x</p>"#,
    ] {
        b.set_cover(b"JPG".to_vec(), "jpg").unwrap();
        b.set_source(c2, &format!(r#"<html xmlns="http://www.w3.org/1999/xhtml"><head><title>2</title></head><body>{how}</body></html>"#)).unwrap();
        assert_eq!(b.remove_cover().unwrap().as_deref(), Some(c2), "{how}");
        assert_eq!(b.cover_named(), None);
        assert_eq!(b.file("OEBPS/images/cover.jpg"), Some(&b"JPG"[..]));
        let opf = b.text("OEBPS/content.opf").unwrap();
        assert!(
            opf.contains(
                r#"<item id="cover-image" href="images/cover.jpg" media-type="image/jpeg"/>"#
            ),
            "{opf}"
        );
        assert!(!opf.contains(r#"name="cover""#), "{opf}");
        // Out of the way for the next.
        let clean = opf.replace(
            r#"<item id="cover-image" href="images/cover.jpg" media-type="image/jpeg"/>"#,
            "",
        );
        b.set_file("OEBPS/content.opf", clean.into_bytes());
        b.files.retain(|(n, _)| n != "OEBPS/images/cover.jpg");
    }

    // Other properties of the item stay.
    let opf = before.replacen("</manifest>", r#"<item id="c" href="images/c.svg" media-type="image/svg+xml" properties="svg cover-image"/></manifest>"#, 1);
    b.set_file("OEBPS/content.opf", opf.into_bytes());
    b.set_file("OEBPS/images/c.svg", b"<svg/>".to_vec());
    b.set_source(c2, r#"<html xmlns="http://www.w3.org/1999/xhtml"><head><title>2</title></head><body><object data="../images/c.svg"/></body></html>"#).unwrap();
    assert_eq!(b.remove_cover().unwrap().as_deref(), Some(c2));
    assert!(
        b.text("OEBPS/content.opf")
            .unwrap()
            .contains(r#"properties="svg"/>"#)
    );
}

#[test]
fn moves_parts_between_chapters() {
    let mut b = sample();
    let (c1, c2) = ("OEBPS/text/ch 1.xhtml", "OEBPS/text/ch2.xhtml");
    assert_eq!(b.block_names(c1).unwrap(), ["p", "img", "style"]);
    // The first chapter has nothing before it, the last nothing after.
    assert!(
        b.move_part(c1, false, Cut::Block(1), None)
            .unwrap_err()
            .contains("first chapter")
    );
    assert!(
        b.move_part(c2, true, Cut::Block(0), None)
            .unwrap_err()
            .contains("last chapter")
    );
    // The visual view must see the same elements.
    let wrong = vec!["p".to_string()];
    assert!(
        b.move_part(c1, true, Cut::Block(1), Some(&wrong))
            .unwrap_err()
            .contains("Source")
    );

    // The picture and the style, to the start of chapter two.
    let names = b.block_names(c1).unwrap();
    let m = b.move_part(c1, true, Cut::Block(1), Some(&names)).unwrap();
    assert_eq!((m.to.as_str(), m.blocks, m.links), ("Two", 2, 0));
    assert!(
        b.text(c1)
            .unwrap()
            .contains(r#"<body class="c"><p>The cat &amp; the hat.<a id="p1"/></p></body></html>"#),
        "{}",
        b.text(c1).unwrap()
    );
    let two = b.text(c2).unwrap();
    assert!(two.contains("<body>\n<img src=\"../images/pic.png\" alt=\"\"/><style>p{color:cat}</style><p>Concatenate the cat.</p></body>"), "{two}");
    xml::check(&two).unwrap();

    // Back again, by a place in the source: the cursor in "Concatenate" keeps that paragraph.
    let off = two.find("Concatenate").unwrap();
    let m = b
        .move_part(c2, false, Cut::Offset(off, false), None)
        .unwrap();
    assert_eq!(m.blocks, 2);
    assert!(
        b.text(c2)
            .unwrap()
            .contains("<body>\n<p>Concatenate the cat.</p></body>"),
        "{}",
        b.text(c2).unwrap()
    );
    let one = b.text(c1).unwrap();
    assert!(
        one.contains(r#"hat.<a id="p1"/></p>"#)
            && one.ends_with("<style>p{color:cat}</style></body></html>"),
        "{one}"
    );
    assert!(b.dirty);
}

#[test]
fn moves_keep_links_working() {
    let mut b = sample();
    let (c1, c2, nav) = (
        "OEBPS/text/ch 1.xhtml",
        "OEBPS/text/ch2.xhtml",
        "OEBPS/nav.xhtml",
    );
    let head = r#"<html xmlns="http://www.w3.org/1999/xhtml"><head><title>t</title></head><body>"#;
    b.set_source(
        c1,
        &format!(r##"{head}<p id="a">A <a href="#b">to b</a></p><p id="b">B <a href="#a">to a</a> <a href="ch2.xhtml#c">to c</a></p></body></html>"##),
    )
    .unwrap();
    b.set_source(c2, &format!(r#"{head}<p id="c">C <a href="ch%201.xhtml#b">to b</a> <img src="../images/pic.png"/></p></body></html>"#)).unwrap();
    b.set_source(nav, &NAV.replace("text/ch2.xhtml#s", "text/ch%201.xhtml#b"))
        .unwrap();

    // B goes to the start of chapter two: links to it follow it, its own links still reach A
    // (and those that already work from there keep their bytes).
    let m = b.move_part(c1, true, Cut::Block(1), None).unwrap();
    assert_eq!(m.blocks, 1);
    let (one, two) = (b.text(c1).unwrap(), b.text(c2).unwrap());
    assert!(one.contains(r#"<a href="ch2.xhtml#b">to b</a>"#), "{one}");
    assert!(
        two.contains(
            r##"<p id="b">B <a href="ch%201.xhtml#a">to a</a> <a href="ch2.xhtml#c">to c</a></p>"##
        ),
        "{two}"
    );
    assert!(
        two.contains(r##"C <a href="#b">to b</a> <img src="../images/pic.png"/>"##),
        "{two}"
    );
    assert!(b.text(nav).unwrap().contains(r#"href="text/ch2.xhtml#b""#));
    assert_eq!(m.links, 4);
}

#[test]
fn renames_chapters_in_the_contents() {
    let mut b = sample();
    let ncx = r#"<ncx xmlns="http://www.daisy.org/z3986/2005/ncx/"><navMap><navPoint id="n1"><navLabel><text>Old one</text></navLabel><content src="text/ch%201.xhtml"/></navPoint></navMap></ncx>"#;
    b.set_file("OEBPS/toc.ncx", ncx.as_bytes().to_vec());
    let opf = b
        .text("OEBPS/content.opf")
        .unwrap()
        .replace("</manifest>", "<item id=\"ncx\" href=\"toc.ncx\" media-type=\"application/x-dtbncx+xml\"/>\n  </manifest>");
    b.set_file("OEBPS/content.opf", opf.into_bytes());
    b.rename_chapter("OEBPS/text/ch 1.xhtml", "  Start &  end ")
        .unwrap();
    assert_eq!(b.chapters().unwrap()[0].label, "Start & end");
    let nav = b.text("OEBPS/nav.xhtml").unwrap();
    assert!(nav.contains(r#"<a href="text/ch%201.xhtml">Start &amp; end</a></li><li><a href="text/ch2.xhtml#s">Two</a>"#), "{nav}");
    assert!(
        b.text("OEBPS/toc.ncx")
            .unwrap()
            .contains("<text>Start &amp; end</text>")
    );
    assert!(b.rename_chapter("OEBPS/text/ch2.xhtml", " ").is_err());
}

#[test]
fn adds_and_removes_contents_entries() {
    let mut b = sample();
    let ncx = r#"<ncx xmlns="http://www.daisy.org/z3986/2005/ncx/"><head><meta name="dtb:depth" content="1"/></head><navMap>
  <navPoint id="n1" playOrder="1"><navLabel><text>One</text></navLabel><content src="text/ch%201.xhtml"/></navPoint>
  <navPoint id="n2" playOrder="2"><navLabel><text>Two</text></navLabel><content src="text/ch2.xhtml"/></navPoint>
</navMap></ncx>"#;
    b.set_file("OEBPS/toc.ncx", ncx.as_bytes().to_vec());
    let opf = b
        .text("OEBPS/content.opf")
        .unwrap()
        .replace("</manifest>", "<item id=\"ncx\" href=\"toc.ncx\" media-type=\"application/x-dtbncx+xml\"/>\n  </manifest>");
    b.set_file("OEBPS/content.opf", opf.into_bytes());
    let c1 = "OEBPS/text/ch 1.xhtml";
    b.set_source(
        c1,
        r#"<html xmlns="http://www.w3.org/1999/xhtml"><head><title>t</title></head><body><h1>One</h1><h2>A part of it</h2><p id="p">Text</p></body></html>"#,
    )
    .unwrap();
    let toc = b.toc().unwrap();
    assert_eq!(
        toc.iter()
            .map(|e| (e.label.as_str(), e.depth))
            .collect::<Vec<_>>(),
        [("Chapter One", 1), ("Two", 1)]
    );

    // A subsection at the h2: under chapter one, given an id, its text as its name.
    b.add_toc(c1, Cut::Block(1), None, "", Level::Subsection)
        .unwrap();
    assert!(
        b.text(c1)
            .unwrap()
            .contains(r#"<h2 id="toc-1">A part of it</h2>"#)
    );
    let toc = b.toc().unwrap();
    assert_eq!(
        toc.iter()
            .map(|e| (e.label.as_str(), e.depth, e.fragment.as_deref()))
            .collect::<Vec<_>>(),
        [
            ("Chapter One", 1, None),
            ("A part of it", 2, Some("toc-1")),
            ("Two", 1, Some("s"))
        ]
    );
    let nav = b.text("OEBPS/nav.xhtml").unwrap();
    assert!(
        nav.contains(r#"<a href="text/ch%201.xhtml">Chapter <b>One</b></a>"#),
        "{nav}"
    );
    assert!(
        nav.contains(r#"<a href="text/ch%201.xhtml#toc-1">A part of it</a>"#),
        "{nav}"
    );
    xml::check(&nav).unwrap();
    let ncx = b.text("OEBPS/toc.ncx").unwrap();
    assert!(
        ncx.contains(r#"<navPoint id="navPoint-toc-1" playOrder="2"><navLabel><text>A part of it</text></navLabel><content src="text/ch%201.xhtml#toc-1"/>"#),
        "{ncx}"
    );
    assert!(
        ncx.contains(r#"<navPoint id="n2" playOrder="3">"#) && ncx.contains(r#"content="2""#),
        "{ncx}"
    );
    // The same place twice is refused.
    assert!(
        b.add_toc(c1, Cut::Block(1), None, "Again", Level::Chapter)
            .unwrap_err()
            .contains("already")
    );
    // A paragraph with its own id, as a chapter beside the subsection, named as asked.
    b.add_toc(c1, Cut::Block(2), None, "Text", Level::Chapter)
        .unwrap();
    assert_eq!(b.toc().unwrap()[2].fragment.as_deref(), Some("p"));
    assert_eq!(b.toc().unwrap()[2].depth, 2);

    // Removing the subsection: what's after it keeps its place.
    b.remove_toc(1).unwrap();
    let toc = b.toc().unwrap();
    assert_eq!(
        toc.iter()
            .map(|e| (e.label.as_str(), e.depth))
            .collect::<Vec<_>>(),
        [("Chapter One", 1), ("Text", 2), ("Two", 1)]
    );
    assert!(!b.text("OEBPS/toc.ncx").unwrap().contains("toc-1"));
    xml::check(&b.text("OEBPS/nav.xhtml").unwrap()).unwrap();
    xml::check(&b.text("OEBPS/toc.ncx").unwrap()).unwrap();
}

#[test]
fn an_unlisted_table_of_contents_is_named() {
    assert_eq!(
        meta::unlisted_label("OEBPS/toc.xhtml", ""),
        "Table of contents"
    );
    assert_eq!(
        meta::unlisted_label("OEBPS/nav.xhtml", "nav"),
        "Table of contents"
    );
    assert_eq!(meta::unlisted_label("OEBPS/ch1.xhtml", ""), "ch1.xhtml");
}

/// The sample with an NCX beside the nav, and chapter one in two parts, the second listed.
fn with_ncx_and_a_section() -> Book {
    let mut b = sample();
    let ncx = r#"<ncx xmlns="http://www.daisy.org/z3986/2005/ncx/"><head><meta name="dtb:depth" content="1"/></head><navMap>
  <navPoint id="n1" playOrder="1"><navLabel><text>One</text></navLabel><content src="text/ch%201.xhtml"/></navPoint>
  <navPoint id="n2" playOrder="2"><navLabel><text>Two</text></navLabel><content src="text/ch2.xhtml"/></navPoint>
</navMap></ncx>"#;
    b.set_file("OEBPS/toc.ncx", ncx.as_bytes().to_vec());
    let opf = b
        .text("OEBPS/content.opf")
        .unwrap()
        .replace("</manifest>", "<item id=\"ncx\" href=\"toc.ncx\" media-type=\"application/x-dtbncx+xml\"/>\n  </manifest>");
    b.set_file("OEBPS/content.opf", opf.into_bytes());
    let nav = b
        .text("OEBPS/nav.xhtml")
        .unwrap()
        .replace("text/ch2.xhtml#s", "text/ch2.xhtml");
    b.set_file("OEBPS/nav.xhtml", nav.into_bytes());
    let c1 = "OEBPS/text/ch 1.xhtml";
    b.set_source(
        c1,
        r#"<html xmlns="http://www.w3.org/1999/xhtml"><head><title>t</title></head><body><h1>One</h1><h2 id="a">A part of it</h2></body></html>"#,
    )
    .unwrap();
    b.add_toc(c1, Cut::Block(1), None, "", Level::Subsection)
        .unwrap();
    b
}

fn outline(b: &Book) -> Vec<(String, usize)> {
    b.toc()
        .unwrap()
        .into_iter()
        .map(|e| (e.label, e.depth))
        .collect()
}

fn ncx_outline(b: &Book) -> Vec<(String, usize)> {
    b.ncx_outline()
}

fn pairs(v: &[(&str, usize)]) -> Vec<(String, usize)> {
    v.iter().map(|(l, d)| (l.to_string(), *d)).collect()
}

#[test]
fn contents_entries_move_in_and_out() {
    let mut b = with_ncx_and_a_section();
    assert_eq!(
        outline(&b),
        pairs(&[("Chapter One", 1), ("A part of it", 2), ("Two", 1)])
    );
    // Two goes under chapter one, beside its part.
    b.shift_toc(2, true).unwrap();
    assert_eq!(
        outline(&b),
        pairs(&[("Chapter One", 1), ("A part of it", 2), ("Two", 2)])
    );
    // The chapters list each at its first entry's depth.
    let depths: Vec<usize> = b.chapters().unwrap().iter().map(|c| c.depth).collect();
    assert_eq!(depths, [1, 2]);
    assert_eq!(
        ncx_outline(&b),
        pairs(&[("One", 1), ("A part of it", 2), ("Two", 2)])
    );
    // Under the part, then not again: it's under the entry before it already.
    b.shift_toc(2, true).unwrap();
    assert_eq!(outline(&b)[2].1, 3);
    assert!(b.shift_toc(2, true).unwrap_err().contains("already under"));
    // The first entry can't go in; going out takes what's under it along.
    assert!(b.shift_toc(0, true).unwrap_err().contains("first entry"));
    b.shift_toc(1, false).unwrap();
    assert_eq!(
        outline(&b),
        pairs(&[("Chapter One", 1), ("A part of it", 1), ("Two", 2)])
    );
    assert!(b.shift_toc(0, false).unwrap_err().contains("outer level"));
    let ncx = b.text("OEBPS/toc.ncx").unwrap();
    assert!(ncx.contains(r#"content="2""#), "{ncx}");
    xml::check(&ncx).unwrap();
    xml::check(&b.text("OEBPS/nav.xhtml").unwrap()).unwrap();
}

#[test]
fn contents_entries_are_renamed_in_the_nav_and_the_ncx() {
    let mut b = with_ncx_and_a_section();
    b.rename_toc(1, "  Part & parcel ").unwrap();
    assert_eq!(b.toc().unwrap()[1].label, "Part & parcel");
    let nav = b.text("OEBPS/nav.xhtml").unwrap();
    assert!(
        nav.contains(r#"<a href="text/ch%201.xhtml#a">Part &amp; parcel</a>"#),
        "{nav}"
    );
    assert!(nav.contains(r#"<a href="text/ch%201.xhtml">Chapter <b>One</b></a>"#));
    assert!(
        b.text("OEBPS/toc.ncx")
            .unwrap()
            .contains("<text>Part &amp; parcel</text>")
    );
    assert!(b.rename_toc(1, " ").is_err());
    assert!(b.rename_toc(9, "x").is_err());
}

#[test]
fn chapters_move_with_their_contents_entries() {
    let mut b = with_ncx_and_a_section();
    let c1 = "OEBPS/text/ch 1.xhtml";
    b.move_chapter(c1, true).unwrap();
    assert_eq!(
        b.chapters()
            .unwrap()
            .iter()
            .map(|c| c.path.as_str())
            .collect::<Vec<_>>(),
        ["OEBPS/text/ch2.xhtml", c1]
    );
    let opf = b.text("OEBPS/content.opf").unwrap();
    assert!(
        opf.contains("<itemref idref=\"c2\"/>\n<itemref idref=\"c1\"/>"),
        "{opf}"
    );
    assert_eq!(
        outline(&b),
        pairs(&[("Two", 1), ("Chapter One", 1), ("A part of it", 2)])
    );
    assert_eq!(
        ncx_outline(&b),
        pairs(&[("Two", 1), ("One", 1), ("A part of it", 2)])
    );
    assert!(
        b.text("OEBPS/toc.ncx")
            .unwrap()
            .contains(r#"<navPoint id="n2" playOrder="1">"#)
    );
    assert!(
        b.move_chapter(c1, true)
            .unwrap_err()
            .contains("last chapter")
    );
    b.move_chapter(c1, false).unwrap();
    assert_eq!(
        outline(&b),
        pairs(&[("Chapter One", 1), ("A part of it", 2), ("Two", 1)])
    );
    assert!(
        b.move_chapter(c1, false)
            .unwrap_err()
            .contains("first chapter")
    );
}

#[test]
fn chapters_are_removed_with_their_contents_entries() {
    let mut b = with_ncx_and_a_section();
    let c1 = "OEBPS/text/ch 1.xhtml";
    b.remove_chapter(c1).unwrap();
    assert_eq!(
        b.chapters()
            .unwrap()
            .iter()
            .map(|c| c.path.as_str())
            .collect::<Vec<_>>(),
        ["OEBPS/text/ch2.xhtml"]
    );
    assert!(b.file(c1).is_none());
    let opf = b.text("OEBPS/content.opf").unwrap();
    assert!(
        !opf.contains("idref=\"c1\"") && !opf.contains("ch%201.xhtml"),
        "{opf}"
    );
    assert!(!opf.contains("\n\n"), "no empty lines left: {opf}");
    assert_eq!(outline(&b), pairs(&[("Two", 1)]));
    assert_eq!(ncx_outline(&b), pairs(&[("Two", 1)]));
    xml::check(&b.text("OEBPS/toc.ncx").unwrap()).unwrap();
    xml::check(&b.text("OEBPS/nav.xhtml").unwrap()).unwrap();
    assert!(
        b.remove_chapter("OEBPS/text/ch2.xhtml")
            .unwrap_err()
            .contains("only chapter")
    );
}

#[test]
fn renames_a_heading_that_reads_as_the_entry() {
    let mut b = sample();
    let ch = r#"<html xmlns="http://www.w3.org/1999/xhtml"><body>
<p>Old  one</p>
<h2 class="t"><a id="top"></a>Old
  one <span>  </span></h2>
<h1>Old one</h1>
</body></html>"#;
    b.set_file("OEBPS/text/ch2.xhtml", ch.as_bytes().to_vec());
    assert!(
        !b.rename_heading("OEBPS/text/ch2.xhtml", "Other", "New")
            .unwrap()
    );
    assert!(
        b.rename_heading("OEBPS/text/ch2.xhtml", " Old one", "Fish & chips")
            .unwrap()
    );
    let t = b.text("OEBPS/text/ch2.xhtml").unwrap();
    assert!(
        t.contains(r#"<h2 class="t"><a id="top"></a>Fish &amp; chips <span>  </span></h2>"#),
        "{t}"
    );
    assert!(
        t.contains("<p>Old  one</p>") && t.contains("<h1>Old one</h1>"),
        "{t}"
    );
}

#[test]
fn a_renamed_heading_keeps_no_empty_tags() {
    let mut b = sample();
    let ch = r#"<html xmlns="http://www.w3.org/1999/xhtml"><body>
<h1><a id="top"></a>Chapter <b>One</b> <i><span>the</span> start</i><img src="x.png" alt=""/></h1>
<h2>Part <em>Two<!-- note --></em></h2>
</body></html>"#;
    b.set_file("OEBPS/text/ch2.xhtml", ch.as_bytes().to_vec());
    let p = "OEBPS/text/ch2.xhtml";
    assert!(
        b.rename_heading(p, "Chapter One the start", "Chapter 1")
            .unwrap()
    );
    assert!(b.rename_heading(p, "Part Two", "Part 2").unwrap());
    let t = b.text(p).unwrap();
    assert!(
        t.contains(r#"<h1><a id="top"></a>Chapter 1  <img src="x.png" alt=""/></h1>"#),
        "{t}"
    );
    // A comment inside keeps its tag.
    assert!(t.contains("<h2>Part 2 <em><!-- note --></em></h2>"), "{t}");
    xml::check(&t).unwrap();
}

#[test]
fn words_typed_on_the_page_are_spliced_into_their_text() {
    let mut b = sample();
    let c1 = "OEBPS/text/ch 1.xhtml";
    let head = "<html xmlns=\"http://www.w3.org/1999/xhtml\"><head><title>t</title></head><body>";
    b.set_source(
        c1,
        &format!("{head}<p>Same</p>\n<p>\n  A <b>bold</b>   word &amp; more\n</p><p>Same</p></body></html>"),
    )
    .unwrap();
    let body = |b: &Book| {
        let t = b.text(c1).unwrap();
        t[t.find("<body>").unwrap() + 6..t.find("</body>").unwrap()].to_string()
    };
    // Shown as "A bold word & more": a word changed in the bold, the spaces as written kept.
    b.edit_words(c1, "A bold word & more", (0, 1), "A bolder word & more")
        .unwrap();
    assert!(body(&b).contains("<p>\n  A <b>bolder</b>   word &amp; more\n</p>"));
    // Typed after the bold word: in it, as a word processor would.
    b.edit_words(c1, "A bolder word & more", (0, 1), "A bolder! word & more")
        .unwrap();
    assert!(body(&b).contains("<b>bolder!</b>   word"));
    // Across the spaces: they go, and what's typed is escaped.
    b.edit_words(
        c1,
        "A bolder! word & more",
        (0, 1),
        "A bolder! w<o>rd & more",
    )
    .unwrap();
    assert!(
        body(&b).contains("w&lt;o&gt;rd &amp; more\n</p>"),
        "{}",
        body(&b)
    );
    b.edit_words(
        c1,
        "A bolder! w<o>rd & more",
        (0, 1),
        "A bolder!w<o>rd & more",
    )
    .unwrap();
    assert!(body(&b).contains("<b>bolder!</b>w&lt;o&gt;rd"));
    // A space typed at the end stays, and the next word follows it.
    b.edit_words(
        c1,
        "A bolder!w<o>rd & more",
        (0, 1),
        "A bolder!w<o>rd & more ",
    )
    .unwrap();
    b.edit_words(
        c1,
        "A bolder!w<o>rd & more ",
        (0, 1),
        "A bolder!w<o>rd & more x",
    )
    .unwrap();
    assert!(body(&b).contains("&amp; more x\n</p>"), "{}", body(&b));
    // The second of two blocks with the same words.
    b.edit_words(c1, "Same", (1, 2), "Second").unwrap();
    assert!(body(&b).starts_with("<p>Same</p>"));
    assert!(body(&b).ends_with("<p>Second</p>"));
    // Words that aren't there are refused, and nothing changes.
    let was = body(&b);
    assert!(b.edit_words(c1, "Nowhere", (0, 1), "x").is_err());
    assert!(b.edit_words(c1, "Same", (1, 3), "x").is_err());
    assert!(b.edit_words(c1, "Second", (1, 1), "x").is_err());
    assert_eq!(body(&b), was);
}

#[test]
fn matches_are_placed_in_the_xhtml() {
    let src = "<html><body><p>a <b>Cat</b> c&amp;t cat</p><p>x</p></body></html>";
    let q = Query {
        find: "cat".into(),
        replace: String::new(),
        match_case: false,
        whole_word: false,
        regex: false,
        preserve_case: false,
    };
    let at = Book::match_places(&q, src).unwrap();
    let found: Vec<&str> = at.iter().map(|&(a, b)| &src[a..b]).collect();
    assert_eq!(found, ["Cat", "cat"]);
}

#[test]
fn a_bookmark_goes_above_the_entry_for_its_chapter() {
    let mut b = sample();
    let c1 = "OEBPS/text/ch 1.xhtml";
    let before = b.toc().unwrap();
    assert_eq!(before[0].path, c1);
    assert!(b.add_bookmark(c1, "  ").unwrap_err().contains("name"));
    b.add_bookmark(c1, "The Book").unwrap();
    let toc = b.toc().unwrap();
    assert_eq!(toc.len(), before.len() + 1);
    assert_eq!(
        (
            toc[0].label.as_str(),
            toc[0].path.as_str(),
            toc[0].fragment.as_deref()
        ),
        ("The Book", c1, None)
    );
    assert_eq!(toc[0].depth, before[0].depth);
    assert_eq!(toc[1].label, before[0].label);
    xml::check(&b.text("OEBPS/nav.xhtml").unwrap()).unwrap();
    // As the editor lists them: the chapter is named by its bookmark, its old entry under it.
    let rows = contents_rows(&b.chapters().unwrap(), &toc);
    assert_eq!(
        rows[0],
        ContentsRow::Chapter {
            at: 0,
            entry: Some(0)
        }
    );
    assert_eq!(rows[1], ContentsRow::Entry(1));
}

#[test]
fn two_entries_for_one_chapter_are_changed_each_on_its_own() {
    let mut b = sample();
    let c1 = "OEBPS/text/ch 1.xhtml";
    let first = b.toc().unwrap()[0].label.clone();
    // Each new bookmark goes above the chapter's other entries.
    b.add_bookmark(c1, "Part One").unwrap();
    b.add_bookmark(c1, "The Book").unwrap();
    let toc = b.toc().unwrap();
    let names: Vec<&str> = toc[..3].iter().map(|e| e.label.as_str()).collect();
    assert_eq!(names, ["The Book", "Part One", first.as_str()]);
    b.rename_toc(1, "Part 1").unwrap();
    b.rename_toc(2, "Chapter One").unwrap();
    let names: Vec<String> = b.toc().unwrap()[..3]
        .iter()
        .map(|e| e.label.clone())
        .collect();
    assert_eq!(names, ["The Book", "Part 1", "Chapter One"]);
    b.shift_toc(1, true).unwrap();
    let depths: Vec<usize> = b.toc().unwrap()[..3].iter().map(|e| e.depth).collect();
    assert_eq!(depths[1], depths[0] + 1);
    b.remove_toc(1).unwrap();
    let names: Vec<String> = b.toc().unwrap()[..2]
        .iter()
        .map(|e| e.label.clone())
        .collect();
    assert_eq!(names, ["The Book", "Chapter One"]);
    xml::check(&b.text("OEBPS/nav.xhtml").unwrap()).unwrap();
}

#[test]
fn a_change_that_fails_partway_changes_nothing() {
    let mut b = sample();
    let toc = b.toc().unwrap();
    let r = b.all_or_none(|b| {
        b.rename_toc(0, "Renamed")?;
        b.rename_toc(99, "Nowhere")
    });
    assert!(r.is_err());
    assert_eq!(b.toc().unwrap()[0].label, toc[0].label);
    assert!(!b.dirty);
}

#[test]
fn replace_all_leaves_the_matches_taken_out() {
    let mut b = sample();
    let q = Query {
        find: "cat".into(),
        replace: "dog".into(),
        match_case: false,
        whole_word: true,
        regex: false,
        preserve_case: false,
    };
    let f = b.find(&q).unwrap();
    assert_eq!(f.total, 2);
    let (path, snippet) = (f.hits[0].path.clone(), f.hits[0].snippets[0].clone());
    assert_eq!(b.replace_all_but(&q, &[(path.clone(), 0)]).unwrap(), 1);
    let left = b.find(&q).unwrap();
    assert_eq!(left.total, 1);
    assert_eq!(left.hits[0].path, path);
    assert_eq!(left.hits[0].snippets[0].before, snippet.before);
}

#[test]
fn replace_in_a_name_follows_the_options() {
    let q = |find: &str, replace: &str| Query {
        find: find.into(),
        replace: replace.into(),
        match_case: false,
        whole_word: false,
        regex: false,
        preserve_case: false,
    };
    let name = "Chapter 1: The chapter of Chapters";
    assert_eq!(
        replace_in(&q("chapter", "Part"), None, name),
        "Part 1: The Part of Parts"
    );
    let mut w = q("chapter", "Part");
    w.whole_word = true;
    w.match_case = true;
    assert_eq!(
        replace_in(&w, None, name),
        "Chapter 1: The Part of Chapters"
    );
    let mut k = q("chapter", "part");
    k.preserve_case = true;
    assert_eq!(replace_in(&k, None, name), "Part 1: The part of Parts");
    let mut r = q(r"Chapter (\d+)", "$1.");
    r.regex = true;
    let re = Book::regex(&r).unwrap();
    assert_eq!(
        replace_in(&r, re.as_ref(), name),
        "1.: The chapter of Chapters"
    );
    assert_eq!(replace_in(&q("", "x"), None, name), name);
}

#[test]
fn a_replacement_changes_case_with_u_l_and_e() {
    let q = |find: &str, replace: &str| Query {
        find: find.into(),
        replace: replace.into(),
        match_case: true,
        whole_word: false,
        regex: true,
        preserve_case: false,
    };
    let run = |find: &str, replace: &str, text: &str| {
        let q = q(find, replace);
        let re = Book::regex(&q).unwrap();
        replace_in(&q, re.as_ref(), text)
    };
    // A sentence's first letter made a capital, at the start and after a full stop.
    assert_eq!(
        run(
            r"(^|[.!?]\s+)(\p{Ll})",
            r"$1\u$2",
            "she came. then left! and? ok"
        ),
        "She came. Then left! And? Ok"
    );
    assert_eq!(run(r"(\w+) (\w+)", r"\U$1\E $2", "big cat"), "BIG cat");
    assert_eq!(run(r"(\w+)", r"\L\u$1", "hELLO"), "Hello");
    assert_eq!(run(r"(\w+)", r"\l$1", "Word"), "word");
    // `\u` waits for a letter: a quote before the word is left as it is.
    assert_eq!(run(r"(\S+)", r"\u$1", "“yes”"), "“Yes”");
    // Other backslashes and `$` groups are as before.
    assert_eq!(run(r"(a)", r"\n${1}b", "a"), r"\nab");
}

/// The sample without its nav; `version` 2 makes it an EPUB 2. Chapter one has a heading.
fn without_contents(version: &str) -> Book {
    let mut b = sample();
    let opf = b
        .text("OEBPS/content.opf")
        .unwrap()
        .replace("<item id=\"nav\" href=\"nav.xhtml\" media-type=\"application/xhtml+xml\" properties=\"nav\"/>\n", "")
        .replace("version=\"3.0\"", &format!("version=\"{version}\""));
    b.set_file("OEBPS/content.opf", opf.into_bytes());
    b.files.retain(|(n, _)| n != "OEBPS/nav.xhtml");
    b.set_source(
        "OEBPS/text/ch 1.xhtml",
        r#"<html xmlns="http://www.w3.org/1999/xhtml"><head><title>t</title></head><body><h1>Cats &amp; <i>hats</i></h1></body></html>"#,
    )
    .unwrap();
    b
}

fn added(chapters: usize, page: Option<&str>) -> TocAdded {
    TocAdded {
        chapters,
        page: page.map(String::from),
    }
}

/// The contents page's entries, whichever way it's marked.
fn page_outline(b: &Book, file: &str) -> Vec<(String, String)> {
    let text = b.text(file).unwrap();
    let toks = xml::tokenize(&text).unwrap();
    (0..toks.len())
        .filter(|&k| toks[k].kind == Kind::Open && toks[k].local() == "a")
        .map(|k| {
            let end = xml::matching_close(&toks, k).unwrap();
            (
                xml::inner_text(&text, &toks[k + 1..end]),
                toks[k].attr("href").unwrap().to_string(),
            )
        })
        .collect()
}

#[test]
fn a_table_of_contents_is_made_from_the_chapters() {
    const PAGE: &str = "OEBPS/toc.xhtml";
    for version in ["3.0", "2.0"] {
        let mut b = without_contents(version);
        assert!(b.toc().unwrap().is_empty() && b.toc_page().is_none());
        assert_eq!(b.add_chapters_to_toc().unwrap(), added(2, Some(PAGE)));
        // Chapter two has no heading: its <title> names it.
        let made = pairs(&[("Cats & hats", 1), ("2", 1)]);
        // Saved and opened again, it's the book's table of contents.
        let mut b = Book::open(&b.to_bytes().unwrap(), String::new(), String::new()).unwrap();
        assert_eq!(b.toc_page().as_deref(), Some(PAGE));
        assert_eq!(outline(&b), made);
        let page = |b: &Book| page_outline(b, PAGE);
        let want = |names: [&str; 2]| {
            vec![
                (names[0].to_string(), "text/ch%201.xhtml".to_string()),
                (names[1].to_string(), "text/ch2.xhtml".to_string()),
            ]
        };
        assert_eq!(page(&b), want(["Cats & hats", "2"]));
        let two = version == "2.0";
        assert_eq!(b.file("OEBPS/toc.ncx").is_some(), two);
        let opf = b.text("OEBPS/content.opf").unwrap();
        assert_eq!(opf.contains("<spine toc=\"ncx\">"), two, "{opf}");
        assert_eq!(
            opf.contains("<reference type=\"toc\" title=\"Contents\" href=\"toc.xhtml\"/>"),
            two,
            "{opf}"
        );
        assert_eq!(opf.contains("properties=\"nav\""), !two);
        // Shown among the chapters, first, as the book has no cover page.
        let chapters = b.chapters().unwrap();
        assert_eq!(chapters.len(), 3);
        assert_eq!(
            (chapters[0].path.as_str(), chapters[0].label.as_str()),
            (PAGE, "Table of contents")
        );
        assert!(b.check().iter().all(|i| !i.text.contains("toc.")));
        // Nothing more to add.
        assert!(b.add_chapters_to_toc().is_err());
        // What changes the contents changes the page with them.
        b.rename_toc(0, "Cats").unwrap();
        b.rename_chapter("OEBPS/text/ch2.xhtml", "Dogs").unwrap();
        assert_eq!(page(&b), want(["Cats", "Dogs"]));
        b.remove_toc(1).unwrap();
        assert_eq!(page(&b).len(), 1);
        assert_eq!(b.add_chapters_to_toc().unwrap(), added(1, None));
        assert_eq!(page(&b).len(), 2);
    }
}

/// A book with an NCX that lists every chapter, and no page: the page has the same entries.
#[test]
fn a_contents_page_is_made_from_the_ncx() {
    for version in ["3.0", "2.0"] {
        let mut b = with_ncx_and_a_section();
        let want = ncx_outline(&b);
        let ncx = b.text("OEBPS/toc.ncx").unwrap();
        let opf = b.text("OEBPS/content.opf").unwrap();
        let toks = xml::tokenize(&opf).unwrap();
        let nav = toks
            .iter()
            .find(|t| t.attr("properties") == Some("nav"))
            .unwrap();
        let path = resolve("OEBPS/content.opf", nav.attr("href").unwrap()).unwrap();
        let opf = format!("{}{}", &opf[..nav.start], &opf[nav.end..])
            .replace("version=\"3.0\"", &format!("version=\"{version}\""));
        b.set_file("OEBPS/content.opf", opf.into_bytes());
        b.files.retain(|(n, _)| *n != path);
        assert!(b.toc_page().is_none());
        assert_eq!(
            b.add_chapters_to_toc().unwrap(),
            added(0, Some("OEBPS/toc.xhtml"))
        );
        assert_eq!(b.text("OEBPS/toc.ncx").unwrap(), ncx);
        assert_eq!(outline(&b), want);
        let labels: Vec<String> = page_outline(&b, "OEBPS/toc.xhtml")
            .into_iter()
            .map(|e| e.0)
            .collect();
        assert_eq!(labels, want.into_iter().map(|e| e.0).collect::<Vec<_>>());
    }
}

/// An EPUB 2's own contents page isn't rewritten, nor is another made beside it.
#[test]
fn a_contents_page_the_book_came_with_is_left_alone() {
    let mut b = without_contents("2.0");
    let opf = b.text("OEBPS/content.opf").unwrap().replace(
        "</spine>",
        "</spine><guide><reference type=\"toc\" href=\"mine.xhtml\"/></guide>",
    );
    b.set_file("OEBPS/content.opf", opf.into_bytes());
    let mine = "<html xmlns=\"http://www.w3.org/1999/xhtml\"><body><ol><li><a href=\"x\">x</a></li></ol></body></html>";
    b.set_file("OEBPS/mine.xhtml", mine.as_bytes().to_vec());
    assert_eq!(
        b.add_chapters_to_toc().unwrap(),
        added(2, Some("OEBPS/mine.xhtml"))
    );
    assert_eq!(b.text("OEBPS/mine.xhtml").unwrap(), mine);
    assert!(b.file("OEBPS/toc.xhtml").is_none());
    assert_eq!(b.chapters().unwrap()[0].path, "OEBPS/mine.xhtml");
}

/// A page outside the reading order, with every chapter listed: it's put there, after the cover.
#[test]
fn a_contents_page_out_of_sight_goes_after_the_cover() {
    let mut b = sample();
    b.add_chapters_to_toc().unwrap();
    let opf = b.text("OEBPS/content.opf").unwrap();
    let opf = opf
        .replace("<itemref idref=\"nav\"/>\n", "")
        .replace(
            "</manifest>",
            "<item id=\"cv\" href=\"Cover.xhtml\" media-type=\"application/xhtml+xml\"/>\n</manifest>",
        )
        .replace(
            "<itemref idref=\"c1\"/>",
            "<itemref idref=\"cv\"/>\n<itemref idref=\"c1\"/>",
        );
    b.set_file("OEBPS/content.opf", opf.into_bytes());
    let page = "<html xmlns=\"http://www.w3.org/1999/xhtml\"><body/></html>";
    b.set_file("OEBPS/Cover.xhtml", page.as_bytes().to_vec());
    assert_eq!(b.toc_page().as_deref(), Some("OEBPS/nav.xhtml"));
    assert!(
        b.chapters()
            .unwrap()
            .iter()
            .all(|c| c.path != "OEBPS/nav.xhtml")
    );
    let done = b.add_chapters_to_toc().unwrap();
    assert_eq!(done.page.as_deref(), Some("OEBPS/nav.xhtml"));
    let order: Vec<String> = b.chapters().unwrap().into_iter().map(|c| c.path).collect();
    assert_eq!(
        order,
        [
            "OEBPS/Cover.xhtml",
            "OEBPS/nav.xhtml",
            "OEBPS/text/ch 1.xhtml",
            "OEBPS/text/ch2.xhtml"
        ]
    );
    assert!(b.add_chapters_to_toc().is_err());
}

#[test]
fn chapters_missing_from_the_contents_are_added_among_the_others() {
    let mut b = with_ncx_and_a_section();
    let before = (outline(&b), ncx_outline(&b));
    // Chapter two out of both lists, then back: after the section under chapter one, at
    // chapter one's level.
    b.remove_toc(2).unwrap();
    assert_eq!(outline(&b).len(), 2);
    assert_eq!(
        b.add_chapters_to_toc().unwrap(),
        added(1, Some("OEBPS/nav.xhtml"))
    );
    let mut want = before;
    want.0[2].0 = "2".into();
    want.1[2].0 = "2".into();
    assert_eq!((outline(&b), ncx_outline(&b)), want);
    // Chapter one's own entry out: its section still opens it, so it counts as listed.
    b.remove_toc(0).unwrap();
    assert!(b.add_chapters_to_toc().is_err());
}

#[test]
fn a_contents_file_without_a_list_is_left_alone() {
    let mut b = sample();
    let nav = "<html xmlns=\"http://www.w3.org/1999/xhtml\"><body><p>Mine</p></body></html>";
    b.set_file("OEBPS/nav.xhtml", nav.as_bytes().to_vec());
    assert!(b.add_chapters_to_toc().unwrap_err().contains("no list"));
    assert_eq!(b.text("OEBPS/nav.xhtml").unwrap(), nav);
}

#[test]
fn a_chapter_is_added_after_another() {
    let mut b = sample();
    let path = b
        .add_chapter("OEBPS/text/ch 1.xhtml", " Cats &  <hats> ")
        .unwrap();
    assert_eq!(path, "OEBPS/text/chapter-1.xhtml");
    let b2 = Book::open(&b.to_bytes().unwrap(), String::new(), String::new()).unwrap();
    let order: Vec<(String, String)> = b2
        .chapters()
        .unwrap()
        .into_iter()
        .map(|c| (c.path, c.label))
        .collect();
    assert_eq!(order.len(), 3);
    assert_eq!(order[1], (path.clone(), "Cats & <hats>".to_string()));
    assert_eq!(
        outline(&b2),
        pairs(&[("Chapter One", 1), ("Cats & <hats>", 1), ("Two", 1)])
    );
    let text = b2.text(&path).unwrap();
    xml::check(&text).unwrap();
    assert!(text.contains("<h1>Cats &amp; &lt;hats&gt;</h1>"), "{text}");
    assert!(text.contains("href=\"../style.css\""), "{text}");
    // Another, at the end, gets a name of its own.
    assert_eq!(
        b.add_chapter("OEBPS/text/ch2.xhtml", "End").unwrap(),
        "OEBPS/text/chapter-2.xhtml"
    );
    assert_eq!(b.chapters().unwrap()[3].label, "End");
    assert!(b.add_chapter("OEBPS/text/ch2.xhtml", "  ").is_err());
    assert!(b.add_chapter("OEBPS/nope.xhtml", "x").is_err());
    // Without contents, it's a chapter all the same.
    let mut b = without_contents("2.0");
    b.add_chapter("OEBPS/text/ch2.xhtml", "End").unwrap();
    assert_eq!(b.chapters().unwrap().len(), 3);
}

/// Under a part, at the level of the chapters there.
#[test]
fn a_chapter_added_after_a_part_is_the_parts() {
    let mut b = sample();
    b.shift_toc(1, true).unwrap();
    b.add_chapter("OEBPS/text/ch 1.xhtml", "New").unwrap();
    assert_eq!(
        outline(&b),
        pairs(&[("Chapter One", 1), ("New", 2), ("Two", 2)])
    );
}

#[test]
fn a_bookmark_is_set_at_a_paragraph() {
    const CH2: &str = "OEBPS/text/ch2.xhtml";
    let mut b = with_ncx_and_a_section();
    b.set_source(
        CH2,
        "<html xmlns=\"http://www.w3.org/1999/xhtml\"><head><title>2</title></head><body><div><p>One</p><p>Same <b>words</b></p><p>Same words</p></div>Loose</body></html>",
    )
    .unwrap();
    let was = outline(&b).len();
    // The second with the same words, then the first, which goes before it.
    b.add_bookmark_at(CH2, "Same words", (1, 2), "Second")
        .unwrap();
    b.add_bookmark_at(CH2, "Same words", (0, 2), "First")
        .unwrap();
    b.add_bookmark_at(CH2, "Loose", (0, 1), "Last").unwrap();
    let text = b.text(CH2).unwrap();
    assert!(
        text.contains("<p>One</p><p id=\"toc-2\">Same <b>words</b></p><p id=\"toc-1\">Same words</p></div><a id=\"toc-3\"></a>Loose"),
        "{text}"
    );
    let all = outline(&b);
    let depth = all[was - 1].1;
    assert_eq!(
        all[was..],
        pairs(&[
            ("First", depth + 1),
            ("Second", depth + 1),
            ("Last", depth + 1)
        ])
    );
    assert_eq!(ncx_outline(&b)[was..], all[was..]);
    assert_eq!(b.id_offset(CH2, "toc-2"), text.find("<p id=\"toc-2\""));
    // The chapter's first words: its start, with no id.
    b.add_bookmark_at(CH2, "One", (0, 1), "Start").unwrap();
    let start = b.toc().unwrap().into_iter().find(|e| e.label == "Start");
    assert_eq!(start.unwrap().fragment, None);
    assert!(b.add_bookmark_at(CH2, "Nowhere", (0, 1), "x").is_err());
}

#[test]
fn text_and_files_are_read_and_replaced_whole() {
    let mut b = Book::open(&sample_bytes(), String::new(), String::new()).unwrap();
    let (one, two) = ("OEBPS/text/ch 1.xhtml", "OEBPS/text/ch2.xhtml");
    assert_eq!(b.plain_text(one).unwrap(), "The cat & the hat.");
    let q = Query {
        find: "cat".into(),
        replace: "dog".into(),
        match_case: false,
        whole_word: false,
        regex: false,
        preserve_case: false,
    };
    assert_eq!(b.replace_in_chapter(&q, two).unwrap(), 2);
    assert_eq!(b.plain_text(two).unwrap(), "Condogenate the dog.");
    assert_eq!(b.plain_text(one).unwrap(), "The cat & the hat.");
    let rev = b.rev;
    for (path, bad) in [
        (one, "<p>"),
        ("OEBPS/content.opf", "<p/>"),
        ("META-INF/container.xml", "<container/>"),
        ("mimetype", "x"),
        ("none.css", "x"),
    ] {
        assert!(b.replace_file(path, bad.into()).is_err(), "{path}");
    }
    assert_eq!(b.rev, rev);
    b.replace_file("OEBPS/images/pic.png", b"new".to_vec())
        .unwrap();
    assert_eq!(b.file("OEBPS/images/pic.png"), Some(&b"new"[..]));
}
