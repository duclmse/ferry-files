use super::*;
use std::io::{Cursor, Write};
use zip::write::SimpleFileOptions;

fn zipped(parts: &[(&str, &[u8])]) -> Vec<u8> {
    let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let o = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, data) in parts {
        w.start_file(*name, o).unwrap();
        w.write_all(data).unwrap();
    }
    w.finish().unwrap().into_inner()
}

const NS: &str = r#"xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships""#;

fn workbook(sheet: &str) -> Vec<u8> {
    let wb = format!(
        r#"<workbook {NS}><sheets><sheet name="Data &amp; more" sheetId="1" r:id="rId1"/><sheet name="Two" sheetId="2" r:id="rId2"/></sheets></workbook>"#
    );
    let rels = r#"<Relationships><Relationship Id="rId1" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Target="/xl/worksheets/sheet2.xml"/></Relationships>"#;
    let strings = format!(
        r#"<sst {NS}><si><t>Name</t></si><si><r><t>Hel</t></r><r><t>lo</t></r><rPh><t>ignored</t></rPh></si></sst>"#
    );
    let styles = format!(
        r##"<styleSheet {NS}><numFmts count="1"><numFmt numFmtId="164" formatCode="#,##0.00"/></numFmts><cellXfs count="4"><xf numFmtId="0"/><xf numFmtId="14"/><xf numFmtId="164"/><xf numFmtId="9"/></cellXfs></styleSheet>"##
    );
    zipped(&[
        ("xl/workbook.xml", wb.as_bytes()),
        ("xl/_rels/workbook.xml.rels", rels.as_bytes()),
        ("xl/sharedStrings.xml", strings.as_bytes()),
        ("xl/styles.xml", styles.as_bytes()),
        ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
        (
            "xl/worksheets/sheet2.xml",
            format!(r#"<worksheet {NS}><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>inline</t></is></c></row></sheetData></worksheet>"#).as_bytes(),
        ),
    ])
}

#[test]
fn a_spreadsheet_reads_strings_numbers_dates_and_merges() {
    let sheet = format!(
        r#"<worksheet {NS}><dimension ref="A1:D3"/><cols><col min="1" max="2" width="20" customWidth="1"/></cols>
<sheetData>
<row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c><c r="D1" t="b"><v>1</v></c></row>
<row r="3"><c r="A3" s="1"><v>45306</v></c><c r="B3" s="2"><v>1234.5</v></c><c r="C3" s="3"><v>0.256</v></c><c r="D3"><f>1+1</f><v>2</v></c></row>
</sheetData>
<mergeCells count="1"><mergeCell ref="A1:B2"/></mergeCells></worksheet>"#
    );
    let wb = read_sheet(workbook(&sheet)).unwrap();
    assert_eq!(wb.sheets.len(), 2);
    let s = &wb.sheets[0];
    assert_eq!(s.name, "Data & more");
    assert_eq!(s.rows[0][0].text, "Name");
    assert_eq!(s.rows[0][1].text, "Hello");
    assert_eq!(s.rows[0][3].text, "TRUE");
    // Row 2 isn't in the file: it's an empty row.
    assert!(s.rows[1].is_empty());
    assert_eq!(s.rows[2][0].text, "2024-01-15");
    assert!(s.rows[2][0].right);
    assert_eq!(s.rows[2][1].text, "1,234.50");
    assert_eq!(s.rows[2][2].text, "26%");
    assert_eq!(s.rows[2][3].text, "2");
    // What the value box shows: the type, the value as stored, and a formula.
    assert_eq!(s.rows[0][0].kind, Kind::Text);
    assert_eq!(s.rows[0][3].kind, Kind::Boolean);
    assert_eq!(s.rows[2][0].kind, Kind::Date);
    assert_eq!(s.rows[2][1].kind, Kind::Number);
    assert_eq!(s.rows[2][1].value(), "1234.5");
    assert_eq!(s.rows[2][2].kind, Kind::Percent);
    assert_eq!(s.rows[2][2].value(), "25.6%");
    assert_eq!(s.rows[2][3].formula(), Some("1+1"));
    assert_eq!(s.rows[2][3].value(), "2");
    assert_eq!(s.rows[0][0].formula(), None);
    assert_eq!(s.widths[..2], [Some(20.0), Some(20.0)]);
    assert_eq!(
        s.merges,
        vec![Merge {
            r0: 0,
            c0: 0,
            r1: 1,
            c1: 1
        }]
    );
    assert_eq!(s.cols, 4);
    assert_eq!(s.more_rows, 0);
    assert_eq!(wb.sheets[1].rows[0][0].text, "inline");
}

#[test]
fn rows_past_the_cap_are_counted_not_read() {
    let mut rows = String::new();
    for r in 1..=ROWS_MAX + 5 {
        rows.push_str(&format!(r#"<row r="{r}"><c r="A{r}"><v>{r}</v></c></row>"#));
    }
    let sheet = format!(r#"<worksheet {NS}><sheetData>{rows}</sheetData></worksheet>"#);
    let wb = read_sheet(workbook(&sheet)).unwrap();
    assert_eq!(wb.sheets[0].rows.len(), ROWS_MAX);
    assert_eq!(wb.sheets[0].more_rows, 5);
}

#[test]
fn files_that_cant_be_read_say_why() {
    let old = [0xD0, 0xCF, 0x11, 0xE0, 0, 0, 0, 0].to_vec();
    assert!(read_sheet(old.clone()).unwrap_err().contains("password"));
    assert!(read_doc(old).unwrap_err().contains("password"));
    assert!(read_doc(b"nope".to_vec()).unwrap_err().contains("damaged"));
    // A ZIP that isn't a workbook.
    assert!(read_sheet(zipped(&[("a.txt", b"x")])).is_err());
}

#[test]
fn a_part_that_unpacks_too_big_is_refused() {
    // 30 MB of spaces packs small, and is over a small part's cap.
    let big = vec![b' '; 30 * 1024 * 1024];
    let data = zipped(&[("word/document.xml", &big)]);
    let w = zip::ZipArchive::new(Cursor::new(data.clone())).unwrap();
    drop(w);
    let err = read_doc(data).unwrap_err();
    assert!(err.contains("too big to preview"), "{err}");
}

const W: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships""#;

#[test]
fn a_document_reads_headings_runs_lists_tables_links_and_pictures() {
    let styles = format!(
        r#"<w:styles {W}><w:docDefaults><w:rPrDefault><w:rPr><w:sz w:val="22"/></w:rPr></w:rPrDefault></w:docDefaults>
<w:style w:styleId="Heading1"><w:name w:val="heading 1"/><w:rPr><w:b/><w:sz w:val="32"/></w:rPr></w:style>
<w:style w:styleId="Heading2"><w:name w:val="heading 2"/><w:basedOn w:val="Heading1"/></w:style></w:styles>"#
    );
    let numbering = format!(
        r#"<w:numbering {W}><w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/></w:lvl><w:lvl w:ilvl="1"><w:start w:val="1"/><w:numFmt w:val="lowerLetter"/><w:lvlText w:val="%2)"/></w:lvl></w:abstractNum>
<w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:numFmt w:val="bullet"/><w:lvlText w:val="&#61623;"/></w:lvl></w:abstractNum>
<w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num><w:num w:numId="2"><w:abstractNumId w:val="1"/></w:num></w:numbering>"#
    );
    let rels = r#"<Relationships><Relationship Id="rId1" Target="https://example.com/" TargetMode="External"/><Relationship Id="rId2" Target="media/pic.png"/><Relationship Id="rId3" Target="media/pic.emf"/></Relationships>"#;
    let doc = format!(
        r#"<w:document {W}><w:body>
<w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr><w:r><w:t>Title &amp; co</w:t></w:r></w:p>
<w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:t xml:space="preserve">Plain </w:t></w:r><w:r><w:rPr><w:b/><w:i/></w:rPr><w:t>bold</w:t></w:r><w:r><w:rPr><w:strike/><w:u w:val="single"/></w:rPr><w:t>x</w:t></w:r>
<w:hyperlink r:id="rId1"><w:r><w:t>site</w:t></w:r></w:hyperlink><w:del><w:r><w:delText>gone</w:delText></w:r></w:del></w:p>
<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>one</w:t></w:r></w:p>
<w:p><w:pPr><w:numPr><w:ilvl w:val="1"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>sub</w:t></w:r></w:p>
<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>two</w:t></w:r></w:p>
<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="2"/></w:numPr></w:pPr><w:r><w:t>dot</w:t></w:r></w:p>
<w:tbl><w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/></w:tblGrid>
<w:tr><w:tc><w:p><w:r><w:t>a</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>b</w:t></w:r></w:p></w:tc></w:tr>
<w:tr><w:tc><w:tcPr><w:gridSpan w:val="2"/></w:tcPr><w:p><w:r><w:t>wide</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
<w:p><w:r><w:t>before</w:t></w:r><w:r><w:br w:type="page"/></w:r><w:r><w:t>after</w:t></w:r></w:p>
<w:p><w:r><w:drawing><wp:inline xmlns:wp="x" xmlns:a="y"><wp:extent cx="1905000" cy="952500"/><a:graphic><a:graphicData><pic:pic xmlns:pic="z"><pic:blipFill><a:blip r:embed="rId2"/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>
<w:r><w:drawing><a:blip xmlns:a="y" r:embed="rId3"/></w:drawing></w:r></w:p>
</w:body></w:document>"#
    );
    let data = zipped(&[
        ("word/document.xml", doc.as_bytes()),
        ("word/styles.xml", styles.as_bytes()),
        ("word/numbering.xml", numbering.as_bytes()),
        ("word/_rels/document.xml.rels", rels.as_bytes()),
        ("word/media/pic.png", b"\x89PNG fake"),
    ]);
    let d = read_doc(data).unwrap();
    assert_eq!(d.base, 11.0);
    let paras: Vec<&Para> = d
        .blocks
        .iter()
        .filter_map(|b| match b {
            Block::Para(p) => Some(p),
            _ => None,
        })
        .collect();
    // Heading 2 is based on heading 1: bold, 16 pt.
    assert_eq!(paras[0].heading, 2);
    assert_eq!(paras[0].runs[0].text, "Title & co");
    assert!(paras[0].runs[0].bold);
    assert_eq!(paras[0].runs[0].size, Some(16.0));
    // Runs.
    assert_eq!(paras[1].align, Align::Center);
    let r = &paras[1].runs;
    assert_eq!(r[0].text, "Plain ");
    assert!(!r[0].bold);
    assert!(r[1].bold && r[1].italic);
    assert!(r[2].strike && r[2].underline);
    assert_eq!(r[3].link.as_deref(), Some("https://example.com/"));
    assert_eq!(r.len(), 4, "deleted text is left out");
    // Lists.
    let m = |i: usize| paras[i].list.clone().unwrap();
    assert_eq!((m(2).level, m(2).marker.as_str()), (0, "1."));
    assert_eq!((m(3).level, m(3).marker.as_str()), (1, "a)"));
    assert_eq!(m(4).marker, "2.");
    assert_eq!(m(5).marker, "•");
    // The table, with a cell over two columns.
    let t = d
        .blocks
        .iter()
        .find_map(|b| match b {
            Block::Table(t) => Some(t),
            _ => None,
        })
        .unwrap();
    assert_eq!(t.widths, vec![100.0, 100.0]);
    assert_eq!(t.rows.len(), 2);
    assert_eq!(t.rows[1][0].span, 2);
    // The page break splits a paragraph.
    let at = d
        .blocks
        .iter()
        .position(|b| *b == Block::PageBreak)
        .unwrap();
    assert!(matches!(&d.blocks[at - 1], Block::Para(p) if p.runs[0].text == "before"));
    assert!(matches!(&d.blocks[at + 1], Block::Para(p) if p.runs[0].text == "after"));
    // The picture: 1905000 by 952500 EMU is 200 by 100 px; the .emf one is left out.
    assert_eq!(d.pictures.len(), 1);
    assert_eq!(d.pictures[0].ext, "png");
    let Some(Block::Para(last)) = d.blocks.last() else {
        panic!("last")
    };
    assert_eq!(
        last.runs,
        vec![Run {
            pic: Some(Pic {
                index: 0,
                width: Some(200.0),
                height: Some(100.0),
            }),
            ..Default::default()
        }]
    );
}

#[test]
fn relative_targets_resolve() {
    assert_eq!(resolve("word", "media/a.png"), "word/media/a.png");
    assert_eq!(resolve("word/x", "../media/a.png"), "word/media/a.png");
    assert_eq!(resolve("xl", "/xl/sheet.xml"), "xl/sheet.xml");
}

#[test]
fn reading_from_a_reader_matches_reading_from_bytes() {
    let sheet = format!(
        r#"<worksheet {NS}><sheetData><row r="1"><c r="A1" t="s"><v>0</v></c></row></sheetData></worksheet>"#
    );
    let data = workbook(&sheet);
    let size = data.len() as u64;
    let a = read_sheet(data.clone()).unwrap();
    let b = read_sheet_from(Cursor::new(data), size).unwrap();
    assert_eq!(a.sheets.len(), b.sheets.len());
    assert_eq!(a.sheets[0].rows[0][0].text, b.sheets[0].rows[0][0].text);
    let old = vec![0xD0, 0xCF, 0x11, 0xE0, 0, 0];
    assert!(
        read_doc_from(Cursor::new(old), 6)
            .unwrap_err()
            .contains("password")
    );
}

#[test]
fn a_document_reads_its_page_spacing_and_colours() {
    let styles = format!(
        r#"<w:styles {W}><w:docDefaults><w:pPrDefault><w:pPr><w:spacing w:after="160" w:line="259" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults>
<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
<w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/><w:pPr><w:spacing w:before="240" w:after="0"/></w:pPr><w:rPr><w:color w:val="2F5496"/></w:rPr></w:style>
<w:style w:type="paragraph" w:styleId="List"><w:name w:val="List Paragraph"/><w:basedOn w:val="Normal"/><w:pPr><w:ind w:left="720"/><w:contextualSpacing/></w:pPr></w:style></w:styles>"#
    );
    let doc = format!(
        r#"<w:document {W}><w:body>
<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Head</w:t></w:r></w:p>
<w:p><w:r><w:t>Body</w:t></w:r><w:r><w:rPr><w:color w:val="auto"/></w:rPr><w:t> auto</w:t></w:r></w:p>
<w:p><w:pPr><w:pStyle w:val="List"/><w:spacing w:line="300" w:lineRule="exact"/><w:ind w:hanging="360"/></w:pPr><w:r><w:t>item</w:t></w:r></w:p>
<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1800" w:bottom="1440" w:left="1800"/></w:sectPr>
</w:body></w:document>"#
    );
    let data = zipped(&[
        ("word/document.xml", doc.as_bytes()),
        ("word/styles.xml", styles.as_bytes()),
    ]);
    let d = read_doc(data).unwrap();
    // A4, with Word's wider side margins.
    assert_eq!((d.page.width, d.page.height), (595.3, 841.9));
    assert_eq!((d.page.left, d.page.top), (90.0, 72.0));
    let p: Vec<&Para> = d
        .blocks
        .iter()
        .filter_map(|b| match b {
            Block::Para(p) => Some(p),
            _ => None,
        })
        .collect();
    assert_eq!((p[0].space_before, p[0].space_after), (12.0, 0.0));
    assert_eq!(p[0].runs[0].color, Some(0x2F5496));
    // The default style's spacing, for a paragraph naming no style.
    assert_eq!(p[1].space_after, 8.0);
    assert_eq!(p[1].line, Line::Multiple(259.0 / 240.0));
    assert_eq!(p[1].style, "Normal");
    assert_eq!(p[1].runs.len(), 1);
    assert!(p[2].contextual);
    assert_eq!((p[2].indent, p[2].first_line), (36.0, -18.0));
    assert_eq!(p[2].line, Line::Exact(15.0));
}

#[test]
fn a_document_names_its_fonts_and_justifies() {
    let theme = r#"<a:theme xmlns:a="x"><a:themeElements><a:fontScheme name="Office"><a:majorFont><a:latin typeface="Calibri Light"/></a:majorFont><a:minorFont><a:latin typeface="Calibri"/></a:minorFont></a:fontScheme></a:themeElements></a:theme>"#;
    let styles = format!(
        r#"<w:styles {W}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:asciiTheme="minorHAnsi" w:hAnsiTheme="minorHAnsi"/></w:rPr></w:rPrDefault></w:docDefaults>
<w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:rPr><w:rFonts w:asciiTheme="majorHAnsi"/></w:rPr></w:style></w:styles>"#
    );
    let doc = format!(
        r#"<w:document {W}><w:body>
<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Head</w:t></w:r></w:p>
<w:p><w:pPr><w:jc w:val="both"/></w:pPr><w:r><w:t>Body </w:t></w:r><w:r><w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman"/></w:rPr><w:t>serif</w:t></w:r></w:p>
</w:body></w:document>"#
    );
    let data = zipped(&[
        ("word/document.xml", doc.as_bytes()),
        ("word/styles.xml", styles.as_bytes()),
        ("word/theme/theme1.xml", theme.as_bytes()),
    ]);
    let d = read_doc(data).unwrap();
    let p: Vec<&Para> = d
        .blocks
        .iter()
        .filter_map(|b| match b {
            Block::Para(p) => Some(p),
            _ => None,
        })
        .collect();
    let font = |p: &Para, i: usize| p.runs[i].font.clone();
    assert_eq!(font(p[0], 0).as_deref(), Some("Calibri Light"));
    assert_eq!(font(p[1], 0).as_deref(), Some("Calibri"));
    assert_eq!(font(p[1], 1).as_deref(), Some("Times New Roman"));
    assert_eq!(p[1].align, Align::Justify);
}
