import { describe, it, expect } from "vitest";
import { BUILTIN_NUMFMTS, applyNumberFormat, buildFmtCtx, displayValue } from "./numfmt.js";

describe("applyNumberFormat: dates", () => {
  // Serial 44927 = 2023-01-01 (verified: 1672531200000/86400000 + 25569 = 44927)
  it("formats yyyy-mm-dd", () => {
    expect(applyNumberFormat("44927", "yyyy-mm-dd")).toBe("2023-01-01");
  });
  it("formats m/d/yyyy", () => {
    expect(applyNumberFormat("44927", "m/d/yyyy")).toBe("1/1/2023");
  });
  it("formats abbreviated month mmm", () => {
    expect(applyNumberFormat("44927", "mmm d, yyyy")).toBe("Jan 1, 2023");
  });
  it("formats full month name mmmm", () => {
    expect(applyNumberFormat("44927", "mmmm yyyy")).toBe("January 2023");
  });
  it("formats weekday name dddd", () => {
    expect(applyNumberFormat("44927", "dddd")).toBe("Sunday"); // Jan 1 2023 was a Sunday
  });
  it("resolves built-in format id 14 (mm-dd-yy)", () => {
    expect(applyNumberFormat("44927", BUILTIN_NUMFMTS[14])).toBe("01-01-23");
  });
});

describe("applyNumberFormat: time-of-day and m/minute-vs-month disambiguation", () => {
  it("formats noon with AM/PM", () => {
    expect(applyNumberFormat("0.5", "h:mm AM/PM")).toBe("12:00 PM");
  });
  it("formats morning with AM/PM", () => {
    expect(applyNumberFormat("0.25", "h:mm AM/PM")).toBe("6:00 AM");
  });
  it("formats 24h time", () => {
    expect(applyNumberFormat("0.75", "hh:mm:ss")).toBe("18:00:00");
  });
  it("treats m after h as minutes", () => {
    expect(applyNumberFormat("0.5", "h:mm")).toBe("12:00");
  });
  it("treats m before s as minutes", () => {
    expect(applyNumberFormat("0.5", "mm:ss")).toBe("00:00");
  });
  it("treats standalone m as month", () => {
    expect(applyNumberFormat("44927", "m/yyyy")).toBe("1/2023");
  });
  it("disambiguates both m's in the same datetime code", () => {
    expect(applyNumberFormat("44927.5", "m/d h:mm")).toBe("1/1 12:00");
  });
});

describe("applyNumberFormat: percent / thousands / decimals / currency", () => {
  it("formats 0%", () => {
    expect(applyNumberFormat("0.15", "0%")).toBe("15%");
  });
  it("formats 0.00%", () => {
    expect(applyNumberFormat("0.1234", "0.00%")).toBe("12.34%");
  });
  it("formats thousands separator with 2 decimals", () => {
    expect(applyNumberFormat("1234567.5", "#,##0.00")).toBe("1,234,567.50");
  });
  it("formats a quoted currency prefix", () => {
    expect(applyNumberFormat("1000", '"$"#,##0.00')).toBe("$1,000.00");
  });
  it("formats a literal unquoted $ prefix", () => {
    expect(applyNumberFormat("1000", "$#,##0.00")).toBe("$1,000.00");
  });
  it("formats plain integer with no decimals", () => {
    expect(applyNumberFormat("42", "0")).toBe("42");
  });
  it("formats fixed 2 decimals", () => {
    expect(applyNumberFormat("42", "0.00")).toBe("42.00");
  });
});

describe("applyNumberFormat: multi-section positive;negative;zero;text", () => {
  it("uses the negative (parens) section", () => {
    expect(applyNumberFormat("-500", "#,##0;(#,##0)")).toBe("(500)");
  });
  it("uses the first section for positives", () => {
    expect(applyNumberFormat("500", "#,##0;(#,##0)")).toBe("500");
  });
  it("uses the third (literal) section for zero", () => {
    expect(applyNumberFormat("0", '#,##0;(#,##0);"-"')).toBe("-");
  });
  it("auto-adds a minus sign when there's no explicit negative section", () => {
    expect(applyNumberFormat("-42", "0.00")).toBe("-42.00");
  });
  it("strips [Red]-style color tags while still honoring the negative section", () => {
    expect(applyNumberFormat("-500", "#,##0;[Red](#,##0)")).toBe("(500)");
  });
});

describe("applyNumberFormat: passthrough cases", () => {
  it("passes General through unchanged", () => {
    expect(applyNumberFormat("3.14000", "General")).toBe("3.14000");
  });
  it("passes @ (text format) through unchanged", () => {
    expect(applyNumberFormat("hello", "@")).toBe("hello");
  });
  it("passes non-numeric raw values through even with a numeric format", () => {
    expect(applyNumberFormat("N/A", "0.00")).toBe("N/A");
  });
});

describe("buildFmtCtx + displayValue integration", () => {
  const stylesXml = `<styleSheet>
    <numFmts count="1"><numFmt numFmtId="164" formatCode="0.0&quot;kg&quot;"/></numFmts>
    <cellXfs count="2">
      <xf numFmtId="9" fontId="0" fillId="0" borderId="0" xfId="0"/>
      <xf numFmtId="164" fontId="0" fillId="0" borderId="0" xfId="0"/>
    </cellXfs>
  </styleSheet>`;
  const fmtCtx = buildFmtCtx(stylesXml);

  it("resolves a built-in numFmtId (percent)", () => {
    expect(displayValue({ type: "number", v: "0.5", styleAttrs: ' s="0"' }, fmtCtx)).toBe("50%");
  });
  it("resolves a custom numFmtId with a literal unit suffix", () => {
    expect(displayValue({ type: "number", v: "12.3", styleAttrs: ' s="1"' }, fmtCtx)).toBe("12.3kg");
  });
  it("ignores numFmt entirely for non-number cell types", () => {
    expect(displayValue({ type: "text", v: "0.5", styleAttrs: ' s="0"' }, fmtCtx)).toBe("0.5");
  });
  it("passes the raw value through when there's no styles.xml at all", () => {
    expect(displayValue({ type: "number", v: "0.5", styleAttrs: ' s="0"' }, null)).toBe("0.5");
  });
  it("defaults to General for a style index with no matching xf", () => {
    expect(displayValue({ type: "number", v: "3.14000", styleAttrs: ' s="99"' }, fmtCtx)).toBe("3.14000");
  });
});
