import { html } from "../../utils/html.js";
import { openZip, extractEntry } from "../../archive/zip.js";
import { zipWrite } from "../../wasm/logic.js";
import { escHtml } from "../../utils/xml.js";
import { qEvt, addClass, removeClass, toggleClass, elementEvt, qa, q, id, debug, showToast } from "../../utils/utils.js";
import {
  MAX_ROWS_STEP, MAX_COLS, EMPTY_SHEET_XML,
  colLabel, parseStrings, blankCell, blankRow, classifyEdit, hydrateSheet, loadMoreRows,
  insertRow, deleteRow, insertCol, deleteCol, mergeAnchorOf, serializeSheetXml,
} from "./model.js";
import {
  parseSheetsList, serializeWorkbookXml, forceRecalc, nextSheetId, nextRid, nextWorksheetFile,
  addWorksheetRel, removeWorksheetRel, addContentTypeOverride, removeContentTypeOverride, validateSheetName,
} from "./workbook.js";
import { stylesLists, rebuildStylesXml, hasFontFlag, hasBorder, styleIndexOf, withStyleIndex, applyCellFormat } from "./styles.js";
import { buildFmtCtx } from "./numfmt.js";
import { cellHtml, renderTable } from "./render.js";

async function _getText(url, entries, path) {
  const e = entries.find((e) => e.filename.replace(/\\/g, "/") === path);
  if (!e) return null;
  return new TextDecoder("utf-8").decode(await extractEntry(url, e));
}

const TYPE_LABEL = { text: "text", number: "num", bool: "bool", error: "err", empty: "" };

// Lets preview.js ask "does the currently-displayed xlsx have unsaved edits?" before
// tearing it down for a different file, or before the tab/page unloads. Only one xlsx
// preview is ever active at a time; loadXlsx() overwrites this, and preview.js clears
// it (via clearXlsxDirtyCheck) before loading any non-xlsx content.
let _activeDirtyCheck = null;
export function xlsxHasUnsavedChanges() {
  return _activeDirtyCheck ? _activeDirtyCheck() : false;
}
export function clearXlsxDirtyCheck() {
  _activeDirtyCheck = null;
}

export async function loadXlsx(url, body, name) {
  clearXlsxDirtyCheck();
  const { entries } = await openZip(url);
  const [sharedStringsXml, workbookXmlFetched, relsXmlFetched, contentTypesXmlFetched, stylesXmlFetched] =
    await Promise.all([
      _getText(url, entries, "xl/sharedStrings.xml"),
      _getText(url, entries, "xl/workbook.xml"),
      _getText(url, entries, "xl/_rels/workbook.xml.rels"),
      _getText(url, entries, "[Content_Types].xml"),
      _getText(url, entries, "xl/styles.xml"), // needed up front so number/date formats render from the first paint
    ]);
  const strings = parseStrings(sharedStringsXml);

  let workbookXml = workbookXmlFetched;
  let relsXml = relsXmlFetched;
  let contentTypesXml = contentTypesXmlFetched;
  let sheets = parseSheetsList(workbookXml, relsXml);
  if (!sheets.length) {
    sheets = [{
      name: "Sheet1", path: "xl/worksheets/sheet1.xml", sheetId: 1, rid: "rId1",
      isNew: false, rows: null, merges: null, colCount: 0, dirty: false, structural: false,
      maxRows: MAX_ROWS_STEP, rawXml: null,
    }];
  }
  const deletedPaths = new Set();
  // Adding/deleting/renaming sheets rewrites workbook.xml/rels/[Content_Types].xml —
  // if this .xlsx is missing any of those (malformed/non-standard file), disable those
  // operations rather than crashing the whole preview on a null.replace() somewhere.
  const canEditStructure = workbookXml != null && relsXml != null && contentTypesXml != null;
  let workbookDirty = false;
  let stylesXml = stylesXmlFetched; // null if this file has no styles.xml at all
  let stylesDirty = false;
  let fmtCtx = buildFmtCtx(stylesXml); // { xfs, numFmts } — refreshed whenever stylesXml changes
  _activeDirtyCheck = () => workbookDirty || sheets.some((s) => s.dirty);

  body.innerHTML = html`
    <div class="fcp-xlsx-cell-bar">
      <span class="fcp-xlsx-cell-ref"></span>
      <button class="fcp-xlsx-fx-btn" title="Toggle formula">fx</button>
      <div class="fcp-xlsx-cell-val"></div>
      <span class="fcp-xlsx-cell-type"></span>
      <button class="fcp-xlsx-save-btn fcp-xlsx-save-hidden" title="Download an edited copy — the original file on disk is not modified">Save As</button>
    </div>
    <div class="fcp-xlsx-fmt-bar">
      <button class="fcp-xlsx-fmt-btn" data-fmt="bold" title="Bold"><b>B</b></button>
      <button class="fcp-xlsx-fmt-btn" data-fmt="italic" title="Italic"><i>I</i></button>
      <label class="fcp-xlsx-fmt-color" title="Text color">A<input type="color" data-fmt="color" value="#000000"></label>
      <label class="fcp-xlsx-fmt-color" title="Fill color">🖌<input type="color" data-fmt="fill" value="#ffff00"></label>
      <span class="fcp-xlsx-fmt-sep"></span>
      <button class="fcp-xlsx-fmt-btn" data-fmt="border" title="Toggle border">⊞</button>
      <span class="fcp-xlsx-fmt-sep"></span>
      <button class="fcp-xlsx-fmt-btn" data-fmt="align-left" title="Align left">L</button>
      <button class="fcp-xlsx-fmt-btn" data-fmt="align-center" title="Align center">C</button>
      <button class="fcp-xlsx-fmt-btn" data-fmt="align-right" title="Align right">R</button>
      <button class="fcp-xlsx-fmt-btn" data-fmt="wrap" title="Wrap text">W</button>
    </div>
    <div class="fcp-table-wrap"></div>
    <div class="fcp-xlsx-bar">
      <div class="fcp-xlsx-tabs"></div>
      <button class="fcp-xlsx-tab-add" title="Add sheet">+</button>
      <button class="fcp-xlsx-hamburger" title="All sheets">☰</button>
      <div class="fcp-xlsx-sheet-menu"></div>
    </div>
  `;

  const tableWrap = q(".fcp-table-wrap", body);
  const cellRef = q(".fcp-xlsx-cell-ref", body);
  const cellType = q(".fcp-xlsx-cell-type", body);
  const cellVal = q(".fcp-xlsx-cell-val", body);
  const fxBtn = q(".fcp-xlsx-fx-btn", body);
  const saveBtn = q(".fcp-xlsx-save-btn", body);
  const fmtBar = q(".fcp-xlsx-fmt-bar", body);
  const tabsEl = q(".fcp-xlsx-tabs", body);
  const menuEl = q(".fcp-xlsx-sheet-menu", body);
  const hamburgerEl = q(".fcp-xlsx-hamburger", body);
  const addTabBtn = q(".fcp-xlsx-tab-add", body);

  tableWrap.tabIndex = -1;

  let activeIdx = 0;
  let editingCell = null; // { cell, row, col } while a cell is being edited
  let anchorR = 0, anchorC = 0, focusR = 0, focusC = 0;
  let hasSelection = false;
  let showFormula = false;
  let dragging = false;
  // Undo/redo stacks AND the dirty flag live on each sheet object rather than an
  // index-keyed dict/set — deleting a sheet shifts every later sheet's index, which
  // would silently orphan index-keyed state.

  function sheetObj() {
    return sheets[activeIdx];
  }

  function updateSaveBtn() {
    toggleClass(saveBtn, "fcp-xlsx-save-hidden", !workbookDirty && !sheets.some((s) => s.dirty));
    renderTabs();
  }

  function markDirty() {
    sheetObj().dirty = true;
    updateSaveBtn();
  }

  // ── Tabs ───────────────────────────────────────────────────────────────

  function renderTabs() {
    tabsEl.innerHTML = sheets
      .map(
        (s, i) =>
          html`<button class="fcp-xlsx-tab${i === activeIdx ? " active" : ""}" data-idx="${i}">${escHtml(s.name)}${s.dirty ? '<span class="fcp-xlsx-dirty-dot" title="Unsaved changes"></span>' : ""}</button>`
      )
      .join("");
    menuEl.innerHTML = sheets
      .map(
        (s, i) =>
          html`<button class="fcp-xlsx-menu-item${i === activeIdx ? " active" : ""}" data-idx="${i}">${escHtml(s.name)}${s.dirty ? '<span class="fcp-xlsx-dirty-dot" title="Unsaved changes"></span>' : ""}</button>`
      )
      .join("");
  }

  qEvt(".fcp-xlsx-tabs", "click", (e) => {
    const btn = e.target.closest(".fcp-xlsx-tab");
    if (!btn || +btn.dataset.idx === activeIdx) return;
    renderSheet(+btn.dataset.idx);
  }, body);

  qEvt(".fcp-xlsx-tabs", "dblclick", (e) => {
    const btn = e.target.closest(".fcp-xlsx-tab");
    if (btn) startTabRename(+btn.dataset.idx, btn);
  }, body);

  qEvt(".fcp-xlsx-tabs", "contextmenu", (e) => {
    const btn = e.target.closest(".fcp-xlsx-tab");
    if (!btn) return;
    e.preventDefault();
    openMenu(e, [
      { label: "Rename", action: () => startTabRename(+btn.dataset.idx, btn) },
      { label: "Delete", disabled: sheets.length <= 1, action: () => deleteSheet(+btn.dataset.idx) },
    ]);
  }, body);

  elementEvt(addTabBtn, "click", () => addSheet());

  let menuOpen = false;
  function _openTabMenu() {
    menuOpen = true;
    hamburgerEl.classList.add("open");
    menuEl.classList.add("open");
    q(".fcp-xlsx-menu-item.active", menuEl)?.scrollIntoView({ block: "nearest" });
  }
  function _closeTabMenu() {
    menuOpen = false;
    hamburgerEl.classList.remove("open");
    menuEl.classList.remove("open");
  }
  elementEvt(hamburgerEl, "click", (e) => {
    e.stopPropagation();
    menuOpen ? _closeTabMenu() : _openTabMenu();
  });
  elementEvt(menuEl, "click", (e) => {
    e.stopPropagation();
    const btn = e.target.closest(".fcp-xlsx-menu-item");
    if (!btn) return;
    _closeTabMenu();
    if (+btn.dataset.idx !== activeIdx) renderSheet(+btn.dataset.idx);
  });
  elementEvt(document, "click", function _closeOnOutside() {
    if (!body.isConnected) { document.removeEventListener("click", _closeOnOutside); return; }
    if (menuOpen) _closeTabMenu();
  });

  function startTabRename(idx, btn) {
    const original = sheets[idx].name;
    btn.textContent = "";
    const input = document.createElement("input");
    input.className = "fcp-xlsx-cell-input fcp-xlsx-tab-input";
    input.value = original;
    btn.appendChild(input);
    input.focus();
    input.select();
    let done = false;
    const commit = () => {
      if (done) return;
      done = true;
      if (!canEditStructure) { showToast("This file's workbook structure can't be edited"); renderTabs(); return; }
      const err = validateSheetName(input.value, sheets, idx);
      if (err) {
        showToast(err);
        renderTabs();
        return;
      }
      sheets[idx].name = input.value.trim();
      workbookDirty = true;
      updateSaveBtn();
      renderTabs();
    };
    elementEvt(input, "blur", commit);
    elementEvt(input, "keydown", (e) => {
      if (e.key === "Enter") { e.preventDefault(); commit(); }
      else if (e.key === "Escape") { e.preventDefault(); done = true; renderTabs(); }
      e.stopPropagation();
    });
  }

  function addSheet() {
    if (!canEditStructure) { showToast("This file's workbook structure can't be edited"); return; }
    const base = "Sheet";
    let n = sheets.length + 1;
    while (sheets.some((s) => s.name.toLowerCase() === `${base}${n}`.toLowerCase())) n++;
    // nextWorksheetFile only sees the original zip's entries — merge in sheets added
    // earlier this session too, or two adds in a row would collide on the same filename.
    const pool = [...entries, ...sheets.filter((s) => s.isNew).map((s) => ({ filename: s.path }))];
    const fileName = nextWorksheetFile(pool);
    const rid = nextRid(relsXml);
    const newSheet = {
      name: `${base}${n}`,
      path: `xl/worksheets/${fileName}`,
      sheetId: nextSheetId(sheets),
      rid,
      isNew: true, rows: null, merges: null, colCount: 0, dirty: true, structural: false,
      maxRows: MAX_ROWS_STEP, rawXml: null,
    };
    sheets.push(newSheet);
    relsXml = addWorksheetRel(relsXml, rid, fileName);
    contentTypesXml = addContentTypeOverride(contentTypesXml, fileName);
    workbookDirty = true;
    updateSaveBtn();
    renderSheet(sheets.length - 1);
  }

  function deleteSheet(idx) {
    if (sheets.length <= 1) return;
    if (!canEditStructure) { showToast("This file's workbook structure can't be edited"); return; }
    const [removed] = sheets.splice(idx, 1);
    if (!removed.isNew) deletedPaths.add(removed.path);
    relsXml = removeWorksheetRel(relsXml, removed.rid);
    contentTypesXml = removeContentTypeOverride(contentTypesXml, removed.path.replace(/^xl\/worksheets\//, ""));
    workbookDirty = true;
    updateSaveBtn();
    renderSheet(Math.max(0, Math.min(activeIdx, sheets.length - 1)));
  }

  // ── Lightweight context menu (reuses the app's .ctx-menu / .ctx-item CSS) ──

  let ctxMenuEl = null;
  function openMenu(e, items) {
    ctxMenuEl?.remove();
    const menu = document.createElement("div");
    menu.className = "ctx-menu open";
    menu.style.position = "fixed";
    menu.style.left = Math.min(e.clientX, window.innerWidth - 200) + "px";
    menu.style.top = Math.min(e.clientY, window.innerHeight - 150) + "px";
    for (const it of items) {
      const btn = document.createElement("div");
      btn.className = "ctx-item" + (it.disabled ? " fcp-xlsx-ctx-disabled" : "");
      btn.textContent = it.label;
      if (!it.disabled) elementEvt(btn, "click", (ev) => { ev.stopPropagation(); closeMenu(); it.action(); });
      menu.appendChild(btn);
    }
    document.body.appendChild(menu);
    ctxMenuEl = menu;
  }
  function closeMenu() {
    ctxMenuEl?.remove();
    ctxMenuEl = null;
  }
  elementEvt(document, "click", function _closeCtxOnClick() {
    if (!body.isConnected) { document.removeEventListener("click", _closeCtxOnClick); return; }
    closeMenu();
  });
  elementEvt(document, "keydown", function _closeCtxOnEscape(e) {
    if (!body.isConnected) { document.removeEventListener("keydown", _closeCtxOnEscape); return; }
    if (e.key === "Escape") closeMenu();
  });

  // ── Selection ──────────────────────────────────────────────────────────

  function normSel() {
    return { r1: Math.min(anchorR, focusR), c1: Math.min(anchorC, focusC), r2: Math.max(anchorR, focusR), c2: Math.max(anchorC, focusC) };
  }

  function cellAt(r, c) {
    return q(`td[data-row="${r}"][data-col="${c}"]`, tableWrap);
  }

  function setSelection(r, c, extend) {
    const sheet = sheetObj();
    r = Math.max(0, Math.min(r, sheet.rows.length - 1));
    c = Math.max(0, Math.min(c, sheet.colCount - 1));
    focusR = r; focusC = c;
    if (!extend) { anchorR = r; anchorC = c; }
    hasSelection = true;
    showFormula = false;
    renderSelection();
    tableWrap.focus({ preventScroll: true });
  }

  function renderSelection() {
    qa(".fcp-xlsx-cell-selected, .fcp-xlsx-cell-active", tableWrap).forEach((el) => {
      removeClass(el, "fcp-xlsx-cell-selected");
      removeClass(el, "fcp-xlsx-cell-active");
    });
    const sheet = sheetObj();
    const { r1, c1, r2, c2 } = normSel();
    const seen = new Set();
    for (let r = r1; r <= r2; r++) {
      for (let c = c1; c <= c2; c++) {
        const anchor = mergeAnchorOf(sheet, r, c);
        const key = `${anchor.r},${anchor.c}`;
        if (seen.has(key)) continue;
        seen.add(key);
        const el = cellAt(anchor.r, anchor.c);
        if (el) addClass(el, "fcp-xlsx-cell-selected");
      }
    }
    const focusAnchor = mergeAnchorOf(sheet, focusR, focusC);
    const focusEl = cellAt(focusAnchor.r, focusAnchor.c);
    if (focusEl) {
      addClass(focusEl, "fcp-xlsx-cell-active");
      focusEl.scrollIntoView({ block: "nearest", inline: "nearest" });
    }

    const meta = sheet.rows[focusR]?.cells[focusC];
    cellRef.textContent = r1 === r2 && c1 === c2
      ? colLabel(focusC) + (focusR + 1)
      : `${colLabel(c1)}${r1 + 1}:${colLabel(c2)}${r2 + 1}`;
    cellType.textContent = meta ? (TYPE_LABEL[meta.type] ?? "") : "";
    toggleClass(fxBtn, "fcp-xlsx-fx-hidden", !meta?.formula);
    removeClass(fxBtn, "fcp-xlsx-fx-active");
    cellVal.textContent = meta?.v ?? "";
  }

  function clearBar() {
    if (editingCell) commitEdit();
    hasSelection = false;
    showFormula = false;
    cellRef.textContent = "";
    cellType.textContent = "";
    cellVal.textContent = "";
    addClass(fxBtn, "fcp-xlsx-fx-hidden");
    removeClass(fxBtn, "fcp-xlsx-fx-active");
  }

  // ── Editing ────────────────────────────────────────────────────────────

  function startEdit(cell) {
    if (editingCell && editingCell.cell !== cell) commitEdit();
    if (editingCell) return;
    const row = +cell.dataset.row, col = +cell.dataset.col;
    const meta = sheetObj().rows[row]?.cells[col];
    editingCell = { cell, row, col };
    cell.innerHTML = "";
    const input = document.createElement("input");
    input.className = "fcp-xlsx-cell-input";
    input.value = meta?.v ?? "";
    cell.appendChild(input);
    elementEvt(input, "blur", () => commitEdit());
    input.focus();
    input.select();
  }

  function commitEdit(cancel) {
    if (!editingCell) return;
    const { cell, row, col } = editingCell;
    editingCell = null;
    const input = q(".fcp-xlsx-cell-input", cell);
    const sheet = sheetObj();
    const oldMeta = sheet.rows[row]?.cells[col];

    if (!cancel && input) {
      const newMeta = classifyEdit(input.value, oldMeta);
      if (oldMeta?.formula) showToast("Formula replaced with typed value");
      sheet.rows[row].cells[col] = newMeta;
      recordCellUndo([{ r: row, c: col, prev: oldMeta }]);
      markDirty();
      cell.innerHTML = cellHtml(newMeta, fmtCtx);
      if (focusR === row && focusC === col) {
        cellType.textContent = TYPE_LABEL[newMeta.type] ?? "";
        cellVal.textContent = newMeta.v;
      }
    } else {
      cell.innerHTML = cellHtml(oldMeta ?? { v: "" }, fmtCtx);
    }
    tableWrap.focus({ preventScroll: true });
  }

  // ── Undo/redo ──────────────────────────────────────────────────────────

  function recordCellUndo(touches) {
    if (!touches.length) return;
    pushUndo({ type: "cells", touches });
  }

  function recordStructuralUndo(beforeRows, beforeMerges, beforeColCount) {
    pushUndo({ type: "structural", rows: beforeRows, merges: beforeMerges, colCount: beforeColCount });
  }

  function pushUndo(entry) {
    const sheet = sheetObj();
    const stack = (sheet.undoStack ??= []);
    stack.push(entry);
    if (stack.length > 100) stack.shift();
    sheet.redoStack = [];
  }

  function undo() {
    const sheet = sheetObj();
    const stack = sheet.undoStack;
    if (!stack?.length) return;
    const entry = stack.pop();
    if (entry.type === "cells") {
      const redoTouches = entry.touches.map(({ r, c }) => ({ r, c, prev: sheet.rows[r].cells[c] }));
      for (const { r, c, prev } of entry.touches) sheet.rows[r].cells[c] = prev;
      (sheet.redoStack ??= []).push({ type: "cells", touches: redoTouches });
    } else {
      const redoSnap = { rows: sheet.rows, merges: sheet.merges, colCount: sheet.colCount };
      sheet.rows = entry.rows;
      sheet.merges = entry.merges;
      sheet.colCount = entry.colCount;
      (sheet.redoStack ??= []).push({ type: "structural", ...redoSnap });
    }
    markDirty();
    repaint();
  }

  function redo() {
    const sheet = sheetObj();
    const stack = sheet.redoStack;
    if (!stack?.length) return;
    const entry = stack.pop();
    if (entry.type === "cells") {
      const undoTouches = entry.touches.map(({ r, c }) => ({ r, c, prev: sheet.rows[r].cells[c] }));
      for (const { r, c, prev } of entry.touches) sheet.rows[r].cells[c] = prev;
      (sheet.undoStack ??= []).push({ type: "cells", touches: undoTouches });
    } else {
      const undoSnap = { rows: sheet.rows, merges: sheet.merges, colCount: sheet.colCount };
      sheet.rows = entry.rows;
      sheet.merges = entry.merges;
      sheet.colCount = entry.colCount;
      (sheet.undoStack ??= []).push({ type: "structural", ...undoSnap });
    }
    markDirty();
    repaint();
  }

  // ── Repaint (re-render current sheet's table from the in-memory model) ──

  function repaint() {
    const sheet = sheetObj();
    tableWrap.innerHTML = renderTable(sheet, fmtCtx);
    if (hasSelection) renderSelection();
  }

  // ── Row/column structural ops (UI-facing wrappers with undo recording) ──

  function doInsertRow(at) {
    const sheet = sheetObj();
    recordStructuralUndo(sheet.rows, sheet.merges, sheet.colCount);
    sheet.rows = sheet.rows.slice();
    sheet.merges = sheet.merges.slice();
    insertRow(sheet, at);
    sheet.structural = true;
    markDirty();
    repaint();
  }

  function doDeleteRow(at) {
    const sheet = sheetObj();
    if (sheet.rows.length <= 1) { showToast("Can't delete the only row"); return; }
    recordStructuralUndo(sheet.rows, sheet.merges, sheet.colCount);
    sheet.rows = sheet.rows.slice();
    sheet.merges = sheet.merges.slice();
    deleteRow(sheet, at);
    sheet.structural = true;
    markDirty();
    repaint();
  }

  function doInsertCol(at) {
    const sheet = sheetObj();
    recordStructuralUndo(sheet.rows, sheet.merges, sheet.colCount);
    sheet.rows = sheet.rows.map((r) => ({ ...r, cells: r.cells.slice() }));
    sheet.merges = sheet.merges.slice();
    insertCol(sheet, at);
    sheet.structural = true;
    markDirty();
    repaint();
  }

  function doDeleteCol(at) {
    const sheet = sheetObj();
    if (sheet.colCount <= 1) { showToast("Can't delete the only column"); return; }
    recordStructuralUndo(sheet.rows, sheet.merges, sheet.colCount);
    sheet.rows = sheet.rows.map((r) => ({ ...r, cells: r.cells.slice() }));
    sheet.merges = sheet.merges.slice();
    deleteCol(sheet, at);
    sheet.structural = true;
    markDirty();
    repaint();
  }

  // ── Clipboard, fill-down, clear ───────────────────────────────────────

  function fillDown() {
    const { r1, c1, r2, c2 } = normSel();
    if (r2 <= r1) return;
    const sheet = sheetObj();
    const touches = [];
    for (let c = c1; c <= c2; c++) {
      const src = sheet.rows[r1]?.cells[c] ?? blankCell();
      for (let r = r1 + 1; r <= r2; r++) {
        touches.push({ r, c, prev: sheet.rows[r].cells[c] });
        sheet.rows[r].cells[c] = { ...src };
      }
    }
    recordCellUndo(touches);
    markDirty();
    repaint();
  }

  function clearSelection() {
    const { r1, c1, r2, c2 } = normSel();
    const sheet = sheetObj();
    const touches = [];
    for (let r = r1; r <= r2; r++) {
      for (let c = c1; c <= c2; c++) {
        const prev = sheet.rows[r]?.cells[c];
        if (prev && prev.type !== "empty") {
          touches.push({ r, c, prev });
          sheet.rows[r].cells[c] = blankCell();
        }
      }
    }
    if (!touches.length) return;
    recordCellUndo(touches);
    markDirty();
    repaint();
  }

  elementEvt(tableWrap, "copy", (e) => {
    if (!hasSelection || editingCell) return;
    e.preventDefault();
    const sheet = sheetObj();
    const { r1, c1, r2, c2 } = normSel();
    const lines = [];
    for (let r = r1; r <= r2; r++) {
      const parts = [];
      for (let c = c1; c <= c2; c++) parts.push(sheet.rows[r]?.cells[c]?.v ?? "");
      lines.push(parts.join("\t"));
    }
    e.clipboardData.setData("text/plain", lines.join("\n"));
  });

  elementEvt(tableWrap, "paste", (e) => {
    if (!hasSelection || editingCell) return;
    e.preventDefault();
    const text = e.clipboardData.getData("text/plain");
    if (!text) return;
    const sheet = sheetObj();
    const lines = text.replace(/\r\n/g, "\n").replace(/\r/g, "\n").split("\n");
    while (lines.length > 1 && lines[lines.length - 1] === "") lines.pop();
    const grid = lines.map((line) => line.split("\t"));
    const touches = [];
    for (let i = 0; i < grid.length; i++) {
      const r = focusR + i;
      if (r >= MAX_ROWS_STEP) break;
      // Growing the grid past its currently-loaded bounds makes row/col position no
      // longer match the source XML 1:1 — same reason structural edits disable "Load more".
      if (r >= sheet.rows.length) { sheet.rows.push(blankRow(sheet.colCount)); sheet.structural = true; }
      for (let j = 0; j < grid[i].length; j++) {
        const c = focusC + j;
        if (c >= MAX_COLS) continue;
        if (c >= sheet.colCount) { for (const row of sheet.rows) row.cells.push(blankCell()); sheet.colCount++; sheet.structural = true; }
        const oldMeta = sheet.rows[r].cells[c];
        touches.push({ r, c, prev: oldMeta });
        sheet.rows[r].cells[c] = classifyEdit(grid[i][j], oldMeta);
      }
    }
    recordCellUndo(touches);
    markDirty();
    repaint();
    setSelection(focusR, focusC, false);
    showToast(`Pasted ${touches.length} cell${touches.length === 1 ? "" : "s"}`);
  });

  // ── Formatting toolbar ────────────────────────────────────────────────

  elementEvt(fmtBar, "click", async (e) => {
    const btn = e.target.closest(".fcp-xlsx-fmt-btn");
    if (!btn || !hasSelection) return;
    await applyFormat(btn.dataset.fmt, null);
  });
  elementEvt(fmtBar, "change", async (e) => {
    const input = e.target.closest('input[type="color"]');
    if (!input || !hasSelection) return;
    await applyFormat(input.dataset.fmt, input.value);
  });

  function applyFormat(kind, value) {
    if (stylesXml == null) { showToast("This file has no styles to edit"); return; }
    const lists = stylesLists(stylesXml);
    const sheet = sheetObj();
    const { r1, c1, r2, c2 } = normSel();

    const focusMeta = sheet.rows[focusR]?.cells[focusC];
    const focusXf = lists.xfs[styleIndexOf(focusMeta?.styleAttrs ?? "")] ?? "";
    let turnOn = true;
    if (kind === "bold" || kind === "italic") {
      const focusFontId = +(focusXf.match(/\bfontId="(\d+)"/)?.[1] ?? 0);
      turnOn = !hasFontFlag(lists.fonts[focusFontId] ?? "<font></font>", kind === "bold" ? "b" : "i");
    } else if (kind === "border") {
      const focusBorderId = +(focusXf.match(/\bborderId="(\d+)"/)?.[1] ?? 0);
      turnOn = !hasBorder(lists.borders[focusBorderId]);
    } else if (kind === "wrap") {
      turnOn = !/\bwrapText="1"/.test(focusXf);
    }

    const touches = [];
    const cache = new Map(); // oldStyleIdx → newStyleIdx, memoized per this operation
    for (let r = r1; r <= r2; r++) {
      for (let c = c1; c <= c2; c++) {
        const meta = sheet.rows[r]?.cells[c];
        if (!meta) continue;
        const oldIdx = styleIndexOf(meta.styleAttrs);
        let newAttrs = cache.get(oldIdx);
        if (newAttrs === undefined) {
          newAttrs = applyCellFormat(meta.styleAttrs, lists, kind, turnOn, value);
          cache.set(oldIdx, newAttrs);
        } else {
          newAttrs = withStyleIndex(meta.styleAttrs, styleIndexOf(newAttrs));
        }
        touches.push({ r, c, prev: meta });
        sheet.rows[r].cells[c] = { ...meta, styleAttrs: newAttrs };
      }
    }
    stylesXml = rebuildStylesXml(stylesXml, lists);
    stylesDirty = true;
    fmtCtx = buildFmtCtx(stylesXml); // new xf entries may have been appended — keep numFmt lookups in sync
    recordCellUndo(touches);
    markDirty();
    repaint();
  }

  // ── Mouse / keyboard interaction ─────────────────────────────────────

  elementEvt(tableWrap, "mousedown", (e) => {
    const cell = e.target.closest("td[data-row]");
    if (!cell) return;
    if (editingCell && editingCell.cell !== cell) commitEdit();
    dragging = true;
    setSelection(+cell.dataset.row, +cell.dataset.col, e.shiftKey);
  });
  elementEvt(tableWrap, "mouseover", (e) => {
    if (!dragging) return;
    const cell = e.target.closest("td[data-row]");
    if (!cell) return;
    focusR = +cell.dataset.row; focusC = +cell.dataset.col;
    renderSelection();
  });
  elementEvt(window, "mouseup", function _onMouseUp() {
    if (!body.isConnected) { window.removeEventListener("mouseup", _onMouseUp); return; }
    dragging = false;
  });

  elementEvt(tableWrap, "dblclick", (e) => {
    const cell = e.target.closest("td[data-row]");
    if (cell) startEdit(cell);
  });

  elementEvt(tableWrap, "contextmenu", (e) => {
    const rowHead = e.target.closest(".fcp-xlsx-rowhead");
    const colHead = e.target.closest(".fcp-xlsx-colhead");
    if (rowHead) {
      e.preventDefault();
      const r = +rowHead.dataset.row;
      openMenu(e, [
        { label: "Insert row above", action: () => doInsertRow(r) },
        { label: "Insert row below", action: () => doInsertRow(r + 1) },
        { label: "Delete row", action: () => doDeleteRow(r) },
      ]);
    } else if (colHead) {
      e.preventDefault();
      const c = +colHead.dataset.col;
      openMenu(e, [
        { label: "Insert column left", action: () => doInsertCol(c) },
        { label: "Insert column right", action: () => doInsertCol(c + 1) },
        { label: "Delete column", action: () => doDeleteCol(c) },
      ]);
    }
  });

  elementEvt(tableWrap, "keydown", (e) => {
    if (editingCell) {
      if (e.key === "Enter") { e.preventDefault(); commitEdit(); }
      else if (e.key === "Escape") { e.preventDefault(); commitEdit(true); }
      return;
    }

    const mod = e.ctrlKey || e.metaKey;
    if (mod && !e.shiftKey && e.key.toLowerCase() === "z") { e.preventDefault(); undo(); return; }
    if (mod && (e.key.toLowerCase() === "y" || (e.shiftKey && e.key.toLowerCase() === "z"))) { e.preventDefault(); redo(); return; }
    if (mod && e.key.toLowerCase() === "d") { e.preventDefault(); fillDown(); return; }
    if ((e.key === "Delete" || e.key === "Backspace") && hasSelection) { e.preventDefault(); clearSelection(); return; }

    if (!hasSelection) return;
    if (e.key === "Enter" || e.key === "F2") {
      e.preventDefault();
      const cell = cellAt(focusR, focusC);
      if (cell) startEdit(cell);
      return;
    }

    const delta = { ArrowUp: [-1, 0], ArrowDown: [1, 0], ArrowLeft: [0, -1], ArrowRight: [0, 1], Tab: [0, 1] }[e.key];
    if (!delta) return;
    e.preventDefault();
    let [dr, dc] = delta;
    if (e.key === "Tab" && e.shiftKey) dc = -1;
    setSelection(focusR + dr, focusC + dc, e.key !== "Tab" && e.shiftKey);
  });

  elementEvt(fxBtn, "click", () => {
    const meta = sheetObj().rows[focusR]?.cells[focusC];
    if (!meta?.formula) return;
    showFormula = !showFormula;
    toggleClass(fxBtn, "fcp-xlsx-fx-active", showFormula);
    cellVal.textContent = showFormula ? `=${meta.formula}` : meta.v;
  });

  // ── Sheet (tab) rendering / lazy load ────────────────────────────────

  async function renderSheet(idx) {
    if (!body.isConnected) return;
    activeIdx = idx;
    editingCell = null;
    dragging = false;
    renderTabs();
    q(`.fcp-xlsx-tab[data-idx="${idx}"]`, body)?.scrollIntoView({ block: "nearest", inline: "nearest" });

    tableWrap.innerHTML = `<div class="fcp-loading"><span>Loading…</span></div>`;
    clearBar();

    const sheet = sheets[idx];
    if (!sheet.rows) {
      if (sheet.isNew) {
        sheet.colCount = sheet.colCount || 10;
        sheet.rows = [blankRow(sheet.colCount)];
        sheet.merges = [];
      } else {
        if (sheet.rawXml == null) {
          const xml = await _getText(url, entries, sheet.path);
          if (!body.isConnected) return;
          if (!xml) { tableWrap.innerHTML = `<div class="fcp-msg"><span>Cannot load sheet</span></div>`; return; }
          sheet.rawXml = xml;
        }
        const hydrated = hydrateSheet(sheet.rawXml, strings, sheet.maxRows, MAX_COLS);
        sheet.rows = hydrated.rows.length ? hydrated.rows : [blankRow(hydrated.colCount)];
        sheet.merges = hydrated.merges;
        sheet.colCount = hydrated.colCount;
      }
    }

    if (!body.isConnected) return;
    const metaEl = id("fcp-meta");
    if (metaEl) metaEl.textContent = `${sheet.rows.length.toLocaleString()} rows`;

    tableWrap.innerHTML = renderTable(sheet, fmtCtx);

    if (!sheet.isNew && !sheet.structural && sheet.rows.length >= sheet.maxRows && sheet.maxRows < MAX_ROWS_STEP * 10) {
      const notice = document.createElement("div");
      notice.className = "fcp-hex-notice";
      const txt = document.createElement("span");
      txt.textContent = `Showing first ${sheet.maxRows.toLocaleString()} rows`;
      const btn = document.createElement("button");
      btn.className = "fcp-action";
      btn.textContent = "Load more";
      elementEvt(btn, "click", () => {
        loadMoreRows(sheet, sheet.rawXml, strings, sheet.maxRows + MAX_ROWS_STEP);
        renderSheet(activeIdx);
      });
      notice.append(txt, document.createTextNode(" · "), btn);
      tableWrap.appendChild(notice);
    }
  }

  // ── Save ───────────────────────────────────────────────────────────

  async function buildEditedBlob() {
    const files = {};

    for (const entry of entries) {
      const path = entry.filename.replace(/\\/g, "/");
      if (deletedPaths.has(path)) continue;
      if (path === "xl/workbook.xml" && workbookDirty) {
        let xml = serializeWorkbookXml(workbookXml, sheets);
        xml = forceRecalc(xml);
        files[path] = new TextEncoder().encode(xml);
        continue;
      }
      if (path === "xl/_rels/workbook.xml.rels" && workbookDirty) {
        files[path] = new TextEncoder().encode(relsXml);
        continue;
      }
      if (path === "[Content_Types].xml" && workbookDirty) {
        files[path] = new TextEncoder().encode(contentTypesXml);
        continue;
      }
      if (path === "xl/styles.xml" && stylesDirty) {
        files[path] = new TextEncoder().encode(stylesXml);
        continue;
      }
      const sheetIdx = sheets.findIndex((s) => !s.isNew && s.path === path);
      if (sheetIdx !== -1 && sheets[sheetIdx].dirty) {
        const sheet = sheets[sheetIdx];
        const xml = sheet.rawXml ?? (await _getText(url, entries, path)) ?? EMPTY_SHEET_XML;
        files[path] = new TextEncoder().encode(serializeSheetXml(xml, sheet));
        continue;
      }
      files[path] = await extractEntry(url, entry);
    }

    // Sheets added at runtime have no corresponding original zip entry.
    for (const sheet of sheets) {
      if (sheet.isNew) files[sheet.path] = new TextEncoder().encode(serializeSheetXml(EMPTY_SHEET_XML, sheet));
    }

    const zip = zipWrite(Object.entries(files).map(([name, data]) => ({ name, data })));
    return new Blob([zip], {
      type: "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
    });
  }

  // Everything's HTTP server is read-only, so edits can only be exported as a new file —
  // showSaveFilePicker lets the user overwrite the original if they pick the same location.
  async function downloadBlob(blob, filename) {
    if (window.showSaveFilePicker) {
      let handle;
      try {
        handle = await window.showSaveFilePicker({
          suggestedName: filename,
          types: [{
            description: "Excel Workbook",
            accept: { "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet": [".xlsx"] },
          }],
        });
      } catch (e) {
        if (e.name === "AbortError") throw e;
        handle = null; // picker unsupported/failed for another reason — fall back to <a download>
      }
      if (handle) {
        const w = await handle.createWritable();
        await w.write(blob);
        await w.close();
        return;
      }
    }
    const blobUrl = URL.createObjectURL(blob);
    const a = document.createElement("a");
    a.href = blobUrl;
    a.download = filename;
    document.body.appendChild(a);
    a.click();
    a.remove();
    setTimeout(() => URL.revokeObjectURL(blobUrl), 1000);
  }

  elementEvt(saveBtn, "click", async () => {
    if ((!workbookDirty && !sheets.some((s) => s.dirty)) || saveBtn.disabled) return;
    if (editingCell) commitEdit();
    saveBtn.disabled = true;
    const label = saveBtn.textContent;
    saveBtn.textContent = "Saving…";
    try {
      const blob = await buildEditedBlob();
      await downloadBlob(blob, name || "workbook.xlsx");
      for (const s of sheets) s.dirty = false;
      workbookDirty = false;
      updateSaveBtn();
      showToast("Saved edited copy");
    } catch (e) {
      if (e.name !== "AbortError") {
        debug("[xlsx] save failed", e);
        showToast("Save failed: " + e.message);
      }
    } finally {
      saveBtn.disabled = false;
      saveBtn.textContent = label;
    }
  });

  await renderSheet(0);
}
