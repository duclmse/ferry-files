import { describe, it, expect } from "vitest";
import {
  parseSheetsList, serializeWorkbookXml, forceRecalc,
  nextSheetId, nextRid, nextWorksheetFile,
  addWorksheetRel, removeWorksheetRel, addContentTypeOverride, removeContentTypeOverride,
  validateSheetName,
} from "./workbook.js";

describe("parseSheetsList / serializeWorkbookXml", () => {
  const wbXml = `<workbook><sheets><sheet name="Sheet1" sheetId="1" r:id="rId1"/></sheets></workbook>`;
  const relsXml = `<Relationships><Relationship Id="rId1" Target="worksheets/sheet1.xml"/></Relationships>`;

  it("parses a single sheet with its id/rid", () => {
    const sheets = parseSheetsList(wbXml, relsXml);
    expect(sheets).toHaveLength(1);
    expect(sheets[0]).toMatchObject({ name: "Sheet1", sheetId: 1, rid: "rId1" });
  });

  it("escapes & < > in a sheet name when serializing back to workbook.xml", () => {
    const sheets = parseSheetsList(wbXml, relsXml);
    sheets.push({ name: "New & <Sheet>", sheetId: nextSheetId(sheets), rid: nextRid(relsXml) });
    const out = serializeWorkbookXml(wbXml, sheets);
    expect(out).toContain('name="New &amp; &lt;Sheet&gt;"');
    expect(out.match(/<sheet /g)).toHaveLength(2);
  });
});

describe("id/filename allocation", () => {
  it("allocates the next sheetId and rid past what already exists", () => {
    const sheets = [{ sheetId: 1 }];
    expect(nextSheetId(sheets)).toBe(2);
    expect(nextRid(`<Relationships><Relationship Id="rId1"/></Relationships>`)).toBe("rId2");
  });

  it("skips gaps when picking the next worksheet filename", () => {
    const entries = [{ filename: "xl/worksheets/sheet1.xml" }, { filename: "xl/worksheets/sheet3.xml" }];
    expect(nextWorksheetFile(entries)).toBe("sheet4.xml");
  });
});

describe("relationship / content-type override add & remove", () => {
  it("adds and removes a worksheet relationship", () => {
    const relsXml = `<Relationships><Relationship Id="rId1" Target="worksheets/sheet1.xml"/></Relationships>`;
    const added = addWorksheetRel(relsXml, "rId2", "sheet2.xml");
    expect(added).toContain('Id="rId2"');
    expect(added).toContain("worksheets/sheet2.xml");
    expect(removeWorksheetRel(added, "rId2")).not.toContain('Id="rId2"');
  });

  it("adds and removes a content-type override", () => {
    const ctXml = `<Types><Override PartName="/xl/worksheets/sheet1.xml" ContentType="x"/></Types>`;
    const added = addContentTypeOverride(ctXml, "sheet2.xml");
    expect(added).toContain("/xl/worksheets/sheet2.xml");
    expect(removeContentTypeOverride(added, "sheet2.xml")).not.toContain("/xl/worksheets/sheet2.xml");
  });
});

describe("forceRecalc", () => {
  it("inserts calcPr when absent", () => {
    const out = forceRecalc(`<workbook><sheets/></workbook>`);
    expect(out).toMatch(/<calcPr fullCalcOnLoad="1"\/>/);
  });

  it("flips an existing calcPr's flag to 1 while preserving other attributes", () => {
    const out = forceRecalc(`<workbook><calcPr calcId="999" fullCalcOnLoad="0"/></workbook>`);
    expect(out).toContain('fullCalcOnLoad="1"');
    expect(out).toContain('calcId="999"');
    expect(out).not.toContain('fullCalcOnLoad="0"');
  });
});

describe("validateSheetName", () => {
  const sheets = [{ name: "Sheet1" }, { name: "Data" }];

  it("rejects an empty/whitespace-only name", () => {
    expect(validateSheetName("  ", sheets)).not.toBeNull();
  });
  it("rejects a name over 31 characters", () => {
    expect(validateSheetName("x".repeat(32), sheets)).not.toBeNull();
  });
  it("rejects invalid characters", () => {
    expect(validateSheetName("a/b", sheets)).not.toBeNull();
  });
  it("rejects a case-insensitive duplicate", () => {
    expect(validateSheetName("sheet1", sheets)).not.toBeNull();
  });
  it("allows renaming a sheet to its own current name via excludeIdx", () => {
    expect(validateSheetName("Sheet1", sheets, 0)).toBeNull();
  });
  it("accepts a valid new name", () => {
    expect(validateSheetName("Summary", sheets)).toBeNull();
  });
});

// End-to-end simulation of what addSheet()/deleteSheet() in preview-xlsx.js do together —
// this is the wiring that was originally missing entirely (workbook.xml referenced a
// r:id with no matching Relationship, which Excel treats as a corrupt file).
describe("addSheet/deleteSheet workbook+rels+content-types consistency", () => {
  it("keeps workbook.xml, rels, and content-types consistent across two adds and a delete", () => {
    let wbXml = `<workbook><sheets><sheet name="Sheet1" sheetId="1" r:id="rId1"/></sheets></workbook>`;
    let relsXml = `<Relationships><Relationship Id="rId1" Target="worksheets/sheet1.xml"/></Relationships>`;
    let ctXml = `<Types><Override PartName="/xl/worksheets/sheet1.xml" ContentType="x"/></Types>`;
    const sheets = parseSheetsList(wbXml, relsXml);
    const entries = [{ filename: "xl/worksheets/sheet1.xml" }];

    function simulateAddSheet() {
      const pool = [...entries, ...sheets.filter((s) => s.isNew).map((s) => ({ filename: s.path }))];
      const fileName = nextWorksheetFile(pool);
      const rid = nextRid(relsXml);
      const sheet = { name: `Sheet${sheets.length + 1}`, path: `xl/worksheets/${fileName}`, sheetId: nextSheetId(sheets), rid, isNew: true };
      sheets.push(sheet);
      relsXml = addWorksheetRel(relsXml, rid, fileName);
      ctXml = addContentTypeOverride(ctXml, fileName);
      return sheet;
    }

    const added1 = simulateAddSheet();
    const added2 = simulateAddSheet();
    expect(added1.path).not.toBe(added2.path);
    expect(added1.rid).not.toBe(added2.rid);
    expect(relsXml).toContain(added1.rid);
    expect(relsXml).toContain(added2.rid);

    const wbAfterAdd = serializeWorkbookXml(wbXml, sheets);
    const referencedRids = [...wbAfterAdd.matchAll(/r:id="(rId\d+)"/g)].map((m) => m[1]);
    // Every r:id referenced in workbook.xml must resolve to a Relationship — this is
    // exactly the failure mode Excel reports as a "problem with content" repair prompt.
    for (const rid of referencedRids) expect(relsXml).toContain(`Id="${rid}"`);

    const idx = sheets.indexOf(added1);
    const [removed] = sheets.splice(idx, 1);
    relsXml = removeWorksheetRel(relsXml, removed.rid);
    ctXml = removeContentTypeOverride(ctXml, removed.path.replace(/^xl\/worksheets\//, ""));
    expect(relsXml).not.toContain(removed.rid);
    expect(ctXml).not.toContain(removed.path.split("/").pop());
    expect(relsXml).toContain("rId1");
    expect(relsXml).toContain(added2.rid);

    const wbAfterDelete = serializeWorkbookXml(wbXml, sheets);
    const referencedRids2 = [...wbAfterDelete.matchAll(/r:id="(rId\d+)"/g)].map((m) => m[1]);
    for (const rid of referencedRids2) expect(relsXml).toContain(`Id="${rid}"`);
    expect(referencedRids2).not.toContain(removed.rid);
  });
});
