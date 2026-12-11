import { describe, it, expect } from "vitest";
import { blankRow, hydrateSheet } from "./model.js";
import { renderTable } from "./render.js";

describe("renderTable: merged cells", () => {
  const xml = `<worksheet><sheetData>
    <row r="1"><c r="A1" t="inlineStr"><is><t>hi</t></is></c></row>
  </sheetData><mergeCells count="1"><mergeCell ref="A1:B2"/></mergeCells></worksheet>`;
  const h = hydrateSheet(xml, [], 5, 5);
  const sheet = { rows: h.rows.length ? h.rows : [blankRow(2), blankRow(2)], merges: h.merges, colCount: 2 };
  const out = renderTable(sheet, null);

  it("gives the anchor cell rowspan and colspan covering the whole merge", () => {
    expect(out).toMatch(/data-row="0" data-col="0" rowspan="2" colspan="2"/);
  });

  it("does not render separate <td> elements for the cells the merge covers", () => {
    expect(out).not.toMatch(/data-row="0" data-col="1"/);
    expect(out).not.toMatch(/data-row="1" data-col="0"/);
    expect(out).not.toMatch(/data-row="1" data-col="1"/);
  });

  it("still renders a row-number gutter cell for every row", () => {
    expect(out).toContain('<th class="fcp-xlsx-rowhead" data-row="0">1</th>');
    expect(out).toContain('<th class="fcp-xlsx-rowhead" data-row="1">2</th>');
  });
});

describe("renderTable: empty sheet fallback", () => {
  it("shows an empty-sheet message instead of an empty table", () => {
    const out = renderTable({ rows: [], merges: [], colCount: 0 }, null);
    expect(out).toContain("Empty sheet");
  });
});
