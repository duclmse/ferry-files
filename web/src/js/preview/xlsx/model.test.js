import { describe, it, expect } from "vitest";
import {
  hydrateSheet,
  blankRow,
  classifyEdit,
  mergeCoverage,
  mergeAnchorOf,
  insertRow,
  deleteRow,
  insertCol,
  deleteCol,
  serializeSheetXml,
  patchMergeCells,
} from "./model.js";

describe("hydrateSheet", () => {
  it("parses a normal open-form row/cell", () => {
    const xml = `<worksheet><sheetData>
      <row r="1"><c r="A1" s="1" t="s"><v>0</v></c></row>
    </sheetData></worksheet>`;
    const h = hydrateSheet(xml, ["hello"], 10, 10);
    expect(h.rows[0].cells[0]).toMatchObject({ v: "hello", type: "text" });
  });

  it("keeps style on a self-closing blank cell instead of losing it", () => {
    const xml = `<worksheet><sheetData>
      <row r="1"><c r="A1" s="1" t="s"><v>0</v></c><c r="B1" s="2"/></row>
    </sheetData></worksheet>`;
    const h = hydrateSheet(xml, ["hello"], 10, 10);
    expect(h.rows[0].cells[1].type).toBe("empty");
    expect(h.rows[0].cells[1].styleAttrs).toContain('s="2"');
  });

  it("captures a self-closing empty row (with attrs like height) that has no cells", () => {
    const xml = `<worksheet><sheetData>
      <row r="1"><c r="A1" t="inlineStr"><is><t>x</t></is></c></row>
      <row r="3" ht="30" customHeight="1"/>
    </sheetData></worksheet>`;
    const h = hydrateSheet(xml, [], 10, 10);
    expect(h.rows.length).toBe(3);
    expect(h.rows[2].attrs).toContain('ht="30"');
  });

  it("caps parsing at maxRows/maxCols", () => {
    const xml = `<worksheet><sheetData>
      <row r="1"><c r="A1"><v>1</v></c></row>
      <row r="2"><c r="A2"><v>2</v></c></row>
    </sheetData></worksheet>`;
    const h = hydrateSheet(xml, [], 1, 10);
    expect(h.rows.length).toBe(1);
  });
});

describe("merge coverage / anchor resolution / rowspan-colspan", () => {
  const xml = `<worksheet><sheetData>
    <row r="1"><c r="A1" t="inlineStr"><is><t>hi</t></is></c></row>
  </sheetData><mergeCells count="1"><mergeCell ref="A1:B2"/></mergeCells></worksheet>`;
  const h = hydrateSheet(xml, [], 5, 5);
  const sheet = {
    rows: h.rows.length ? h.rows : [blankRow(2), blankRow(2)],
    merges: h.merges,
    colCount: 2,
  };

  it("parses the merge range correctly", () => {
    expect(h.merges).toEqual([{ r1: 0, c1: 0, r2: 1, c2: 1 }]);
  });

  it("anchor cell reports the full span", () => {
    const { anchors } = mergeCoverage(sheet);
    expect(anchors.get("0,0")).toEqual({ rowSpan: 2, colSpan: 2 });
  });

  it("marks the other 3 cells of the merge as covered", () => {
    const { covered } = mergeCoverage(sheet);
    expect(covered.has("0,1")).toBe(true);
    expect(covered.has("1,0")).toBe(true);
    expect(covered.has("1,1")).toBe(true);
  });

  it("resolves a covered cell's anchor back to the top-left", () => {
    expect(mergeAnchorOf(sheet, 1, 1)).toEqual({ r: 0, c: 0 });
  });
});

describe("structural row/column insert & delete", () => {
  it("inserting a row before a merge shifts it down and preserves content", () => {
    const sheet = {
      rows: [blankRow(3), blankRow(3), blankRow(3), blankRow(3)],
      merges: [{ r1: 1, c1: 0, r2: 2, c2: 1 }],
      colCount: 3,
    };
    sheet.rows[1].cells[0] = { v: "X", type: "text", formula: null, styleAttrs: "" };
    insertRow(sheet, 0);
    expect(sheet.merges[0]).toEqual({ r1: 2, c1: 0, r2: 3, c2: 1 });
    expect(sheet.rows.length).toBe(5);
    expect(sheet.rows[2].cells[0].v).toBe("X");
  });

  it("deleting the top row of a 2-row merge shrinks it to a trivial 1-cell merge and drops it", () => {
    const sheet = {
      rows: [blankRow(2), blankRow(2), blankRow(2)],
      merges: [{ r1: 0, c1: 0, r2: 1, c2: 0 }],
      colCount: 2,
    };
    const ok = deleteRow(sheet, 0);
    expect(ok).toBe(true);
    expect(sheet.merges).toEqual([]);
    expect(sheet.rows.length).toBe(2);
  });

  it("refuses to delete the only remaining row", () => {
    const sheet = { rows: [blankRow(1)], merges: [], colCount: 1 };
    expect(deleteRow(sheet, 0)).toBe(false);
    expect(sheet.rows.length).toBe(1);
  });

  it("inserting a column shifts later cells right and leaves a blank at the insertion point", () => {
    const sheet = {
      rows: [
        {
          attrs: "",
          cells: [
            { v: "A", type: "text", formula: null, styleAttrs: "" },
            { v: "B", type: "text", formula: null, styleAttrs: "" },
          ],
        },
      ],
      merges: [],
      colCount: 2,
    };
    insertCol(sheet, 1);
    expect(sheet.rows[0].cells[1].v).toBe("");
    expect(sheet.rows[0].cells[2].v).toBe("B");
    expect(sheet.colCount).toBe(3);
  });

  it("deleting a column removes it and shifts later cells back", () => {
    const sheet = {
      rows: [
        {
          attrs: "",
          cells: [
            { v: "A", type: "text", formula: null, styleAttrs: "" },
            { v: "", type: "empty", formula: null, styleAttrs: "" },
            { v: "B", type: "text", formula: null, styleAttrs: "" },
          ],
        },
      ],
      merges: [],
      colCount: 3,
    };
    deleteCol(sheet, 1);
    expect(sheet.rows[0].cells[1].v).toBe("B");
    expect(sheet.colCount).toBe(2);
  });
});

describe("serializeSheetXml round-trip", () => {
  it("preserves style on an edited cell and re-hydrates to the same value", () => {
    const xml = `<?xml version="1.0"?><worksheet xmlns="ns"><sheetData>
      <row r="1"><c r="A1" s="5" t="s"><v>0</v></c></row>
    </sheetData></worksheet>`;
    const h = hydrateSheet(xml, ["orig"], 10, 10);
    const sheet = { rows: h.rows, merges: h.merges, colCount: h.colCount };
    sheet.rows[0].cells[0] = {
      v: "edited",
      type: "text",
      formula: null,
      styleAttrs: h.rows[0].cells[0].styleAttrs,
    };
    const out = serializeSheetXml(xml, sheet);
    expect(out).toContain('<c r="A1" s="5" t="inlineStr">');
    expect(out).toContain("edited");
    const reHydrated = hydrateSheet(out, [], 10, 10);
    expect(reHydrated.rows[0].cells[0].v).toBe("edited");
  });
});

describe("patchMergeCells: schema-valid insertion position", () => {
  it("inserts <mergeCells> after </sheetData> and before <pageMargins>", () => {
    const xml = `<worksheet><sheetData><row r="1"><c r="A1"><v>1</v></c></row></sheetData><pageMargins left="0.7"/></worksheet>`;
    const out = patchMergeCells(xml, [{ r1: 0, c1: 0, r2: 0, c2: 1 }]);
    expect(out.indexOf("<mergeCells")).toBeLessThan(out.indexOf("<pageMargins"));
    expect(out.indexOf("</sheetData>")).toBeLessThan(out.indexOf("<mergeCells"));
  });

  it("removes the block entirely when there are no merges left", () => {
    const xml = `<worksheet><sheetData></sheetData><mergeCells count="1"><mergeCell ref="A1:B1"/></mergeCells></worksheet>`;
    expect(patchMergeCells(xml, [])).not.toContain("mergeCells");
  });
});

describe("classifyEdit", () => {
  it("classifies whitespace-only input as empty, not the number 0", () => {
    expect(classifyEdit("   ", null).type).toBe("empty");
  });
  it("classifies a plain number", () => {
    expect(classifyEdit("42", null)).toMatchObject({ type: "number", v: "42" });
  });
  it("classifies TRUE/FALSE case-insensitively and normalizes to uppercase", () => {
    expect(classifyEdit("true", null)).toMatchObject({ type: "bool", v: "TRUE" });
  });
  it("keeps non-numeric punctuated text as text", () => {
    expect(classifyEdit("1,000", null).type).toBe("text");
  });
  it("preserves the old cell's styleAttrs across an edit", () => {
    expect(classifyEdit("x", { styleAttrs: ' s="7"' }).styleAttrs).toBe(' s="7"');
  });
});
