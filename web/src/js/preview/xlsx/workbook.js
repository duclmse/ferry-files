// Workbook-level (sheet list) parsing/serialization — workbook.xml, workbook.xml.rels,
// and [Content_Types].xml plumbing for listing, adding, deleting, and renaming sheets.

import { unescXml } from "../../utils/xml.js";
import { MAX_ROWS_STEP } from "./model.js";

export function parseSheetsList(workbookXml, relsXml) {
  if (!workbookXml || !relsXml) return [];

  const relMap = {};
  for (const m of relsXml.matchAll(/<Relationship\b[^>]*>/gi)) {
    const tag = m[0];
    const relId = tag.match(/\bId="([^"]*)"/i)?.[1];
    const target = tag.match(/\bTarget="([^"]*)"/i)?.[1];
    if (relId && target) relMap[relId] = target;
  }

  const sheets = [];
  for (const m of workbookXml.matchAll(/<sheet\b[^>]*>/g)) {
    const tag = m[0];
    const name = tag.match(/\bname="([^"]*)"/)?.[1];
    const rId = tag.match(/\br:id="([^"]*)"/)?.[1];
    const sheetId = tag.match(/\bsheetId="([^"]*)"/)?.[1];
    if (!name || !rId) continue;
    const target = relMap[rId];
    if (!target) continue;
    sheets.push({
      name: unescXml(name),
      path: target.startsWith("xl/") ? target : `xl/${target}`,
      sheetId: +(sheetId ?? 0),
      rid: rId,
      isNew: false,
      rows: null,
      merges: null,
      colCount: 0,
      dirty: false,
      structural: false,
      maxRows: MAX_ROWS_STEP,
      rawXml: null,
    });
  }
  return sheets;
}

// Excel allows "<" and ">" in sheet names, but XML attribute values can't contain a
// literal "<" — utils/xml.js's escAttr is HTML-oriented and only escapes & and ", so a
// stricter local escaper is needed here to avoid emitting malformed workbook.xml.
export function escXmlAttr(s) {
  return String(s).replaceAll("&", "&amp;").replaceAll('"', "&quot;").replaceAll("<", "&lt;").replaceAll(">", "&gt;");
}

export function serializeWorkbookXml(xml, sheets) {
  const block = sheets.map((s) => `<sheet name="${escXmlAttr(s.name)}" sheetId="${s.sheetId}" r:id="${s.rid}"/>`).join("");
  return xml.replace(/<sheets\b[^>]*>[\s\S]*?<\/sheets>/, `<sheets>${block}</sheets>`);
}

// CT_CalcPr has no children, so it's always self-closing; force Excel to recalculate
// everything on open since edited cells' formula dependents keep stale cached values.
export function forceRecalc(xml) {
  if (/<calcPr\b/.test(xml)) {
    return xml.replace(/<calcPr\b([^>]*)\/>/, (_m, attrs) => {
      const stripped = attrs.replace(/\s*\bfullCalcOnLoad="[^"]*"/, "");
      return `<calcPr${stripped} fullCalcOnLoad="1"/>`;
    });
  }
  const afterTags = [
    "oleSize", "customWorkbookViews", "pivotCaches", "smartTagPr",
    "smartTagTypes", "webPublishing", "fileRecoveryPr", "webPublishObjects", "extLst",
  ];
  for (const tag of afterTags) {
    const m = xml.match(new RegExp(`<${tag}\\b`));
    if (m) return xml.slice(0, m.index) + `<calcPr fullCalcOnLoad="1"/>` + xml.slice(m.index);
  }
  return xml.replace("</workbook>", `<calcPr fullCalcOnLoad="1"/></workbook>`);
}

export function nextSheetId(sheets) {
  return Math.max(0, ...sheets.map((s) => s.sheetId || 0)) + 1;
}

export function nextRid(relsXml) {
  const nums = [...relsXml.matchAll(/\bId="rId(\d+)"/g)].map((m) => +m[1]);
  return "rId" + (Math.max(0, ...nums) + 1);
}

export function nextWorksheetFile(entries) {
  const nums = entries
    .map((e) => e.filename.match(/^xl\/worksheets\/sheet(\d+)\.xml$/)?.[1])
    .filter(Boolean)
    .map(Number);
  return "sheet" + (Math.max(0, ...nums) + 1) + ".xml";
}

export function addWorksheetRel(relsXml, rid, target) {
  const rel = `<Relationship Id="${rid}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/${target}"/>`;
  return relsXml.replace("</Relationships>", rel + "</Relationships>");
}

export function removeWorksheetRel(relsXml, rid) {
  return relsXml.replace(new RegExp(`<Relationship\\b[^>]*\\bId="${rid}"[^>]*/>`), "");
}

export function addContentTypeOverride(ctXml, target) {
  const ov = `<Override PartName="/xl/worksheets/${target}" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>`;
  return ctXml.replace("</Types>", ov + "</Types>");
}

export function removeContentTypeOverride(ctXml, target) {
  return ctXml.replace(new RegExp(`<Override\\b[^>]*PartName="/xl/worksheets/${target}"[^>]*/>`), "");
}

const INVALID_SHEET_NAME_RE = /[:\\/?*[\]]/;

export function validateSheetName(name, sheets, excludeIdx) {
  const trimmed = name.trim();
  if (!trimmed) return "Sheet name can't be empty";
  if (trimmed.length > 31) return "Sheet name must be 31 characters or fewer";
  if (INVALID_SHEET_NAME_RE.test(trimmed)) return 'Sheet name can’t contain : \\ / ? * [ ]';
  if (sheets.some((s, i) => i !== excludeIdx && s.name.toLowerCase() === trimmed.toLowerCase())) {
    return "A sheet with that name already exists";
  }
  return null;
}
