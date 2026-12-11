import { describe, expect, it } from "vitest";
import { colLabel, sheetRows } from "./preview-xlsx.js";

describe("spreadsheet table", () => {
  it("names columns as a spreadsheet does", () => {
    expect([0, 25, 26, 701, 702].map(colLabel)).toEqual(["A", "Z", "AA", "ZZ", "AAA"]);
  });

  it("spans a merge's first cell, leaves out the rest and escapes text", () => {
    const sheet = { cols: 2, rows: [["<a>", { t: "1", r: true }], ["", "b"]] };
    const merges = new Map([["0,0", [2, 1]], ["1,0", true]]);
    const html = sheetRows(sheet, 0, 10, merges);
    expect(html).toContain('<td data-row="0" data-col="0" rowspan="2">&lt;a&gt;</td>');
    expect(html).toContain('data-col="1" style="text-align:right">1</td>');
    expect(html).not.toContain('data-row="1" data-col="0"');
  });
});
