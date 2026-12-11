// Sheet data model: hydration from raw worksheet XML into a dense grid, structural
// row/column edits, merged-cell bookkeeping, and serialization back to worksheet XML.
// Cell shape: { v, type: "text"|"number"|"bool"|"error"|"empty", formula, styleAttrs }

import { escHtml, unescXml } from "../../utils/xml.js";

export const MAX_ROWS_STEP = 10000; // pragmatic ceiling — see note in preview-xlsx.js
export const MAX_COLS = 500;

export const EMPTY_SHEET_XML =
  '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n' +
  '<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" ' +
  'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">' +
  "<sheetData/></worksheet>";

export function colIdx(col) {
  let n = 0;
  for (const c of col) n = n * 26 + c.charCodeAt(0) - 64;
  return n - 1;
}

export function colLabel(idx) {
  let s = "";
  for (let n = idx + 1; n > 0; n = Math.floor((n - 1) / 26))
    s = String.fromCharCode(64 + (((n - 1) % 26) + 1)) + s;
  return s;
}

export function parseStrings(xml) {
  if (!xml) return [];
  return [...xml.matchAll(/<si>([\s\S]*?)<\/si>/g)].map((si) =>
    [...si[1].matchAll(/<t[^>]*>([^<]*)<\/t>/g)].map((t) => unescXml(t[1])).join("")
  );
}

export function blankCell() {
  return { v: "", type: "empty", formula: null, styleAttrs: "" };
}

export function blankRow(colCount) {
  return { attrs: "", cells: Array.from({ length: colCount }, blankCell) };
}

// Turn user input (typed, or pasted from the clipboard) into cell metadata: number /
// TRUE|FALSE / text. Editing a formula cell always replaces it with a literal value —
// recalculation isn't attempted.
export function classifyEdit(raw, oldMeta) {
  const styleAttrs = oldMeta?.styleAttrs ?? "";
  const trimmed = raw.trim();
  if (trimmed === "") return { v: "", type: "empty", formula: null, styleAttrs };
  const upper = trimmed.toUpperCase();
  if (upper === "TRUE" || upper === "FALSE") return { v: upper, type: "bool", formula: null, styleAttrs };
  if (!isNaN(trimmed)) return { v: trimmed, type: "number", formula: null, styleAttrs };
  return { v: raw, type: "text", formula: null, styleAttrs };
}

export function parseCellMeta(cAttrs, cInner, strings) {
  const t = cAttrs.match(/\bt="([^"]*)"/)?.[1] ?? "";
  // cAttrs holds every attribute on <c> (the r="A1" ref is re-derived at serialize time
  // from array position, not stored) — strip both r= and t= to leave only style attrs.
  const styleAttrs = cAttrs.replace(/\s*\bt="[^"]*"/, "").replace(/\s*\br="[A-Z]+\d+"/, "");
  const v = cInner.match(/<v>([^<]*)<\/v>/)?.[1] ?? "";
  const fRaw = cInner.match(/<f[^>]*>([^<]+)<\/f>/)?.[1] ?? null;
  const it = cInner.match(/<is>([\s\S]*?)<\/is>/)?.[1];

  let display, type;
  if (t === "s") {
    display = strings[+v] ?? "";
    type = "text";
  } else if (t === "b") {
    display = v === "1" ? "TRUE" : "FALSE";
    type = "bool";
  } else if (t === "e") {
    display = v;
    type = "error";
  } else if (t === "str") {
    display = unescXml(v);
    type = "text";
  } else if (it != null) {
    display = [...it.matchAll(/<t[^>]*>([^<]*)<\/t>/g)].map((m) => unescXml(m[1])).join("");
    type = "text";
  } else {
    display = v;
    type = v === "" ? "empty" : "number";
  }

  return { v: display, type, formula: fRaw ? unescXml(fRaw) : null, styleAttrs };
}

// Parse raw sheet XML into a dense grid. Handles both open (`<row>...</row>`) and
// self-closing (`<row/>`) rows/cells — self-closing cells (blank but styled) were
// previously invisible to the parser and lost their style on any edit.
export function hydrateSheet(xml, strings, maxRows, maxCols) {
  const rowRe = /<row\b([^>]*)\/>|<row\b([^>]*)>([\s\S]*?)<\/row>/g;
  const rowsByNum = new Map();
  let m;
  while ((m = rowRe.exec(xml))) {
    const attrs = m[1] ?? m[2];
    const inner = m[3] ?? "";
    const rNum = +(attrs.match(/\br="(\d+)"/)?.[1] ?? 0);
    if (!rNum || rNum > maxRows) continue;
    const cells = new Map();
    const cellRe = /<c\b([^>]*)\/>|<c\b([^>]*)>([\s\S]*?)<\/c>/g;
    let cm;
    while ((cm = cellRe.exec(inner))) {
      const cAttrs = cm[1] ?? cm[2];
      const cInner = cm[3] ?? "";
      const ref = cAttrs.match(/\br="([A-Z]+)\d+"/)?.[1];
      if (!ref) continue;
      const ci = colIdx(ref);
      if (ci >= maxCols) continue;
      cells.set(ci, parseCellMeta(cAttrs, cInner, strings));
    }
    rowsByNum.set(rNum, { attrs: attrs.replace(/\br="\d+"\s*/, "").trim(), cells });
  }

  const rawMerges = parseMergeCells(xml);

  // A merge can extend past the last row/column that actually has a <row>/<c> element in
  // the source (e.g. a merged region with no content past its anchor cell) — the grid
  // still needs to be big enough to hold it, or the anchor's rowspan/colspan would
  // reference cells that don't exist. Bounded by maxRows/maxCols like everything else.
  let maxR = Math.max(0, ...rowsByNum.keys());
  for (const mg of rawMerges) maxR = Math.max(maxR, mg.r2 + 1);
  maxR = Math.min(maxR, maxRows);

  let maxC = 0;
  for (const row of rowsByNum.values()) for (const ci of row.cells.keys()) maxC = Math.max(maxC, ci + 1);
  for (const mg of rawMerges) maxC = Math.max(maxC, mg.c2 + 1);
  maxC = Math.max(1, Math.min(maxC, maxCols));

  // Drop merges that start outside the grid entirely; clip ones that only extend past it
  // (e.g. beyond the current "Load more" row cap) so they never reference an out-of-range cell.
  const merges = rawMerges
    .filter((mg) => mg.r1 < maxR && mg.c1 < maxC)
    .map((mg) => ({ r1: mg.r1, c1: mg.c1, r2: Math.min(mg.r2, maxR - 1), c2: Math.min(mg.c2, maxC - 1) }));

  const rows = [];
  for (let r = 0; r < maxR; r++) {
    const src = rowsByNum.get(r + 1);
    const cells = Array.from({ length: maxC }, (_, c) => src?.cells.get(c) ?? blankCell());
    rows.push({ attrs: src?.attrs ?? "", cells });
  }

  return { rows, colCount: maxC, merges };
}

// Extend an already-hydrated sheet with additional rows from the same raw XML
// (used by "Load more"). Only safe when no structural edit has happened yet —
// row identity by position is otherwise no longer guaranteed to match the source XML.
export function loadMoreRows(sheet, xml, strings, newMaxRows) {
  const hydrated = hydrateSheet(xml, strings, newMaxRows, MAX_COLS);
  const oldLen = sheet.rows.length;
  if (hydrated.colCount > sheet.colCount) {
    const grow = hydrated.colCount - sheet.colCount;
    for (const row of sheet.rows) for (let i = 0; i < grow; i++) row.cells.push(blankCell());
    sheet.colCount = hydrated.colCount;
  }
  const newRows = hydrated.rows.slice(oldLen).map((row) => ({
    attrs: row.attrs,
    cells:
      row.cells.length < sheet.colCount
        ? [...row.cells, ...Array.from({ length: sheet.colCount - row.cells.length }, blankCell)]
        : row.cells,
  }));
  sheet.rows.push(...newRows);
  for (const mg of hydrated.merges) if (mg.r1 >= oldLen) sheet.merges.push(mg);
  sheet.maxRows = newMaxRows;
}

// Build a <c> element for a cell, or null when it should be omitted (blank cell).
export function cellXml(ref, meta) {
  if (!meta || meta.type === "empty" || meta.v === "") return null;
  const style = meta.styleAttrs || "";
  if (meta.type === "bool") {
    return `<c r="${ref}"${style} t="b"><v>${meta.v === "TRUE" ? 1 : 0}</v></c>`;
  }
  if (meta.type === "number") {
    return `<c r="${ref}"${style}><v>${escHtml(meta.v)}</v></c>`;
  }
  // text / error / anything else the user typed → inline string (no sharedStrings edits needed)
  return `<c r="${ref}"${style} t="inlineStr"><is><t xml:space="preserve">${escHtml(meta.v)}</t></is></c>`;
}

// ── Merged cells ─────────────────────────────────────────────────────────────

export function parseMergeCells(xml) {
  const block = xml.match(/<mergeCells\b[^>]*>([\s\S]*?)<\/mergeCells>/);
  if (!block) return [];
  const out = [];
  for (const m of block[1].matchAll(/<mergeCell\s+ref="([^"]+)"/g)) {
    const [a, b] = m[1].split(":");
    if (!a || !b) continue;
    const pa = a.match(/^([A-Z]+)(\d+)$/);
    const pb = b.match(/^([A-Z]+)(\d+)$/);
    if (!pa || !pb) continue;
    out.push({ r1: +pa[2] - 1, c1: colIdx(pa[1]), r2: +pb[2] - 1, c2: colIdx(pb[1]) });
  }
  return out;
}

// Remove any existing <mergeCells> block and, if there are merges, reinsert a fresh one
// in a schema-valid position (must follow <sheetData> and precede several optional siblings).
export function patchMergeCells(xml, merges) {
  xml = xml.replace(/<mergeCells\b[^>]*>[\s\S]*?<\/mergeCells>|<mergeCells\b[^>]*\/>/, "");
  if (!merges.length) return xml;
  const block = `<mergeCells count="${merges.length}">${merges
    .map((m) => `<mergeCell ref="${colLabel(m.c1)}${m.r1 + 1}:${colLabel(m.c2)}${m.r2 + 1}"/>`)
    .join("")}</mergeCells>`;
  const afterTags = [
    "phoneticPr", "conditionalFormatting", "dataValidations", "hyperlinks", "printOptions",
    "pageMargins", "pageSetup", "headerFooter", "rowBreaks", "colBreaks", "customProperties",
    "cellWatches", "ignoredErrors", "smartTags", "drawing", "legacyDrawing", "legacyDrawingHF",
    "picture", "oleObjects", "controls", "webPublishItems", "tableParts", "extLst",
  ];
  for (const tag of afterTags) {
    const m = xml.match(new RegExp(`<${tag}\\b`));
    if (m) return xml.slice(0, m.index) + block + xml.slice(m.index);
  }
  const endIdx = xml.indexOf("</worksheet>");
  return endIdx === -1 ? xml + block : xml.slice(0, endIdx) + block + xml.slice(endIdx);
}

// Shift/expand/shrink merges around a row insert (delta=+1) or delete (delta=-1) at `at`.
export function shiftMergesForRowOp(merges, at, delta) {
  const out = [];
  for (const { r1: r10, c1, r2: r20, c2 } of merges) {
    let r1 = r10, r2 = r20;
    if (delta > 0) {
      if (at <= r1) { r1 += 1; r2 += 1; }
      else if (at <= r2) { r2 += 1; }
    } else {
      if (at < r1) { r1 -= 1; r2 -= 1; }
      else if (at <= r2) { r2 -= 1; }
    }
    if (r2 >= r1 && !(r1 === r2 && c1 === c2)) out.push({ r1, c1, r2, c2 });
  }
  return out;
}

export function shiftMergesForColOp(merges, at, delta) {
  const out = [];
  for (const { r1, c1: c10, r2, c2: c20 } of merges) {
    let c1 = c10, c2 = c20;
    if (delta > 0) {
      if (at <= c1) { c1 += 1; c2 += 1; }
      else if (at <= c2) { c2 += 1; }
    } else {
      if (at < c1) { c1 -= 1; c2 -= 1; }
      else if (at <= c2) { c2 -= 1; }
    }
    if (c2 >= c1 && !(r1 === r2 && c1 === c2)) out.push({ r1, c1, r2, c2 });
  }
  return out;
}

// ── Structural row/column edits (pure array ops — cell refs are derived at serialize
// time from array position, so no reference-renumbering bookkeeping is needed here) ──

export function insertRow(sheet, at) {
  sheet.rows.splice(at, 0, blankRow(sheet.colCount));
  sheet.merges = shiftMergesForRowOp(sheet.merges, at, +1);
}

export function deleteRow(sheet, at) {
  if (sheet.rows.length <= 1) return false;
  sheet.rows.splice(at, 1);
  sheet.merges = shiftMergesForRowOp(sheet.merges, at, -1);
  return true;
}

export function insertCol(sheet, at) {
  for (const row of sheet.rows) row.cells.splice(at, 0, blankCell());
  sheet.colCount += 1;
  sheet.merges = shiftMergesForColOp(sheet.merges, at, +1);
}

export function deleteCol(sheet, at) {
  if (sheet.colCount <= 1) return false;
  for (const row of sheet.rows) row.cells.splice(at, 1);
  sheet.colCount -= 1;
  sheet.merges = shiftMergesForColOp(sheet.merges, at, -1);
  return true;
}

// anchors: Map<"r,c", {rowSpan,colSpan}> for merge top-left cells; covered: Set<"r,c"> for the rest.
export function mergeCoverage(sheet) {
  const anchors = new Map();
  const covered = new Set();
  for (const { r1, c1, r2, c2 } of sheet.merges) {
    anchors.set(`${r1},${c1}`, { rowSpan: r2 - r1 + 1, colSpan: c2 - c1 + 1 });
    for (let r = r1; r <= r2; r++) for (let c = c1; c <= c2; c++) if (r !== r1 || c !== c1) covered.add(`${r},${c}`);
  }
  return { anchors, covered };
}

export function mergeAnchorOf(sheet, r, c) {
  for (const { r1, c1, r2, c2 } of sheet.merges) {
    if (r >= r1 && r <= r2 && c >= c1 && c <= c2) return { r: r1, c: c1 };
  }
  return { r, c };
}

export function serializeSheetXml(xml, sheet) {
  const sdMatch = xml.match(/<sheetData(\s[^>]*)?>([\s\S]*?)<\/sheetData>/);
  if (!sdMatch) return xml;
  const rowsXml = sheet.rows
    .map((row, ri) => {
      const cellsXml = row.cells.map((meta, ci) => cellXml(colLabel(ci) + (ri + 1), meta)).filter(Boolean).join("");
      if (!cellsXml && !row.attrs) return "";
      return `<row r="${ri + 1}"${row.attrs ? " " + row.attrs : ""}>${cellsXml}</row>`;
    })
    .filter(Boolean)
    .join("");
  const out = xml.slice(0, sdMatch.index) + `<sheetData${sdMatch[1] || ""}>${rowsXml}</sheetData>` + xml.slice(sdMatch.index + sdMatch[0].length);
  return patchMergeCells(out, sheet.merges);
}
