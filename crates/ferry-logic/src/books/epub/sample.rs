//! A small book for tests, here and in crates that use this one (feature `test-support`): two
//! chapters, a nav, a picture and a style sheet it names but lacks.

use std::io::{Cursor, Write};

pub const OPF: &str = r##"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="uid">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:identifier id="uid">urn:uuid:1234</dc:identifier>
<dc:title>Old &amp; Tired</dc:title>
<dc:creator id="c1">Ann</dc:creator>
<meta refines="#c1" property="role">aut</meta>
<dc:creator id="c2">Bob</dc:creator>
<meta refines="#c2" property="role">ill</meta>
<dc:language>en</dc:language>
<meta property="dcterms:modified">2020-01-01T00:00:00Z</meta>
  </metadata>
  <manifest>
<item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
<item id="c1" href="text/ch%201.xhtml" media-type="application/xhtml+xml"/>
<item id="c2" href="text/ch2.xhtml" media-type="application/xhtml+xml"/>
<item id="img" href="images/pic.png" media-type="image/png"/>
  </manifest>
  <spine>
<itemref idref="c1"/>
<itemref idref="c2"/>
  </spine>
</package>
"##;

pub const NAV: &str = r#"<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops"><head><title>Nav</title></head>
<body><nav epub:type="toc"><ol><li><a href="text/ch%201.xhtml">Chapter <b>One</b></a></li><li><a href="text/ch2.xhtml#s">Two</a></li></ol></nav></body></html>"#;

pub const CH1: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<!DOCTYPE html>
<html xmlns="http://www.w3.org/1999/xhtml"><head><title/><link rel="stylesheet" href="../style.css"/></head>
<body class="c"><p>The cat &amp; the hat.<a id="p1"/></p><img src="../images/pic.png" alt=""/><style>p{color:cat}</style></body></html>"#;

pub const CH2: &str = r#"<html xmlns="http://www.w3.org/1999/xhtml"><head><title>2</title></head><body><p>Concatenate the cat.</p></body></html>"#;

/// The book as an EPUB's bytes.
pub fn sample_bytes() -> Vec<u8> {
    let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let o = zip::write::SimpleFileOptions::default();
    for (n, d) in [
        ("mimetype", "application/epub+zip"),
        (
            "META-INF/container.xml",
            r#"<container><rootfiles><rootfile full-path="OEBPS/content.opf"/></rootfiles></container>"#,
        ),
        ("OEBPS/content.opf", OPF),
        ("OEBPS/nav.xhtml", NAV),
        ("OEBPS/text/ch 1.xhtml", CH1),
        ("OEBPS/text/ch2.xhtml", CH2),
        ("OEBPS/images/pic.png", "PNG"),
    ] {
        w.start_file(n, o).unwrap();
        w.write_all(d.as_bytes()).unwrap();
    }
    w.finish().unwrap().into_inner()
}
