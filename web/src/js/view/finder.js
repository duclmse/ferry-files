import { id, q, qa, elementEvt, addClass, removeClass } from "../utils/dom.js";
import { escHtml, debug, is, getIcon, openCtx, isArchiveVisited } from "../utils/utils.js";
import { downloadUrl, fetchResults } from "../server/fetch.js";
import { isSelected, toggleSelection } from "../files/selection.js";
import { state } from "../state.js";
import { html } from "../utils/html.js";
import { updatePreview, clearPreview } from "../preview/preview.js";
import { openZipInMain, destroyZipViewer } from "../archive/zip-viewer.js";
import { openTarInMain, destroyTarViewer } from "../archive/tar-viewer.js";
import { updateColViewAddress } from "./address.js";
import { joinPath } from "../utils/path.js";

const mainEl = id("main");
const mainContent = id("main-content");

export function createEmptyCol() {
  return {
    path: null,
    label: "",
    items: [],
    total: null,
    loading: false,
    loadingMore: false,
    error: null,
    selectedName: null,
    selectedPath: null,
    onFolderOpen: null, // (name, path, colIdx) => void — override for zip/virtual cols
    onFileOpen:   null, // (name, path, colIdx) => void — override for zip/virtual cols
  };
}

export function truncateCols(upToIdx) {
  debug("[finder] truncateCols", { upToIdx });
  state.finder.cols = state.finder.cols.slice(0, upToIdx + 1);
  state.finder.colWidths = state.finder.colWidths.slice(0, upToIdx + 1);
}

export function sortItems(items) {
  return [...items].sort((a, b) => {
    const aDir = a.type === "folder";
    const bDir = b.type === "folder";
    if (aDir !== bDir) return aDir ? -1 : 1;
    return (a.name || "").localeCompare(b.name || "");
  });
}

// ─── Column resizing ──────────────────────────────────────────────────────────

export function initColResizing() {
  let resizing = null;

  elementEvt(mainEl, "mousedown", (e) => {
    const colHandle = e.target.closest(".col-resize");
    if (!colHandle) return;

    e.preventDefault();
    const col = colHandle.closest(".col");
    const idx = Number.parseInt(colHandle.dataset.colIdx, 10);
    resizing = { idx, startX: e.clientX, startW: col.offsetWidth };
    debug("[finder] col-resize start", { colIdx: idx, startW: resizing.startW });
    addClass(document.body, "col-resizing");
  });

  elementEvt(document, "mousemove", (e) => {
    if (!resizing) return;
    const newW = Math.max(160, resizing.startW + e.clientX - resizing.startX);
    state.finder.colWidths[resizing.idx] = newW;
    const colEl = q(`.col[data-col-idx="${resizing.idx}"]`, mainContent);
    if (colEl) {
      colEl.style.width = newW + "px";
      colEl.style.minWidth = newW + "px";
    }
  });

  elementEvt(document, "mouseup", () => {
    if (!resizing) return;
    debug("[finder] col-resize end", {
      colIdx: resizing.idx,
      finalW: state.finder.colWidths[resizing.idx],
    });
    resizing = null;
    removeClass(document.body, "col-resizing");
  });
}

// ─── Render ───────────────────────────────────────────────────────────────────

function _colLabel(col) {
  return col.path
    ? col.label
    : state.search.query
      ? `"${state.search.query}"`
      : "Browse";
}

function _colKey(col) {
  return `${col.loading}|${col.error}|${col.items.length}|${col.total}|${col.loadingMore}|${col.selectedName}|${col.selectedPath}`;
}

export function renderColView() {
  debug("[finder] renderColView", { cols: state.finder.cols.map((c) => ({ path: c.path, itemCount: c.items.length })) });
  const { cols } = state.finder;

  const lastPathCol = [...cols].reverse().find((c) => c.path);
  updateColViewAddress(lastPathCol?.path ?? null);

  // Bootstrap scaffold once; survives across incremental updates.
  let wrap = id("cols");
  if (!wrap) {
    mainContent.innerHTML = html`<div class="wrap"><div class="cols-wrap" id="cols"></div></div>`;
    wrap = id("cols");
  }

  const existingEls = Array.from(qa(".col", wrap));

  // Remove trailing DOM cols that no longer exist in state.
  for (let i = existingEls.length - 1; i >= cols.length; i--) {
    existingEls[i].remove();
  }

  let appended = false;
  for (let i = 0; i < cols.length; i++) {
    const col = cols[i];
    const key = _colKey(col);
    const el = existingEls[i];

    if (el) {
      if (el.dataset.colKey === key) continue; // nothing changed — skip
      el.dataset.colKey = key;
      q(".col-inner", el).innerHTML = renderColInner(col, i);
    } else {
      const colW = state.finder.colWidths[i] ?? 220;
      const tmp = document.createElement("div");
      tmp.innerHTML = renderCol({ colIdx: i, label: _colLabel(col), colW, innerHtml: renderColInner(col, i) });
      const colEl = tmp.firstElementChild;
      colEl.dataset.colKey = key;
      wrap.append(colEl);
      appended = true;
    }
  }

  // Only scroll right when a new column was added.
  if (appended) wrap.scrollLeft = wrap.scrollWidth;
}

function renderCol({ colIdx, label, colW, innerHtml }) {
  const backBtn =
    colIdx > 0
      ? html`<button class="col-back" data-back-col="${colIdx}">&lt; Back</button>`
      : "";
  return html`<div
    class="col"
    data-col-idx="${colIdx}"
    style="width:${colW}px;min-width:${colW}px"
  >
    ${backBtn}
    <div class="col-header">${escHtml(label)}</div>
    <div class="col-inner">${innerHtml}</div>
    <div class="col-resize" data-col-idx="${colIdx}"></div>
  </div>`;
}

function renderColInner(col, colIdx) {
  if (col.loading) {
    return html`<div class="col-state">
      <div class="spinner"></div>
    </div>`;
  }
  if (col.error) {
    return html`<div class="col-state">⚠️<span>${escHtml(col.error)}</span></div>`;
  }
  if (!col.items.length) {
    return html`<div class="col-state">Empty</div>`;
  }

  const isSearchCol = col.path === null;
  const items = col.items
    .map((item) => {
      const name = item.name || "";
      const itemPath = item.path || "";
      const isFolder = item.type === "folder";
      const url = downloadUrl(item);
      const sel = col.selectedName === name && col.selectedPath === itemPath ? " selected" : "";
      const visited = isArchiveVisited(url) ? " zip-visited" : "";
      const dlSel = isSelected({ name, path: itemPath }) ? " sel-active" : "";
      const pathLine =
        isSearchCol && itemPath
          ? html`<span class="item-path">${escHtml(itemPath)}</span>`
          : "";
      return html`<div
        class="item${sel}${visited}${dlSel}"
        data-col="${colIdx}"
        data-name="${escHtml(name)}"
        data-path="${escHtml(itemPath)}"
        data-type="${item.type}"
        data-url="${escHtml(url)}"
        data-size="${escHtml(String(item.size ?? ""))}"
        data-date="${escHtml(String(item.date_modified ?? ""))}"
      >
        <label class="sel-check-finder"><input type="checkbox" class="sel-check-finder-input" tabindex="-1"${dlSel ? " checked" : ""}></label>
        ${getIcon(name, isFolder)}
        <span class="item-info">
          <span class="item-name">${escHtml(name)}</span>
          ${pathLine}
        </span>
        ${isFolder ? html`<span class="item-arrow">&rsaquo;</span>` : ""}
      </div>`;
    })
    .join("");

  const remaining = col.total != null ? col.total - col.items.length : 0;
  const loadMore =
    remaining > 0
      ? html`<div class="load-more" data-load-more="${colIdx}">
          ${col.loadingMore
            ? html`<span class="load-more-state">
                <div class="spinner"></div>
              </span>`
            : html`<span class="load-more-state">
                … ${remaining.toLocaleString()} more
              </span>`}
        </div>`
      : "";

  return items + loadMore;
}

// ─── Persistent event delegation (registered once, survives innerHTML replacement)

elementEvt(mainContent, "click", (e) => {
  // Load-more
  const loadMoreEl = e.target.closest(".load-more[data-load-more]");
  if (loadMoreEl) {
    loadMore(Number.parseInt(loadMoreEl.dataset.loadMore, 10));
    return;
  }

  // Back button (mobile scroll-to-prev)
  const backBtn = e.target.closest(".col-back[data-back-col]");
  if (backBtn) {
    const colIdx = Number.parseInt(backBtn.dataset.backCol, 10);
    const wrap = id("cols");
    q(`.col[data-col-idx="${colIdx - 1}"]`, wrap)
      ?.scrollIntoView({ behavior: "smooth", inline: "start", block: "nearest" });
    debug("[finder] back btn", { colIdx });
    return;
  }

  // Checkbox in finder item — toggle selection without opening
  const cbLabel = e.target.closest(".sel-check-finder");
  if (cbLabel) {
    e.preventDefault();
    const itemEl = cbLabel.closest(".item");
    if (itemEl) {
      const { name, path, url, size, type } = itemEl.dataset;
      toggleSelection({ name, path, url, size, type });
      const sel = isSelected({ name, path });
      itemEl.classList.toggle("sel-active", sel);
      const cb = q(".sel-check-finder-input", cbLabel);
      if (cb) cb.checked = sel;
    }
    return;
  }

  const itemEl = e.target.closest(".item");
  if (!itemEl) return;

  const { name, type, size, date, path, url, col: colStr } = itemEl.dataset;
  const colIdx = Number.parseInt(colStr, 10);
  debug("[finder] item click", { colIdx, name, path, type, url });

  // Ctrl/Meta+click → toggle selection without navigating
  if (e.ctrlKey || e.metaKey) {
    e.preventDefault();
    toggleSelection({ name, path, url, size, type });
    const sel = isSelected({ name, path });
    itemEl.classList.toggle("sel-active", sel);
    const cb = q(".sel-check-finder-input", itemEl);
    if (cb) cb.checked = sel;
    return;
  }

  if (type === "folder") {
    const colState = state.finder.cols[colIdx];
    if (colState?.onFolderOpen) {
      colState.onFolderOpen(name, path, colIdx);
    } else {
      openFolder(colIdx, joinPath(path, name), name, path);
    }
    return;
  }

  truncateCols(colIdx);
  const colState = state.finder.cols[colIdx];
  colState.selectedName = name;
  colState.selectedPath = path;
  const mdate = date ? Number.parseInt(date, 10) || null : null;
  const item = { name, path, url, size, date_modified: mdate };

  // Virtual column (e.g. zip entry) — delegate to column's own file handler
  if (colState?.onFileOpen) {
    renderColView();
    colState.onFileOpen(name, path, colIdx);
    return;
  }

  const lower = name.toLowerCase();
  if (lower.endsWith(".zip")) {
    renderColView();
    openZipInMain(item, updatePreview, colIdx);
  } else if (lower.endsWith(".tar") || lower.endsWith(".tgz") || lower.endsWith(".gz")) {
    renderColView();
    openTarInMain(item, updatePreview, colIdx);
  } else {
    updatePreview(item);
    renderColView();
  }
});

elementEvt(mainContent, "contextmenu", (e) => {
  const itemEl = e.target.closest(".item");
  if (itemEl) {
    debug("[finder] item contextmenu", { props: itemEl.dataset });
    openCtx(e, itemEl, state);
  }
});

// ─── Fetch helpers ────────────────────────────────────────────────────────────

function _applyFetchResult(col, result) {
  if (result.error) {
    col.error = result.error;
  } else {
    col.items = sortItems(result.results);
    col.total = result.totalResults ?? col.items.length;
  }
  col.loading = false;
  col.loadingMore = false;
}

// ─── Navigation ───────────────────────────────────────────────────────────────

async function openFolder(parentColIdx, folderPath, folderLabel, itemPath) {
  const parentCol = state.finder.cols[parentColIdx];
  debug("[finder] openFolder", { parentColIdx, folderPath, folderLabel, itemPath });

  if (parentCol) {
    parentCol.selectedName = folderLabel;
    parentCol.selectedPath = itemPath ?? parentCol.path ?? "";
  }

  truncateCols(parentColIdx);
  clearPreview();
  state.finder.cols.push({ ...createEmptyCol(), path: folderPath, label: folderLabel, loading: true });
  renderColView();

  const result = await fetchResults("", 0, folderPath);
  debug("[finder] openFolder fetch done", {
    folderPath,
    itemCount: result.results?.length ?? null,
    error: result.error ?? null,
  });

  const newCol = state.finder.cols[parentColIdx + 1];
  if (newCol && newCol.path === folderPath) _applyFetchResult(newCol, result);

  renderColView();
}

async function loadMore(colIdx) {
  const col = state.finder.cols[colIdx];
  if (!col || col.loadingMore || col.loading) return;
  col.loadingMore = true;
  renderColView();

  const offset = col.items.length;
  const data = col.path === null
    ? await fetchResults(state.search.query, offset)
    : await fetchResults("", offset, col.path);

  if (data.error) {
    col.error = data.error;
  } else {
    col.items = col.items.concat(sortItems(data.results));
    col.total = data.totalResults ?? col.total;
  }

  col.loadingMore = false;
  renderColView();
}

// Replaces the entire column stack with a single root column at targetPath —
// unlike navigateColToPath, this drops any ancestor columns instead of preserving them.
export async function setFinderRoot(targetPath) {
  const norm = targetPath.replace(/\\+$/, "");
  debug("[finder] setFinderRoot", { norm });
  const label = norm.split("\\").findLast(Boolean) || norm;
  state.finder.cols = [{ ...createEmptyCol(), path: norm, label, loading: true }];
  state.finder.colWidths = state.finder.colWidths.slice(0, 1);
  clearPreview();
  renderColView();

  const result = await fetchResults("", 0, norm);
  const col = state.finder.cols[0];
  if (col && col.path === norm) {
    _applyFetchResult(col, result);
    renderColView();
  }
}

export async function navigateColToPath(targetPath) {
  const norm = targetPath.replace(/\\+$/, "");
  const colIdx = state.finder.cols.findIndex(
    (c) => c.path && c.path.toLowerCase() === norm.toLowerCase()
  );

  if (colIdx !== -1) {
    truncateCols(colIdx);
    state.finder.cols[colIdx].selectedName = null;
    clearPreview();
    renderColView();
    return;
  }

  const label = norm.split("\\").findLast(Boolean) || norm;
  state.finder.cols = [{ ...createEmptyCol(), path: norm, label, loading: true }];
  clearPreview();
  renderColView();

  const result = await fetchResults("", 0, norm);
  const col = state.finder.cols[0];
  if (col && col.path === norm) {
    _applyFetchResult(col, result);
    renderColView();
  }
}

// ─── Zip finder column API ────────────────────────────────────────────────────
// Called by zip-viewer to render zip contents as a finder column.
// onFolderOpen(name, path, colIdx) — navigate into a zip sub-directory.
// onFileOpen(name, path, colIdx)   — preview a zip entry.

export function openArchiveCol(parentColIdx, zipPath, zipLabel, items, onFolderOpen = null, onFileOpen = null, loading = false) {
  debug("[finder] openArchiveCol", { parentColIdx, zipPath, zipLabel, itemCount: items.length, loading });
  const parentCol = state.finder.cols[parentColIdx];
  if (parentCol) {
    parentCol.selectedName = zipLabel;
    parentCol.selectedPath = zipPath;
  }

  truncateCols(parentColIdx);
  clearPreview({ keepZipViewer: true });
  state.finder.cols.push({
    ...createEmptyCol(),
    path: zipPath,
    label: zipLabel,
    items,
    total: items.length,
    loading,
    onFolderOpen,
    onFileOpen,
  });
  renderColView();
}
