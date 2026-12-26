//! Writes the example files each target starts from into `corpus/<target>/`, beside what a run
//! found before. RAR's and the disc images' are ferry-ext-archive's own test files, as nothing
//! here can make one.

use ferry_logic::books::epub::sample;
use lopdf::{Bookmark, Document, Object, Stream, dictionary};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

type Res<T> = Result<T, Box<dyn std::error::Error>>;

struct Corpus(PathBuf);

impl Corpus {
    fn put(&self, target: &str, name: &str, data: &[u8]) -> Res<()> {
        let dir = self.0.join(target);
        std::fs::create_dir_all(&dir)?;
        Ok(std::fs::write(dir.join(format!("seed-{name}")), data)?)
    }

    /// For the targets whose first byte picks what the rest is.
    fn put_as(&self, target: &str, which: u8, name: &str, data: &[u8]) -> Res<()> {
        self.put(target, name, &[&[which], data].concat())
    }
}

fn main() -> Res<()> {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let c = Corpus(here.join("../corpus"));
    let tests = here.join("../../crates/ext/ferry-ext-archive/tests");
    zips(&c)?;
    packed(&c, &tests.join("discs"))?;
    for dir in ["data", "data/packed"] {
        for f in std::fs::read_dir(tests.join(dir))? {
            let (path, name) = f.map(|f| (f.path(), f.file_name()))?;
            let rar = path.extension().is_some_and(|e| e == "rar");
            if rar && path.metadata()?.len() < 64 << 10 {
                let (name, rar) = (name.to_string_lossy(), std::fs::read(path)?);
                c.put("rar", &name, &rar)?;
                // One that unpacks itself: a program, then the RAR.
                if name == "version.rar" {
                    c.put("rar", "version.exe", &[&b"MZ a program"[..], &rar].concat())?;
                }
            }
        }
    }
    pdfs(&c)?;
    books(&c)?;
    office(&c)?;
    heif(&c)?;
    requests(&c)?;
    nearby(&c)
}

/// What another computer sends: an offer, and a file in two pieces.
fn nearby(c: &Corpus) -> Res<()> {
    let said = |s: &str| [&(s.len() as u32).to_be_bytes()[..], s.as_bytes()].concat();
    let offer = r#"{"items":[{"path":"a","dir":true},{"path":"a/b.zip!","size":5,"mtime":1}]}"#;
    c.put_as("nearby", 0, "offer", &said(offer))?;
    let pair = r#"{"pair":{"name":"Two","commit":"00ff"}}"#;
    c.put_as("nearby", 1, "pair", &said(pair))?;
    let done = r#"{"saved":1,"failed":[["a","It's full."]]}"#;
    c.put_as("nearby", 1, "done", &said(done))?;
    let file = b"\0\0\0\x03abc\0\0\0\x02de\0\0\0\0";
    c.put_as("nearby", 5, "file", file)
}

/// A photo with an EXIF block and a colour profile's name, without a picture; and that block.
fn heif(c: &Corpus) -> Res<()> {
    fn boxed(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        [&(body.len() as u32 + 8).to_be_bytes()[..], kind, body].concat()
    }
    let mut tiff = b"II\x2a\0\x08\0\0\0\x01\0\x25\x88\x04\0\x01\0\0\0\x1a\0\0\0\0\0\0\0".to_vec();
    tiff.extend(b"\x01\0\x02\0\x05\0\x03\0\0\0\x2c\0\0\0\0\0\0\0");
    tiff.extend([1; 24]);
    c.put("heif", "exif", &tiff)?;
    let infe = boxed(b"infe", b"\x02\0\0\0\0\x07\0\0Exif\0");
    let iinf = boxed(b"iinf", &[&b"\0\0\0\0\0\x01"[..], &infe].concat());
    let colr = boxed(b"colr", b"nclx\0\x0c\0\x0d\0\x01\x80");
    let iprp = boxed(b"iprp", &boxed(b"ipco", &colr));
    let item = [&b"\0\0\0\x06Exif\0\0"[..], &tiff].concat();
    let make = |at: u32| {
        let mut iloc = b"\0\0\0\0\x44\0\0\x01\0\x07\0\0\0\x01".to_vec();
        iloc.extend(at.to_be_bytes());
        iloc.extend((item.len() as u32).to_be_bytes());
        let body = [&b"\0\0\0\0"[..], &iinf, &iprp, &boxed(b"iloc", &iloc)].concat();
        [boxed(b"ftyp", b"heic\0\0\0\0"), boxed(b"meta", &body)].concat()
    };
    let at = make(0).len() as u32 + 8;
    c.put("heif", "photo", &[make(at), boxed(b"mdat", &item)].concat())
}

fn zips(c: &Corpus) -> Res<()> {
    let long = b"words ".repeat(200);
    let files: [(&str, &[u8], bool); 3] = [
        ("a.txt", b"hello", false),
        ("docs/b.txt", &long, true),
        ("docs/\u{e9}.txt", b"", false),
    ];
    let zip = ferry_zip::write(files)?;
    c.put("zip", "two", &zip)?;
    // Something in front of it, as a program that unpacks itself has.
    c.put(
        "zip",
        "after-a-program",
        &[&b"MZ program"[..], &zip].concat(),
    )?;
    c.put("zip", "empty", &ferry_zip::write([])?)?;
    c.put("zip", "epub", &sample::sample_bytes())
}

fn packed(c: &Corpus, discs: &Path) -> Res<()> {
    let mut b = tar::Builder::new(vec![]);
    let long = b"words ".repeat(300);
    for (name, data) in [("docs/hello.txt", &b"hello"[..]), ("big.bin", &long)] {
        let mut h = tar::Header::new_gnu();
        h.set_size(data.len() as u64);
        h.set_mode(0o644);
        h.set_cksum();
        b.append_data(&mut h, name, data)?;
    }
    let tar = b.into_inner()?;
    let gz = |data: &[u8]| -> Res<Vec<u8>> {
        let mut e = flate2::write::GzEncoder::new(vec![], flate2::Compression::default());
        e.write_all(data)?;
        Ok(e.finish()?)
    };
    let mut bz = bzip2::write::BzEncoder::new(vec![], bzip2::Compression::default());
    bz.write_all(&tar)?;

    let dir = std::env::temp_dir().join(format!("ferry-fuzz-seeds-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("src/docs"))?;
    std::fs::write(dir.join("src/docs/hello.txt"), "hello")?;
    std::fs::write(dir.join("src/big.bin"), &long)?;
    let made = sevenz_rust::compress_to_path(dir.join("src"), dir.join("a.7z"));
    let sevenz = std::fs::read(dir.join("a.7z"));
    std::fs::remove_dir_all(&dir)?;
    made?;

    // By the target's order of names.
    c.put_as("packed", 1, "7z", &sevenz?)?;
    c.put_as("packed", 2, "tar", &tar)?;
    c.put_as("packed", 3, "tar.gz", &gz(&tar)?)?;
    c.put_as("packed", 4, "tar.bz2", &bz.finish()?)?;
    c.put_as("packed", 5, "tar.zst", &zstd::encode_all(&tar[..], 0)?)?;
    c.put_as("packed", 6, "gz", &gz(b"hello")?)?;
    for f in std::fs::read_dir(discs)? {
        let (path, name) = f.map(|f| (f.path(), f.file_name()))?;
        let mut disc = vec![];
        flate2::read::GzDecoder::new(std::fs::File::open(path)?).read_to_end(&mut disc)?;
        // Mostly empty after its files; the reader is told where it was cut by the end of it.
        let end = disc.iter().rposition(|b| *b != 0).map_or(0, |i| i + 1);
        disc.truncate(end.next_multiple_of(2048));
        if disc.len() < 2 << 20 {
            c.put_as("packed", 0, &name.to_string_lossy(), &disc)?;
        }
    }
    Ok(())
}

/// Three pages with text, headings, a link between two, a named place and a form field.
fn sample_pdf() -> Res<Document> {
    let mut doc = Document::with_version("1.5");
    let pages = doc.new_object_id();
    let font = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Courier",
    });
    let kids: Vec<_> = (0..3).map(|_| doc.new_object_id()).collect();
    let field = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Widget", "FT" => "Tx", "P" => kids[2],
        "T" => Object::string_literal("name"), "Rect" => vec![9.into(), 9.into(), 99.into(), 30.into()],
    });
    let link = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Link", "Rect" => vec![9.into(), 9.into(), 99.into(), 30.into()],
        "Dest" => vec![kids[1].into(), "Fit".into()],
    });
    for (i, &kid) in kids.iter().enumerate() {
        let text = format!("BT /F 20 Tf 20 100 Td (Page {i}) Tj ET");
        let text = doc.add_object(Stream::new(dictionary! {}, text.into_bytes()));
        let notes: Vec<Object> = [link, field][i / 2..(i / 2 + 1)]
            .iter()
            .map(|&r| r.into())
            .collect();
        doc.objects.insert(
            kid,
            dictionary! {
                "Type" => "Page", "Parent" => pages, "Contents" => text, "Annots" => notes,
                "Resources" => dictionary! { "Font" => dictionary! { "F" => font } },
            }
            .into(),
        );
    }
    doc.objects.insert(
        pages,
        dictionary! {
            "Type" => "Pages", "Count" => 3,
            "Kids" => kids.iter().map(|&k| k.into()).collect::<Vec<Object>>(),
            "MediaBox" => vec![0.into(), 0.into(), 200.into(), 200.into()],
        }
        .into(),
    );
    let one = doc.add_bookmark(Bookmark::new("One".into(), [0.0; 3], 0, kids[0]), None);
    doc.add_bookmark(Bookmark::new("Two".into(), [0.0; 3], 0, kids[1]), Some(one));
    let headings = doc.build_outline().ok_or("no headings")?;
    let root = doc.add_object(dictionary! {
        "Type" => "Catalog", "Pages" => pages, "Outlines" => headings,
        "Names" => dictionary! { "Dests" => dictionary! {
            "Names" => vec![Object::string_literal("end"), vec![kids[2].into(), "Fit".into()].into()],
        } },
        "AcroForm" => dictionary! { "Fields" => vec![field.into()] },
    });
    doc.trailer.set("Root", root);
    Ok(doc)
}

fn pdfs(c: &Corpus) -> Res<()> {
    let mut plain = vec![];
    sample_pdf()?.save_to(&mut plain)?;
    c.put("pdf", "plain", &plain)?;
    let mut tight = vec![];
    sample_pdf()?.save_modern(&mut tight)?;
    c.put("pdf", "object-streams", &tight)
}

fn books(c: &Corpus) -> Res<()> {
    c.put_as("books", 0, "chapter", sample::CH1.as_bytes())?;
    c.put_as("books", 0, "package", sample::OPF.as_bytes())?;
    c.put_as("books", 1, "epub", &sample::sample_bytes())?;
    let parts = [sample::OPF, sample::NAV, sample::CH1, sample::CH2].join("\0");
    c.put_as("books", 2, "parts", parts.as_bytes())
}

fn office(c: &Corpus) -> Res<()> {
    let sheet = [
        r#"<worksheet><cols><col min="1" max="2" width="12"/></cols><sheetData><row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" s="1"><v>45000.5</v></c></row><row r="3"><c r="A3" t="inlineStr"><is><t>x</t></is></c><c r="B3"><f>A1</f><v>2</v></c></row></sheetData><mergeCells><mergeCell ref="A1:B2"/></mergeCells></worksheet>"#,
        r#"<sst><si><t>Name</t></si><si><r><t>Hel</t></r></si></sst>"#,
        r##"<styleSheet><numFmts><numFmt numFmtId="164" formatCode="#,##0.00"/></numFmts><cellXfs><xf numFmtId="0"/><xf numFmtId="14"/><xf numFmtId="164"/></cellXfs></styleSheet>"##,
        r#"<workbook><sheets><sheet name="One" r:id="rId1"/></sheets></workbook>"#,
        r#"<Relationships><Relationship Id="rId1" Target="worksheets/sheet1.xml"/></Relationships>"#,
    ];
    c.put_as("office", 1, "sheet", sheet.join("\0").as_bytes())?;
    let doc = [
        r#"<w:document><w:body><w:p><w:pPr><w:pStyle w:val="H"/><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:rPr><w:b/><w:sz w:val="22"/></w:rPr><w:t>Hi &amp; bye</w:t></w:r><w:hyperlink r:id="rId1"><w:r><w:t>site</w:t></w:r></w:hyperlink></w:p><w:tbl><w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid><w:tr><w:tc><w:tcPr><w:gridSpan w:val="2"/></w:tcPr><w:p><w:r><w:t>a</w:t></w:r></w:p></w:tc></w:tr></w:tbl><w:p><w:r><w:drawing><wp:extent cx="1905000" cy="952500"/><a:blip r:embed="rId2"/></w:drawing></w:r></w:p></w:body></w:document>"#,
        r#"<w:styles><w:style w:styleId="H"><w:name w:val="heading 1"/><w:basedOn w:val="G"/><w:rPr><w:b/></w:rPr></w:style></w:styles>"#,
        r#"<w:numbering><w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="lowerRoman"/><w:lvlText w:val="%1."/></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num></w:numbering>"#,
        r#"<Relationships><Relationship Id="rId1" Target="https://example.com/" TargetMode="External"/><Relationship Id="rId2" Target="media/pic.png"/></Relationships>"#,
        "\u{89}PNG",
    ];
    c.put_as("office", 2, "document", doc.join("\0").as_bytes())?;
    c.put_as("office", 3, "csv", b"a,b\r\n\"x \"\"y\"\"\",2\n")?;
    let zip = ferry_zip::write([("word/document.xml", doc[0].as_bytes(), true)])?;
    c.put_as("office", 0, "docx", &zip)
}

fn requests(c: &Corpus) -> Res<()> {
    let files = [
        (
            "http",
            "### name: One\nGET https://example.com/a\n  ?b={{c}}\nAccept: */*\n\n###\nPOST /x\nContent-Type: application/json\n\n{\"a\": 1}\n\n> {%\nx()\n%}\n",
        ),
        (
            "bru",
            "meta {\n  name: One\n  type: http\n}\n\npost {\n  url: https://example.com/a?b=1\n  body: json\n}\n\nheaders {\n  a: b\n}\n\nbody:json {\n  {\"a\": 1}\n}\n\nassert {\n  res.status: eq 200\n}\n",
        ),
        (
            "curl",
            "curl -X POST 'https://example.com/a?b=1' -H \"A: b\" -u me:pw --data-raw '{\"a\": 1}' \\\n  -F x=@y --compressed",
        ),
        (
            "har",
            r#"{"log":{"version":"1.2","entries":[{"request":{"method":"POST","url":"https://example.com/a?b=1","headers":[{"name":"A","value":"b"}],"postData":{"mimeType":"application/json","text":"{}"}},"response":{"status":200,"headers":[],"content":{"text":""}}}]}}"#,
        ),
        (
            "openapi",
            "openapi: 3.0.0\ninfo: {title: T, version: '1'}\nservers: [{url: 'https://example.com'}]\npaths:\n  /a/{id}:\n    get:\n      parameters: [{name: id, in: path, required: true, schema: {type: integer}}]\n      responses: {'200': {description: ok}}\n    post:\n      requestBody: {content: {application/json: {schema: {$ref: '#/components/schemas/A'}}}}\n      responses: {}\ncomponents: {schemas: {A: {type: object, properties: {a: {$ref: '#/components/schemas/A'}}}}}\n",
        ),
        (
            "postman",
            r#"{"info":{"name":"C","schema":"https://schema.getpostman.com/json/collection/v2.1.0/collection.json"},"variable":[{"key":"c","value":"1"}],"item":[{"name":"F","item":[{"name":"One","request":{"method":"POST","url":{"raw":"https://example.com/a?b={{c}}"},"header":[{"key":"A","value":"b"}],"body":{"mode":"raw","raw":"{}"}},"event":[{"listen":"test","script":{"exec":["pm.test('x', () => {})"]}}]}]}]}"#,
        ),
        (
            "opencollection",
            "opencollection: 1.0.0\ninfo:\n  name: C\nitems:\n  - info: {name: One, type: http}\n    http: {method: GET, url: 'https://example.com', headers: [{name: a, value: b}]}\n",
        ),
    ];
    for (name, text) in files {
        c.put("request", name, text.as_bytes())?;
    }
    Ok(())
}
