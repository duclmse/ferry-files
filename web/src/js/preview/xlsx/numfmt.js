// Number/date format display (read-only — reads numFmtId, doesn't let users edit it).
// Excel's format-code language is effectively its own mini DSL; this covers the common
// real-world cases (dates/times, percent, thousands separators, fixed decimals, simple
// currency/literal prefixes-suffixes, and the 4-section positive;negative;zero;text form)
// rather than 100% fidelity with every exotic pattern.

import { unescXml } from "../../utils/xml.js";
import { stylesLists, styleIndexOf } from "./styles.js";

export const BUILTIN_NUMFMTS = {
  0: "General",
  1: "0",
  2: "0.00",
  3: "#,##0",
  4: "#,##0.00",
  9: "0%",
  10: "0.00%",
  11: "0.00E+00",
  12: "# ?/?",
  13: "# ??/??",
  14: "mm-dd-yy",
  15: "d-mmm-yy",
  16: "d-mmm",
  17: "mmm-yy",
  18: "h:mm AM/PM",
  19: "h:mm:ss AM/PM",
  20: "h:mm",
  21: "h:mm:ss",
  22: "m/d/yy h:mm",
  37: "#,##0;(#,##0)",
  38: "#,##0;[Red](#,##0)",
  39: "#,##0.00;(#,##0.00)",
  40: "#,##0.00;[Red](#,##0.00)",
  45: "mm:ss",
  46: "[h]:mm:ss",
  47: "mmss.0",
  48: "##0.0E+0",
  49: "@",
};

export function parseNumFmts(stylesXml) {
  const map = {};
  const block = stylesXml.match(/<numFmts\b[^>]*>([\s\S]*?)<\/numFmts>/);
  if (block) {
    for (const m of block[1].matchAll(/<numFmt\s+numFmtId="(\d+)"\s+formatCode="([^"]*)"/g)) {
      map[+m[1]] = unescXml(m[2]);
    }
  }
  return map;
}

export function numFmtIdOfXf(xfXml) {
  return +(xfXml?.match(/\bnumFmtId="(\d+)"/)?.[1] ?? 0);
}

export function formatCodeFor(numFmtId, customFmts) {
  if (customFmts[numFmtId] != null) return customFmts[numFmtId];
  if (BUILTIN_NUMFMTS[numFmtId] != null) return BUILTIN_NUMFMTS[numFmtId];
  return "General";
}

// { xfs, numFmts } bundle used at render time to look up a cell's format code.
export function buildFmtCtx(stylesXml) {
  if (stylesXml == null) return null;
  return { xfs: stylesLists(stylesXml).xfs, numFmts: parseNumFmts(stylesXml) };
}

export function isDateFormatCode(code) {
  if (code === "General" || code === "@") return false;
  const stripped = code.replace(/"[^"]*"/g, "").replace(/\[[^\]]*\]/g, "");
  return /[ymdhs]/i.test(stripped);
}

// Excel's day-0 is (fictitiously) Dec 31 1899; 25569 is the day-count offset to the Unix
// epoch. Dates before Mar 1 1900 are off by a day due to Excel's fake 1900 leap day —
// not corrected here, matching how most lightweight xlsx readers handle it.
export function excelSerialToDate(serial) {
  return new Date(Math.round((serial - 25569) * 86400 * 1000));
}

// 'm' is ambiguous between "month" and "minute" — minute when adjacent to an h/s run.
function mIsMinuteContext(code, pos, len) {
  let j = pos - 1;
  while (j >= 0 && !/[a-zA-Z]/.test(code[j])) j--;
  if (j >= 0 && code[j].toLowerCase() === "h") return true;
  let k = pos + len;
  while (k < code.length && !/[a-zA-Z]/.test(code[k])) k++;
  return k < code.length && code[k].toLowerCase() === "s";
}

const MONTH_NAMES = [
  "January",
  "February",
  "March",
  "April",
  "May",
  "June",
  "July",
  "August",
  "September",
  "October",
  "November",
  "December",
];
const DAY_NAMES = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

export function formatDateCode(serial, code) {
  const date = excelSerialToDate(serial);
  const Y = date.getUTCFullYear(),
    Mo = date.getUTCMonth() + 1,
    D = date.getUTCDate();
  const H = date.getUTCHours(),
    Mi = date.getUTCMinutes(),
    S = date.getUTCSeconds();
  const hasAmPm = /am\/pm/i.test(code);
  const h12 = H % 12 === 0 ? 12 : H % 12;
  const pad = (n) => String(n).padStart(2, "0");

  let out = "",
    i = 0;
  while (i < code.length) {
    const ch = code[i];
    if (ch === '"') {
      const end = code.indexOf('"', i + 1);
      out += end === -1 ? code.slice(i + 1) : code.slice(i + 1, end);
      i = end === -1 ? code.length : end + 1;
      continue;
    }
    if (ch === "[") {
      const end = code.indexOf("]", i);
      i = end === -1 ? code.length : end + 1;
      continue;
    }
    if (/^am\/pm/i.test(code.slice(i))) {
      out += H >= 12 ? "PM" : "AM";
      i += 5;
      continue;
    }
    const m = /^([ymdhs])\1*/i.exec(code.slice(i));
    if (m) {
      const run = m[0],
        letter = run[0].toLowerCase(),
        len = run.length;
      if (letter === "y") out += len >= 4 ? String(Y) : pad(Y % 100);
      else if (letter === "d") {
        if (len >= 4) out += DAY_NAMES[date.getUTCDay()];
        else if (len === 3) out += DAY_NAMES[date.getUTCDay()].slice(0, 3);
        else out += len >= 2 ? pad(D) : String(D);
      } else if (letter === "m") {
        if (mIsMinuteContext(code, i, len)) out += len >= 2 ? pad(Mi) : String(Mi);
        else if (len >= 4) out += MONTH_NAMES[Mo - 1];
        else if (len === 3) out += MONTH_NAMES[Mo - 1].slice(0, 3);
        else out += len >= 2 ? pad(Mo) : String(Mo);
      } else if (letter === "h")
        out += len >= 2 ? pad(hasAmPm ? h12 : H) : String(hasAmPm ? h12 : H);
      else if (letter === "s") out += len >= 2 ? pad(S) : String(S);
      i += len;
      continue;
    }
    out += ch;
    i++;
  }
  return out;
}

// Split on unquoted, unbracketed semicolons → up to 4 sections: positive;negative;zero;text.
export function splitFormatSections(code) {
  const sections = [];
  let cur = "",
    depth = 0,
    inQuote = false;
  for (const ch of code) {
    if (ch === '"') inQuote = !inQuote;
    if (!inQuote && ch === "[") depth++;
    if (!inQuote && ch === "]") depth = Math.max(0, depth - 1);
    if (!inQuote && depth === 0 && ch === ";") {
      sections.push(cur);
      cur = "";
      continue;
    }
    cur += ch;
  }
  sections.push(cur);
  return sections;
}

export function formatNumericSection(value, section, autoSign) {
  const clean = section.replace(/\[[^\]]*\]/g, "");
  const numMatch = clean.match(/[0#][0#,.]*/);
  if (!numMatch) return clean.replace(/"/g, ""); // literal-only section, e.g. a zero-format of "-"

  const isPercent = clean.includes("%");
  const v = isPercent ? value * 100 : value;

  const decMatch = clean.match(/\.(0+#*|#+)/);
  const decimals = decMatch ? (decMatch[1].match(/0/g) || []).length : 0;
  const useThousands = /,/.test(clean.replace(/"[^"]*"/g, ""));

  const prefix = clean.slice(0, numMatch.index);
  const suffix = clean.slice(numMatch.index + numMatch[0].length);

  let numStr = Math.abs(v).toFixed(decimals);
  if (useThousands) {
    const [intPart, fracPart] = numStr.split(".");
    numStr = intPart.replace(/\B(?=(\d{3})+(?!\d))/g, ",") + (fracPart ? "." + fracPart : "");
  }
  const unquote = (s) => s.replace(/"/g, "");
  const sign = autoSign && v < 0 ? "-" : "";
  return sign + unquote(prefix) + numStr + unquote(suffix);
}

export function applyNumberFormat(rawValue, formatCode) {
  if (!formatCode || formatCode === "General") return rawValue;
  if (formatCode === "@") return rawValue;
  const num = Number(rawValue);
  if (!Number.isFinite(num)) return rawValue; // not actually numeric — nothing to format

  if (isDateFormatCode(formatCode)) {
    try {
      return formatDateCode(num, formatCode);
    } catch {
      return rawValue;
    }
  }

  const sections = splitFormatSections(formatCode);
  if (num < 0 && sections[1] != null)
    return formatNumericSection(Math.abs(num), sections[1], false);
  if (num === 0 && sections[2] != null) return formatNumericSection(0, sections[2], false);
  return formatNumericSection(num, sections[0], sections.length === 1);
}

// Resolve a cell's display string, applying its numFmtId when it's a number and a
// format context is available. Non-numeric cells and cells with no styles.xml pass through.
export function displayValue(meta, fmtCtx) {
  if (meta.type !== "number" || !fmtCtx) return meta.v;
  const idx = styleIndexOf(meta.styleAttrs);
  const code = formatCodeFor(numFmtIdOfXf(fmtCtx.xfs[idx]), fmtCtx.numFmts);
  return applyNumberFormat(meta.v, code);
}
