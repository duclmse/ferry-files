import { html } from "../../utils/html.js";
import { escHtml } from "../../utils/xml.js";
import { colLabel, mergeCoverage } from "./model.js";
import { displayValue } from "./numfmt.js";

export function cellHtml(c, fmtCtx) {
  const display = displayValue(c, fmtCtx);
  return display ? escHtml(display) : "&nbsp;";
}

export function renderTable(sheet, fmtCtx) {
  if (!sheet.rows.length) return `<div class="fcp-msg"><span>Empty sheet</span></div>`;
  const { anchors, covered } = mergeCoverage(sheet);

  const colHeadCells = Array.from(
    { length: sheet.colCount },
    (_, c) => `<th class="fcp-xlsx-colhead" data-col="${c}">${colLabel(c)}</th>`
  ).join("");

  const bodyRows = sheet.rows
    .map((row, r) => {
      const cells = row.cells
        .map((meta, c) => {
          const key = `${r},${c}`;
          if (covered.has(key)) return "";
          const span = anchors.get(key);
          const spanAttrs = span ? `${span.rowSpan > 1 ? ` rowspan="${span.rowSpan}"` : ""}${span.colSpan > 1 ? ` colspan="${span.colSpan}"` : ""}` : "";
          return `<td data-row="${r}" data-col="${c}"${spanAttrs}>${cellHtml(meta, fmtCtx)}</td>`;
        })
        .join("");
      return `<tr><th class="fcp-xlsx-rowhead" data-row="${r}">${r + 1}</th>${cells}</tr>`;
    })
    .join("");

  return html`<table class="fcp-table fcp-xlsx-grid">
    <thead>
      <tr><th class="fcp-xlsx-corner"></th>${colHeadCells}</tr>
    </thead>
    <tbody>
      ${bodyRows}
    </tbody>
  </table>`;
}
