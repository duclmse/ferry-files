// A spreadsheet, read only: ferry-logic reads it in WebAssembly (`xlsxSheets`), the same reader as
// Ferry's preview, so the page shows what the app shows. `showWorkbook` shows any workbook of that
// shape, delimited text's too.
import { xlsxSheets } from "../wasm/logic.js";
import { escHtml } from "../utils/xml.js";

/** Rows put in the table at a time: a sheet holds up to 10,000. */
const ROWS_STEP = 500;

const KIND = { Number: "number", Percent: "percent", Date: "date", Time: "time", Boolean: "true/false", Error: "error" };

export async function loadXlsx(url, body) {
  const wb = await xlsxSheets(url);
  if (body.isConnected) showWorkbook(body, wb);
}

/** "A", …, "Z", "AA", … for column `i` from 0. */
export function colLabel(i) {
  let s = "";
  for (let n = i + 1; n > 0; n = Math.floor((n - 1) / 26)) s = String.fromCharCode(65 + ((n - 1) % 26)) + s;
  return s;
}

const text = (c) => (typeof c === "string" ? c : (c?.t ?? ""));

/**
 * One sheet's rows `from`..`to` as table rows; `merges` covers what a merged range hides, keyed
 * "r,c" (true) and gives its first cell its spans ([rows, cols]).
 */
export function sheetRows(sheet, from, to, merges) {
  let out = "";
  for (let r = from; r < Math.min(to, sheet.rows.length); r++) {
    const row = sheet.rows[r];
    out += `<tr><th class="fcp-xlsx-rowhead">${r + 1}</th>`;
    for (let c = 0; c < sheet.cols; c++) {
      const span = merges.get(`${r},${c}`);
      if (span === true) continue;
      const cell = row[c];
      const attrs =
        (span ? `${span[0] > 1 ? ` rowspan="${span[0]}"` : ""}${span[1] > 1 ? ` colspan="${span[1]}"` : ""}` : "") +
        (cell?.r ? ' style="text-align:right"' : "");
      out += `<td data-row="${r}" data-col="${c}"${attrs}>${escHtml(text(cell))}</td>`;
    }
    out += "</tr>";
  }
  return out;
}

function mergeMap(sheet) {
  const m = new Map();
  for (const [r0, c0, r1, c1] of sheet.merges) {
    for (let r = r0; r <= r1; r++) for (let c = c0; c <= c1; c++) m.set(`${r},${c}`, true);
    m.set(`${r0},${c0}`, [r1 - r0 + 1, c1 - c0 + 1]);
  }
  return m;
}

/** Shows `wb` in `body`, after the HTML `before` (as a bar of buttons). */
export function showWorkbook(body, wb, before = "") {
  const sheets = wb.sheets;
  if (!sheets.length) {
    body.innerHTML = `${before}<div class="fcp-msg"><span>No sheets</span></div>`;
    return;
  }
  body.innerHTML = `${before}
    <div class="fcp-xlsx-cell-bar">
      <span class="fcp-xlsx-cell-ref"></span>
      <button class="fcp-xlsx-fx-btn fcp-xlsx-fx-hidden" title="Show the formula">fx</button>
      <div class="fcp-xlsx-cell-val"></div>
      <span class="fcp-xlsx-cell-type"></span>
    </div>
    <div class="fcp-table-wrap" tabindex="-1"></div>
    ${
      sheets.length > 1
        ? `<div class="fcp-xlsx-bar">
      <div class="fcp-xlsx-tabs">${sheets.map((s, i) => `<button class="fcp-xlsx-tab" data-idx="${i}">${escHtml(s.name)}</button>`).join("")}</div>
      <button class="fcp-xlsx-hamburger" title="All sheets">☰</button>
      <div class="fcp-xlsx-sheet-menu">${sheets.map((s, i) => `<button class="fcp-xlsx-menu-item" data-idx="${i}">${escHtml(s.name)}</button>`).join("")}</div>
    </div>`
        : ""
    }`;
  const $ = (sel) => body.querySelector(sel);
  const wrap = $(".fcp-table-wrap");
  const ref = $(".fcp-xlsx-cell-ref");
  const val = $(".fcp-xlsx-cell-val");
  const kind = $(".fcp-xlsx-cell-type");
  const fx = $(".fcp-xlsx-fx-btn");
  const menu = $(".fcp-xlsx-sheet-menu");
  const burger = $(".fcp-xlsx-hamburger");

  let sheet = null;
  let merges = null;
  let shown = 0;
  let at = null; // [row, col] selected
  let formula = false;

  function select(r, c) {
    body.querySelector("td.fcp-xlsx-cell-active")?.classList.remove("fcp-xlsx-cell-active");
    const td = wrap.querySelector(`td[data-row="${r}"][data-col="${c}"]`);
    if (!td) return;
    at = [r, c];
    td.classList.add("fcp-xlsx-cell-active");
    td.scrollIntoView({ block: "nearest", inline: "nearest" });
    const cell = sheet.rows[r]?.[c];
    formula = false;
    ref.textContent = `${colLabel(c)}${r + 1}`;
    val.textContent = cell?.v ?? text(cell);
    kind.textContent = KIND[cell?.k] ?? "";
    fx.classList.toggle("fcp-xlsx-fx-hidden", !cell?.f);
    fx.classList.remove("fcp-xlsx-fx-active");
  }

  function more() {
    const next = Math.min(shown + ROWS_STEP, sheet.rows.length);
    wrap.querySelector("tbody").insertAdjacentHTML("beforeend", sheetRows(sheet, shown, next, merges));
    shown = next;
    const left = sheet.rows.length - shown;
    const note = wrap.querySelector(".fcp-xlsx-more");
    if (left > 0) note.innerHTML = `<button class="fcp-action">Show ${Math.min(left, ROWS_STEP).toLocaleString()} more rows</button>`;
    else if (sheet.moreRows) note.textContent = `${sheet.moreRows.toLocaleString()} more rows aren't shown`;
    else note.remove();
  }

  function show(i) {
    sheet = sheets[i];
    merges = mergeMap(sheet);
    shown = 0;
    at = null;
    for (const t of body.querySelectorAll(".fcp-xlsx-tab, .fcp-xlsx-menu-item"))
      t.classList.toggle("active", +t.dataset.idx === i);
    body.querySelector(`.fcp-xlsx-tab[data-idx="${i}"]`)?.scrollIntoView({ block: "nearest", inline: "nearest" });
    ref.textContent = val.textContent = kind.textContent = "";
    fx.classList.add("fcp-xlsx-fx-hidden");
    if (!sheet.rows.length) {
      wrap.innerHTML = `<div class="fcp-msg"><span>Empty sheet</span></div>`;
      return;
    }
    // Widths are in characters, as the sheet gives them.
    const cols = Array.from({ length: sheet.cols }, (_, c) => {
      const w = sheet.widths[c];
      return w ? `<col style="width:${(w * 0.6).toFixed(1)}em">` : "<col>";
    }).join("");
    const heads = Array.from({ length: sheet.cols }, (_, c) => `<th class="fcp-xlsx-colhead">${colLabel(c)}</th>`).join("");
    wrap.innerHTML = `<table class="fcp-table fcp-xlsx-grid"><colgroup><col>${cols}</colgroup><thead><tr><th class="fcp-xlsx-corner"></th>${heads}</tr></thead><tbody></tbody></table><div class="fcp-hex-notice fcp-xlsx-more"></div>`;
    wrap.scrollTo(0, 0);
    more();
    const meta = document.getElementById("fcp-meta");
    if (meta) meta.textContent = `${(sheet.rows.length + sheet.moreRows).toLocaleString()} rows`;
  }

  wrap.addEventListener("click", (e) => {
    if (e.target.closest(".fcp-xlsx-more button")) return more();
    const td = e.target.closest("td[data-row]");
    if (td) select(+td.dataset.row, +td.dataset.col);
  });
  wrap.addEventListener("keydown", (e) => {
    const step = { ArrowUp: [-1, 0], ArrowDown: [1, 0], ArrowLeft: [0, -1], ArrowRight: [0, 1] }[e.key];
    if (!step || !at) return;
    e.preventDefault();
    let [r, c] = at;
    // Steps over the cells a merge hides, to the next one shown.
    do {
      r += step[0];
      c += step[1];
    } while (merges.get(`${r},${c}`) === true);
    if (r >= shown && r < sheet.rows.length) more();
    select(r, c);
  });
  fx.addEventListener("click", () => {
    const cell = at && sheet.rows[at[0]]?.[at[1]];
    if (!cell?.f) return;
    formula = !formula;
    fx.classList.toggle("fcp-xlsx-fx-active", formula);
    val.textContent = formula ? `=${cell.f}` : (cell.v ?? text(cell));
  });
  body.querySelector(".fcp-xlsx-tabs")?.addEventListener("click", (e) => {
    const t = e.target.closest(".fcp-xlsx-tab");
    if (t) show(+t.dataset.idx);
  });
  burger?.addEventListener("click", (e) => {
    e.stopPropagation();
    burger.classList.toggle("open");
    menu.classList.toggle("open");
  });
  menu?.addEventListener("click", (e) => {
    const t = e.target.closest(".fcp-xlsx-menu-item");
    if (!t) return;
    burger.classList.remove("open");
    menu.classList.remove("open");
    show(+t.dataset.idx);
  });
  show(0);
}
