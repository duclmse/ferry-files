import { describe, it, expect } from "vitest";
import { stylesLists, rebuildStylesXml, hasBorder, styleIndexOf, applyCellFormat } from "./styles.js";

const XF_RE = /^<xf\b[^>]*\/>$|^<xf\b[^>]*>[\s\S]*<\/xf>$/;

describe("bold/italic/color/fill toggling", () => {
  function freshStyles() {
    return `<styleSheet>
      <fonts count="1"><font><sz val="11"/><name val="Calibri"/></font></fonts>
      <fills count="1"><fill><patternFill patternType="none"/></fill></fills>
      <cellXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/></cellXfs>
    </styleSheet>`;
  }

  it("bold-on creates a new deduped style referencing a new font with <b/>", () => {
    const lists = stylesLists(freshStyles());
    const boldAttrs = applyCellFormat(' s="0"', lists, "bold", true, null);
    const idx = styleIndexOf(boldAttrs);
    expect(idx).toBe(1);
    expect(lists.fonts[1]).toContain("<b/>");
    expect(lists.xfs[1]).toContain('fontId="1"');
    expect(lists.xfs[1]).toContain('applyFont="1"');
  });

  it("applying the same bold op twice dedups to the same style index", () => {
    const lists = stylesLists(freshStyles());
    const first = applyCellFormat(' s="0"', lists, "bold", true, null);
    const second = applyCellFormat(' s="0"', lists, "bold", true, null);
    expect(second).toBe(first);
    expect(lists.fonts.length).toBe(2);
    expect(lists.xfs.length).toBe(2);
  });

  it("un-bolding produces a font without <b/>", () => {
    const lists = stylesLists(freshStyles());
    const boldAttrs = applyCellFormat(' s="0"', lists, "bold", true, null);
    const unboldAttrs = applyCellFormat(boldAttrs, lists, "bold", false, null);
    const unboldIdx = styleIndexOf(unboldAttrs);
    const fontId = +(lists.xfs[unboldIdx].match(/fontId="(\d+)"/)[1]);
    expect(lists.fonts[fontId]).not.toContain("<b/>");
  });

  it("applies text color as rgb", () => {
    const lists = stylesLists(freshStyles());
    const attrs = applyCellFormat(' s="0"', lists, "color", true, "#FF0000");
    const idx = styleIndexOf(attrs);
    const fontId = +(lists.xfs[idx].match(/fontId="(\d+)"/)[1]);
    expect(lists.fonts[fontId]).toContain('rgb="FFFF0000"');
  });

  it("applies fill color as a solid pattern fill", () => {
    const lists = stylesLists(freshStyles());
    const attrs = applyCellFormat(' s="0"', lists, "fill", true, "#00ff00");
    const idx = styleIndexOf(attrs);
    const fillId = +(lists.xfs[idx].match(/fillId="(\d+)"/)[1]);
    expect(lists.fills[fillId]).toContain('rgb="FF00FF00"');
    expect(lists.fills[fillId]).toContain('patternType="solid"');
  });

  it("rebuilds styles.xml with updated counts and re-parses identically", () => {
    const lists = stylesLists(freshStyles());
    applyCellFormat(' s="0"', lists, "bold", true, null);
    const rebuilt = rebuildStylesXml(freshStyles(), lists);
    expect(rebuilt).toMatch(new RegExp(`<fonts count="${lists.fonts.length}"`));
    expect(stylesLists(rebuilt).fonts.length).toBe(lists.fonts.length);
  });
});

describe("border toggle", () => {
  function freshStyles() {
    return `<styleSheet>
      <fonts count="1"><font><sz val="11"/></font></fonts>
      <fills count="1"><fill><patternFill patternType="none"/></fill></fills>
      <borders count="1"><border><left/><right/><top/><bottom/><diagonal/></border></borders>
      <cellXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/></cellXfs>
    </styleSheet>`;
  }

  it("border-on produces a well-formed xf with a thin left border", () => {
    const lists = stylesLists(freshStyles());
    const onAttrs = applyCellFormat(' s="0"', lists, "border", true, null);
    const onIdx = styleIndexOf(onAttrs);
    expect(XF_RE.test(lists.xfs[onIdx])).toBe(true);
    const borderId = +(lists.xfs[onIdx].match(/borderId="(\d+)"/)[1]);
    expect(hasBorder(lists.borders[borderId])).toBe(true);
    expect(lists.xfs[onIdx]).toContain('applyBorder="1"');
  });

  it("border-off removes the left style", () => {
    const lists = stylesLists(freshStyles());
    const onAttrs = applyCellFormat(' s="0"', lists, "border", true, null);
    const offAttrs = applyCellFormat(onAttrs, lists, "border", false, null);
    const offIdx = styleIndexOf(offAttrs);
    const borderId = +(lists.xfs[offIdx].match(/borderId="(\d+)"/)[1]);
    expect(hasBorder(lists.borders[borderId])).toBe(false);
  });

  it("rebuild produces a well-formed <borders> block with the right count", () => {
    const lists = stylesLists(freshStyles());
    applyCellFormat(' s="0"', lists, "border", true, null);
    const rebuilt = rebuildStylesXml(freshStyles(), lists);
    expect(rebuilt).toMatch(new RegExp(`<borders count="${lists.borders.length}"`));
    expect(lists.xfs.every((x) => XF_RE.test(x))).toBe(true);
  });

  it("inserts a missing <borders> block on rebuild rather than silently dropping it", () => {
    // styleSheet with NO <borders> element at all (unusual but schema-legal).
    const noBorders = `<styleSheet>
      <fonts count="1"><font><sz val="11"/></font></fonts>
      <fills count="1"><fill/></fills>
      <cellXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/></cellXfs>
    </styleSheet>`;
    const lists = stylesLists(noBorders);
    expect(lists.borders.length).toBe(0);
    applyCellFormat(' s="0"', lists, "border", true, null);
    expect(lists.borders.length).toBe(1);
    const rebuilt = rebuildStylesXml(noBorders, lists);
    expect(rebuilt).toMatch(/<borders count="1">/);
    expect(rebuilt.indexOf("<borders")).toBeLessThan(rebuilt.indexOf("<cellXfs"));
    expect(stylesLists(rebuilt).borders.length).toBe(1);
  });
});

describe("alignment: horizontal + wrap", () => {
  function freshStyles() {
    return `<styleSheet>
      <fonts count="1"><font><sz val="11"/></font></fonts>
      <fills count="1"><fill/></fills>
      <borders count="1"><border><left/><right/><top/><bottom/><diagonal/></border></borders>
      <cellXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/></cellXfs>
    </styleSheet>`;
  }

  it("align-center sets horizontal=center on a well-formed xf", () => {
    const lists = stylesLists(freshStyles());
    const attrs = applyCellFormat(' s="0"', lists, "align-center", true, null);
    const idx = styleIndexOf(attrs);
    expect(XF_RE.test(lists.xfs[idx])).toBe(true);
    expect(lists.xfs[idx]).toContain('horizontal="center"');
    expect(lists.xfs[idx]).toContain('applyAlignment="1"');
  });

  it("adding wrap on top of an existing alignment preserves horizontal", () => {
    const lists = stylesLists(freshStyles());
    const centerAttrs = applyCellFormat(' s="0"', lists, "align-center", true, null);
    const wrapAttrs = applyCellFormat(centerAttrs, lists, "wrap", true, null);
    const idx = styleIndexOf(wrapAttrs);
    expect(XF_RE.test(lists.xfs[idx])).toBe(true);
    expect(lists.xfs[idx]).toContain('wrapText="1"');
    expect(lists.xfs[idx]).toContain('horizontal="center"');
  });

  it("removing wrap preserves horizontal and drops wrapText", () => {
    const lists = stylesLists(freshStyles());
    const centerAttrs = applyCellFormat(' s="0"', lists, "align-center", true, null);
    const wrapAttrs = applyCellFormat(centerAttrs, lists, "wrap", true, null);
    const unwrapAttrs = applyCellFormat(wrapAttrs, lists, "wrap", false, null);
    const idx = styleIndexOf(unwrapAttrs);
    expect(lists.xfs[idx]).not.toMatch(/wrapText=/);
    expect(lists.xfs[idx]).toContain('horizontal="center"');
  });

  it("switching horizontal alignment preserves an already-set wrap", () => {
    const lists = stylesLists(freshStyles());
    const centerAttrs = applyCellFormat(' s="0"', lists, "align-center", true, null);
    const wrapAttrs = applyCellFormat(centerAttrs, lists, "wrap", true, null);
    const rightAttrs = applyCellFormat(wrapAttrs, lists, "align-right", true, null);
    const idx = styleIndexOf(rightAttrs);
    expect(lists.xfs[idx]).toContain('horizontal="right"');
    expect(lists.xfs[idx]).toContain('wrapText="1"');
  });

  it("handles alignment on a bare self-closing <xf/> with no existing attributes", () => {
    const lists = { fonts: ["<font></font>"], fills: ["<fill/>"], borders: ["<border><left/><right/><top/><bottom/><diagonal/></border>"], xfs: ["<xf/>"] };
    const attrs = applyCellFormat("", lists, "align-left", true, null);
    const idx = styleIndexOf(attrs);
    expect(XF_RE.test(lists.xfs[idx])).toBe(true);
    expect(lists.xfs[idx]).toContain('horizontal="left"');
  });

  it("rebuild produces xfs that all re-parse identically", () => {
    const lists = stylesLists(freshStyles());
    const centerAttrs = applyCellFormat(' s="0"', lists, "align-center", true, null);
    applyCellFormat(centerAttrs, lists, "wrap", true, null);
    const rebuilt = rebuildStylesXml(freshStyles(), lists);
    expect(lists.xfs.every((x) => XF_RE.test(x))).toBe(true);
    expect(stylesLists(rebuilt).xfs.length).toBe(lists.xfs.length);
  });
});

// Regression: self-closing <xf/> immediately followed by an open-form <xf>...</xf> must
// parse as two separate entries, not merge into one. Real Excel files commonly mix
// self-closing xfs with xfs that have an <alignment>/<protection> child, back-to-back —
// an earlier version of the xfs regex used a shared-prefix alternation
// ("<xf\b[^>]*(?:/>|>...)") that silently merged adjacent entries in exactly this case.
describe("regression: adjacent self-closing + open-form <xf> entries", () => {
  it("parses three back-to-back xf entries (self-closing, open-form, self-closing) separately", () => {
    const xfsXml =
      '<xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/>' +
      '<xf applyAlignment="1" numFmtId="0" fontId="1" fillId="0" borderId="0" xfId="0"><alignment horizontal="center"/></xf>' +
      '<xf numFmtId="0" fontId="0" fillId="2" borderId="0" xfId="0"/>';
    const stylesXml = `<styleSheet><fonts count="1"><font/></fonts><fills count="1"><fill/></fills><borders count="1"><border/></borders><cellXfs count="3">${xfsXml}</cellXfs></styleSheet>`;
    const lists = stylesLists(stylesXml);
    expect(lists.xfs.length).toBe(3);
    expect(lists.xfs[0]).toBe('<xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/>');
    expect(lists.xfs[1]).toMatch(/fontId="1"/);
    expect(lists.xfs[1]).not.toContain('fillId="2"');
    expect(lists.xfs[2]).toBe('<xf numFmtId="0" fontId="0" fillId="2" borderId="0" xfId="0"/>');
  });
});
