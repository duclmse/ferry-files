import { describe, expect, it } from "vitest";
import { complete, docxHtml, fsdWords, nameOrder, openEpub } from "./logic.js";

/** A zip of `files` ({ path: text }), stored without compression, as Word and EPUB files are. */
function storedZip(files) {
  const crcTable = Array.from({ length: 256 }, (_, n) => {
    for (let k = 0; k < 8; k++) n = n & 1 ? 0xedb88320 ^ (n >>> 1) : n >>> 1;
    return n >>> 0;
  });
  const crc = (b) => (b.reduce((c, x) => crcTable[(c ^ x) & 0xff] ^ (c >>> 8), 0xffffffff) ^ 0xffffffff) >>> 0;
  const enc = new TextEncoder();
  const parts = [];
  const central = [];
  let at = 0;
  const head = (sig, fields) => {
    const b = new DataView(new ArrayBuffer(fields.reduce((n, [w]) => n + w, 4)));
    b.setUint32(0, sig, true);
    let p = 4;
    for (const [w, v] of fields) {
      if (w === 2) b.setUint16(p, v, true);
      else b.setUint32(p, v, true);
      p += w;
    }
    return new Uint8Array(b.buffer);
  };
  for (const [path, text] of Object.entries(files)) {
    const name = enc.encode(path);
    const data = enc.encode(text);
    const sum = crc(data);
    const common = [[2, 20], [2, 0], [2, 0], [2, 0], [2, 0], [4, sum], [4, data.length], [4, data.length], [2, name.length], [2, 0]];
    const local = head(0x04034b50, common);
    central.push(head(0x02014b50, [[2, 20], ...common, [2, 0], [2, 0], [2, 0], [4, 0], [4, at]]), name);
    parts.push(local, name, data);
    at += local.length + name.length + data.length;
  }
  const size = central.reduce((n, b) => n + b.length, 0);
  const end = head(0x06054b50, [[2, 0], [2, 0], [2, central.length / 2], [2, central.length / 2], [4, size], [4, at], [2, 0]]);
  const all = [...parts, ...central, end];
  const out = new Uint8Array(all.reduce((n, b) => n + b.length, 0));
  all.reduce((p, b) => (out.set(b, p), p + b.length), 0);
  return out;
}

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
  });

  it("reads a Word document as escaped HTML, and says why one can't be read", () => {
    const doc = storedZip({
      "[Content_Types].xml": `<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>`,
      "_rels/.rels": `<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="r1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>`,
      "word/document.xml": `<?xml version="1.0"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:rPr><w:b/></w:rPr><w:t>Hello &lt;world&gt;</w:t></w:r></w:p></w:body></w:document>`,
    });
    const html = docxHtml(doc);
    expect(html).toContain("font-weight:bold");
    expect(html).toContain("Hello &lt;world&gt;");
    expect(() => docxHtml(new Uint8Array([1, 2, 3]))).toThrow();
  });

  it("opens a book, reads its chapters with their pictures, and closes it", () => {
    const book = openEpub(
      storedZip({
        mimetype: "application/epub+zip",
        "META-INF/container.xml": `<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>`,
        "OEBPS/content.opf": `<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:identifier id="id">x</dc:identifier><dc:title>The Book</dc:title><dc:creator>Ann</dc:creator><dc:language>en</dc:language></metadata><manifest><item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/><item id="c1" href="c1.xhtml" media-type="application/xhtml+xml"/><item id="p" href="p.png" media-type="image/png"/></manifest><spine><itemref idref="c1"/></spine></package>`,
        "OEBPS/nav.xhtml": `<?xml version="1.0"?><html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops"><body><nav epub:type="toc"><ol><li><a href="c1.xhtml">One</a></li></ol></nav></body></html>`,
        "OEBPS/c1.xhtml": `<?xml version="1.0"?><html xmlns="http://www.w3.org/1999/xhtml"><body><p>Hi</p><img src="p.png" alt=""/></body></html>`,
        "OEBPS/p.png": "PNG",
      })
    );
    expect(book.title).toBe("The Book");
    expect(book.creators).toEqual(["Ann"]);
    expect(book.chapters).toEqual([{ path: "OEBPS/c1.xhtml", label: "One", depth: 1 }]);
    expect(book.chapter("OEBPS/c1.xhtml")).toContain('src="data:image/png;base64,UE5H"');
    book.close();
    expect(() => book.chapter("OEBPS/c1.xhtml")).toThrow("isn't open");
  });
});
