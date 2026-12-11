import { afterEach, describe, expect, it, vi } from "vitest";
import { complete, delimitedSheet, docxHtml, fsdWords, nameOrder, openEpub, openFile, tarScan, xlsxSheets, zipEntries, zipEntry } from "./logic.js";
import { zipWrite } from "../test/zip-write.js";

afterEach(() => vi.unstubAllGlobals());

/**
 * Serves `files` ({ url: bytes }) as fsd does, with ranges, several in a multipart answer;
 * `asked` lists the ranges fetched, and `asked.requests` how many requests asked for them.
 */
function serve(files) {
  const asked = [];
  asked.requests = 0;
  vi.stubGlobal("fetch", async (url, init = {}) => {
    const all = files[url];
    if (!all) return new Response("", { status: 404 });
    const header = init.headers?.Range;
    if (!header) return new Response(all);
    asked.requests++;
    // As fsd's parse_ranges: "a-b", "a-" and the last n bytes, "-n"; those past the end left out.
    const ranges = header
      .replace("bytes=", "")
      .split(",")
      .map((spec) => {
        const [a, b] = spec.trim().split("-");
        const start = a === "" ? Math.max(0, all.length - Number(b)) : Number(a);
        const end = a === "" || b === "" ? all.length - 1 : Math.min(Number(b), all.length - 1);
        return [start, end];
      })
      .filter(([s, e]) => s <= e);
    if (!ranges.length) return new Response("", { status: 416, headers: { "Content-Range": `bytes */${all.length}` } });
    asked.push(...ranges);
    const span = ([s, e]) => `bytes ${s}-${e}/${all.length}`;
    if (ranges.length === 1)
      return new Response(all.slice(ranges[0][0], ranges[0][1] + 1), {
        status: 206,
        headers: { "Content-Range": span(ranges[0]) },
      });
    const b = "zz";
    const body = new Blob([
      ...ranges.flatMap((r, i) => [`${i ? "\r\n" : ""}--${b}\r\nContent-Range: ${span(r)}\r\n\r\n`, all.slice(r[0], r[1] + 1)]),
      `\r\n--${b}--\r\n`,
    ]);
    return new Response(body, { status: 206, headers: { "Content-Type": `multipart/byteranges; boundary=${b}` } });
  });
  return asked;
}

const enc = (s) => new TextEncoder().encode(s);
const zipOf = (files) => zipWrite(Object.entries(files).map(([name, text]) => ({ name, data: enc(text) })));

describe("ferry-logic in the page", () => {
  it("completes a parameter's name, then its values", () => {
    expect(complete("report si").hints.map((h) => h.word)).toEqual(["size:"]);
    const c = complete("photos dm:la");
    expect(c.start).toBe(7);
    expect(c.hints[0]).toEqual({ word: "dm:lastweek", about: "last week" });
  });

  it("counts where the word starts as JavaScript does", () => {
    expect(complete("été si").start).toBe(4);
    expect(complete("x")).toBeNull();
  });

  it("writes a search's words for fsd and orders names as Ferry does", () => {
    expect(fsdWords("a ext:txt", { caseSensitive: true })).toBe("case: a ext:txt");
    expect(fsdWords("")).toBe("");
    expect(nameOrder(["file 10", "File 9", "a"])).toEqual([2, 1, 0]);
    expect(nameOrder([])).toEqual([]);
    expect(nameOrder(["b\nx", "a"])).toEqual([1, 0]);
  });

  it("reads a Word document as escaped HTML, and says why one can't be read", async () => {
    serve({
      "/doc.docx": zipOf({
        "[Content_Types].xml": `<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>`,
        "_rels/.rels": `<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="r1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>`,
        "word/document.xml": `<?xml version="1.0"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:rPr><w:b/></w:rPr><w:t>Hello &lt;world&gt;</w:t></w:r></w:p></w:body></w:document>`,
      }),
      "/not.docx": new Uint8Array([1, 2, 3]),
    });
    const html = await docxHtml("/doc.docx");
    expect(html).toContain("font-weight:bold");
    expect(html).toContain("Hello &lt;world&gt;");
    await expect(docxHtml("/not.docx")).rejects.toThrow();
  });

  it("opens a book, reads its chapters with their pictures, and closes it", async () => {
    // A picture too big to read ahead with the chapter: it's fetched when the chapter is.
    const picture = "PNG" + "x".repeat(400 * 1024);
    serve({
      "/book.epub": zipWrite([
        { name: "mimetype", data: enc("application/epub+zip"), deflate: false },
        ...Object.entries({
          "META-INF/container.xml": `<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>`,
          "OEBPS/p.png": picture,
          "OEBPS/content.opf": `<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:identifier id="id">x</dc:identifier><dc:title>The Book</dc:title><dc:creator>Ann</dc:creator><dc:language>en</dc:language></metadata><manifest><item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/><item id="c1" href="c1.xhtml" media-type="application/xhtml+xml"/><item id="p" href="p.png" media-type="image/png"/></manifest><spine><itemref idref="c1"/></spine></package>`,
          "OEBPS/nav.xhtml": `<?xml version="1.0"?><html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops"><body><nav epub:type="toc"><ol><li><a href="c1.xhtml">One</a></li></ol></nav></body></html>`,
          "OEBPS/c1.xhtml": `<?xml version="1.0"?><html xmlns="http://www.w3.org/1999/xhtml"><body><p>Hi</p><img src="p.png" alt=""/></body></html>`,
        }).map(([name, text]) => ({ name, data: enc(text), deflate: name !== "OEBPS/p.png" })),
      ]),
    });
    const book = await openEpub("/book.epub");
    expect(book.title).toBe("The Book");
    expect(book.creators).toEqual(["Ann"]);
    expect(book.chapters).toEqual([{ path: "OEBPS/c1.xhtml", label: "One", depth: 1 }]);
    const html = await book.chapter("OEBPS/c1.xhtml");
    expect(html).toContain('src="data:image/png;base64,UE5H');
    book.close();
    await expect(book.chapter("OEBPS/c1.xhtml")).rejects.toThrow("closed");
  });

  it("fetches a chapter's pictures together", async () => {
    // Pictures apart from one another (too far to fetch as one), each past the read-ahead.
    const files = [{ name: "mimetype", data: enc("application/epub+zip"), deflate: false }];
    const text = {
      "META-INF/container.xml": `<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>`,
      "content.opf": `<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:identifier id="id">x</dc:identifier><dc:title>Pictures</dc:title><dc:language>en</dc:language></metadata><manifest><item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/><item id="c" href="c.xhtml" media-type="application/xhtml+xml"/><item id="p1" href="1.png" media-type="image/png"/><item id="p2" href="2.png" media-type="image/png"/><item id="p3" href="3.png" media-type="image/png"/></manifest><spine><itemref idref="c"/></spine></package>`,
      "nav.xhtml": `<?xml version="1.0"?><html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops"><body><nav epub:type="toc"><ol><li><a href="c.xhtml">C</a></li></ol></nav></body></html>`,
      "c.xhtml": `<?xml version="1.0"?><html xmlns="http://www.w3.org/1999/xhtml"><body><img src="1.png"/><img src="2.png"/><img src="3.png"/></body></html>`,
    };
    for (const [name, t] of Object.entries(text)) files.push({ name, data: enc(t) });
    for (const i of [1, 2, 3]) {
      files.push({ name: `filler${i}`, data: enc("f".repeat(100 * 1024)), deflate: false });
      files.push({ name: `${i}.png`, data: enc(`PNG${i}` + "x".repeat(300 * 1024)), deflate: false });
    }
    const asked = serve({ "/p.epub": zipWrite(files) });
    const book = await openEpub("/p.epub");
    asked.length = 0;
    asked.requests = 0;
    const html = await book.chapter("c.xhtml");
    book.close();
    for (const i of [1, 2, 3]) expect(html).toContain(`data:image/png;base64,${btoa(`PNG${i}`).slice(0, 4)}`);
    // The chapter was fetched with the open's read-ahead: one request for the three pictures.
    expect(asked.requests).toBe(1);
    expect(asked.length).toBe(3);
  });

  it("reads a spreadsheet's sheets, fetching only its sheets", async () => {
    const ns = 'xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"';
    const rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    const asked = serve({
      "/b.xlsx": zipOf({
        "[Content_Types].xml": "<Types/>",
        "xl/workbook.xml": `<workbook ${ns} xmlns:r="${rel}"><sheets><sheet name="One" sheetId="1" r:id="rId1"/><sheet name="Two" sheetId="2" r:id="rId2"/></sheets></workbook>`,
        "xl/_rels/workbook.xml.rels": `<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="${rel}/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="${rel}/worksheet" Target="worksheets/sheet2.xml"/></Relationships>`,
        "xl/sharedStrings.xml": `<sst ${ns}><si><t>name</t></si><si><t>pear</t></si></sst>`,
        "xl/worksheets/sheet1.xml": `<worksheet ${ns}><sheetData><row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1"><v>2</v></c></row><row r="2"><c r="A2" t="s"><v>1</v></c><c r="B2"><f>B1*3</f><v>6</v></c></row></sheetData><mergeCells><mergeCell ref="A1:A2"/></mergeCells></worksheet>`,
        "xl/worksheets/sheet2.xml": `<worksheet ${ns}><sheetData/></worksheet>`,
        "docProps/big.bin": "z".repeat(1024 * 1024),
      }),
    });
    const wb = await xlsxSheets("/b.xlsx");
    expect(wb.sheets.map((s) => s.name)).toEqual(["One", "Two"]);
    const [one] = wb.sheets;
    expect(one.cols).toBe(2);
    expect(one.merges).toEqual([[0, 0, 1, 0]]);
    expect(one.rows[0][0]).toBe("name");
    expect(one.rows[1][1]).toMatchObject({ t: "6", r: true, k: "Number", f: "B1*3" });
    expect(wb.sheets[1].rows).toEqual([]);
    expect(asked.reduce((n, [s, e]) => n + e - s + 1, 0)).toBeLessThan(100 * 1024);
  });

  it("reads delimited text, guessing a .csv's separator", () => {
    const semi = delimitedSheet(enc('name;qty;price\napple;3;1,25\n"pear; green";12;0,5\n'), "csv");
    expect(semi.sheets[0].rows.map((r) => r.map((c) => (typeof c === "string" ? c : c.t)))).toEqual([
      ["name", "qty", "price"],
      ["apple", "3", "1,25"],
      ["pear; green", "12", "0,5"],
    ]);
    expect(delimitedSheet(enc("a,b\tc"), "tsv").sheets[0].rows).toEqual([["a,b", "c"]]);
  });

  it("lists a zip and reads an entry, fetching only the end and that entry", async () => {
    const big = "y".repeat(2 * 1024 * 1024);
    const asked = serve({
      "/a.zip": zipWrite([
        { name: "big.bin", data: enc(big), deflate: false },
        { name: "dir/small.txt", data: enc("small text") },
      ]),
    });
    const file = await openFile("/a.zip");
    const entries = await zipEntries(file);
    expect(entries.map((e) => e.filename)).toEqual(["big.bin", "dir/small.txt"]);
    expect(new TextDecoder().decode(await zipEntry(file, 1))).toBe("small text");
    file.close();
    const fetched = asked.reduce((n, [s, e]) => n + e - s + 1, 0);
    expect(fetched).toBeLessThan(200 * 1024);
    // One request: the end, which holds the directory and the small entry after the big one.
    expect(asked.length).toBe(1);
  });

  it("reads a tar's entries a header at a time", () => {
    const header = (name, size) => {
      const h = new Uint8Array(512);
      h.set(enc(name));
      h.set(enc(size.toString(8).padStart(11, "0")), 124);
      h.set(enc("00000000000"), 136);
      h[156] = 48;
      h.set(enc("ustar\0"), 257);
      h.set(enc("        "), 148);
      const sum = h.reduce((a, b) => a + b, 0);
      h.set(enc(sum.toString(8).padStart(6, "0") + "\0"), 148);
      return h;
    };
    const tar = new Uint8Array(512 * 4 + 1024);
    tar.set(header("a.txt", 5));
    tar.set(enc("hello"), 512);
    tar.set(header("b.txt", 0), 1024);
    const scan = tarScan();
    const names = [];
    let at = 0;
    let next = { skip: 0, want: 512 };
    while (next) {
      at += next.skip;
      const r = scan.step(tar.subarray(at, at + next.want));
      at += next.want;
      if (r.entry) names.push([r.entry.name, r.entry.offset]);
      next = r.next;
    }
    scan.close();
    expect(names).toEqual([["a.txt", 512], ["b.txt", 1536]]);
    expect(() => tarScan().step(enc("nope"))).toThrow("Not a valid TAR");
  });
});
