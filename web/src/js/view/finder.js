import { q, qa, elementEvt, addClass, removeClass } from "../utils/dom.js";
import { escHtml, debug, is, getIcon, openCtx, isArchiveVisited, PAGE_SIZE } from "../utils/utils.js";
import { downloadUrl, fetchResults } from "../server/fetch.js";
import { isSelected, toggleSelection } from "../files/selection.js";
import { html } from "../utils/html.js";
import { joinPath } from "../utils/path.js";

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

/** One pane's column (Finder-style) view: its columns, key navigation and resizing. */
export function createFinderController(pane) {
  const mainEl = pane.rootEl;
  const mainContent = () => q(".main-content", mainEl);

  // The column the keys act in, for this pane: the one last clicked or moved to.
  let _keyCol = null;

  function truncateCols(upToIdx) {
    debug("[finder] truncateCols", { pane: pane.id, upToIdx });
    pane.finder.cols = pane.finder.cols.slice(0, upToIdx + 1);
    pane.finder.colWidths = pane.finder.colWidths.slice(0, upToIdx + 1);
  }

  // ─── Column resizing ──────────────────────────────────────────────────────────

  function initColResizing() {
    let resizing = null;

    elementEvt(mainEl, "mousedown", (e) => {
      const colHandle = e.target.closest(".col-resize");
      if (!colHandle) return;

      e.preventDefault();
      const col = colHandle.closest(".col");
      const idx = Number.parseInt(colHandle.dataset.colIdx, 10);
      resizing = { idx, startX: e.clientX, startW: col.offsetWidth };
      debug("[finder] col-resize start", { pane: pane.id, colIdx: idx, startW: resizing.startW });
      addClass(document.body, "col-resizing");
    });

    elementEvt(document, "mousemove", (e) => {
      if (!resizing) return;
      const newW = Math.max(160, resizing.startW + e.clientX - resizing.startX);
      pane.finder.colWidths[resizing.idx] = newW;
      const colEl = q(`.col[data-col-idx="${resizing.idx}"]`, mainContent());
      if (colEl) {
        colEl.style.width = newW + "px";
        colEl.style.minWidth = newW + "px";
      }
    });

    elementEvt(document, "mouseup", () => {
      if (!resizing) return;
      debug("[finder] col-resize end", {
        pane: pane.id,
        colIdx: resizing.idx,
        finalW: pane.finder.colWidths[resizing.idx],
      });
      resizing = null;
      removeClass(document.body, "col-resizing");
    });
  }

  // ─── Render ───────────────────────────────────────────────────────────────────

  function _colLabel(col) {
    return col.path
      ? col.label
      : pane.search.query
        ? `"${pane.search.query}"`
        : "Browse";
  }

  // What a column's rows are drawn from. The item selected isn't part of it: it's marked on the
  // rows already drawn (`_markSelected`), so a click or an arrow key doesn't draw them all again.
  function _colKey(col) {
    return `${col.loading}|${col.error}|${col.total}|${col.loadingMore}`;
  }

  /** Marks the row of `col`'s selected item in `el`, the column drawn, and unmarks the one before. */
  function _markSelected(el, col) {
    const want = col.selectedName == null ? "" : `${col.selectedPath ?? ""}\u0000${col.selectedName}`;
    if (el.dataset.sel === want) return;
    el.dataset.sel = want;
    q(".item.selected", el)?.classList.remove("selected");
    if (!want) return;
    const name = CSS.escape(col.selectedName);
    const path = CSS.escape(col.selectedPath ?? "");
    // A search's column lists items of many folders; a folder's has no path on its rows to match.
    const row =
      q(`.item[data-name="${name}"][data-path="${path}"]`, el) ?? q(`.item[data-name="${name}"]`, el);
    row?.classList.add("selected");
  }

  /**
   * Draws `col` into `el`'s rows: only the rows added when it grew by more of the same ("Load
   * more"), else all of them.
   */
  function _drawRows(el, col, colIdx) {
    const inner = q(".col-inner", el);
    const drawn = el._drawn;
    const grew =
      drawn &&
      !col.loading &&
      !col.error &&
      drawn.count > 0 &&
      col.items.length >= drawn.count &&
      col.items[0] === drawn.first &&
      col.items[drawn.count - 1] === drawn.last;
    if (grew) {
      q(".load-more", inner)?.remove();
      inner.insertAdjacentHTML(
        "beforeend",
        _rowsHtml(col, colIdx, drawn.count) + _loadMoreHtml(col, colIdx)
      );
    } else {
      inner.innerHTML = renderColInner(col, colIdx);
    }
    el._drawn = {
      count: col.items.length,
      first: col.items[0],
      last: col.items[col.items.length - 1],
    };
    delete el.dataset.sel;
  }

  function renderColView() {
    debug("[finder] renderColView", { pane: pane.id, cols: pane.finder.cols.map((c) => ({ path: c.path, itemCount: c.items.length })) });
    const { cols } = pane.finder;

    const lastPathCol = [...cols].reverse().find((c) => c.path);
    pane.controller.address.updateColViewAddress(lastPathCol?.path ?? null);

    // Bootstrap scaffold once; survives across incremental updates.
    let wrap = q("#cols", mainContent());
    if (!wrap) {
      mainContent().innerHTML = html`<div class="wrap"><div class="cols-wrap" id="cols"></div></div>`;
      wrap = q("#cols", mainContent());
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
        // The same rows: as many, the same first and last (new items of the same number, as a
        // search's answer again, are drawn again).
        const d = el._drawn;
        const same =
          el.dataset.colKey === key &&
          d?.count === col.items.length &&
          d.first === col.items[0] &&
          d.last === col.items[col.items.length - 1];
        if (!same) {
          el.dataset.colKey = key;
          _drawRows(el, col, i);
        }
        _markSelected(el, col);
      } else {
        const colW = pane.finder.colWidths[i] ?? 220;
        const tmp = document.createElement("div");
        tmp.innerHTML = renderCol({ colIdx: i, label: _colLabel(col), colW, innerHtml: renderColInner(col, i) });
        const colEl = tmp.firstElementChild;
        colEl.dataset.colKey = key;
        colEl._drawn = {
          count: col.items.length,
          first: col.items[0],
          last: col.items[col.items.length - 1],
        };
        _markSelected(colEl, col);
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

    return _rowsHtml(col, colIdx, 0) + _loadMoreHtml(col, colIdx);
  }

  /** The rows of `col`'s items from the `from`th. The selected one is marked by `_markSelected`. */
  function _rowsHtml(col, colIdx, from) {
    const isSearchCol = col.path === null;
    return col.items
      .slice(from)
      .map((item) => {
        const name = item.name || "";
        const itemPath = item.path || "";
        const isFolder = item.type === "folder";
        const url = downloadUrl(item);
        const visited = isArchiveVisited(url) ? " zip-visited" : "";
        const dlSel = isSelected(pane, { name, path: itemPath }) ? " sel-active" : "";
        const pathLine =
          isSearchCol && itemPath
            ? html`<span class="item-path">${escHtml(itemPath)}</span>`
            : "";
        return html`<div
          class="item${visited}${dlSel}"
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
  }

  /** The "… n more" row at the end of `col`, while there's more to load. */
  function _loadMoreHtml(col, colIdx) {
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

    return loadMore;
  }

  // ─── Persistent event delegation (registered once per pane, survives innerHTML replacement)

  elementEvt(mainContent(), "click", (e) => {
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
      const wrap = q("#cols", mainContent());
      q(`.col[data-col-idx="${colIdx - 1}"]`, wrap)
        ?.scrollIntoView({ behavior: "smooth", inline: "start", block: "nearest" });
      debug("[finder] back btn", { pane: pane.id, colIdx });
      return;
    }

    // Checkbox in finder item — toggle selection without opening
    const cbLabel = e.target.closest(".sel-check-finder");
    if (cbLabel) {
      e.preventDefault();
      const itemEl = cbLabel.closest(".item");
      if (itemEl) {
        const { name, path, url, size, type } = itemEl.dataset;
        toggleSelection(pane, { name, path, url, size, type });
        const sel = isSelected(pane, { name, path });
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
    _keyCol = colIdx;
    debug("[finder] item click", { pane: pane.id, colIdx, name, path, type, url });

    // Ctrl/Meta+click → toggle selection without navigating
    if (e.ctrlKey || e.metaKey) {
      e.preventDefault();
      toggleSelection(pane, { name, path, url, size, type });
      const sel = isSelected(pane, { name, path });
      itemEl.classList.toggle("sel-active", sel);
      const cb = q(".sel-check-finder-input", itemEl);
      if (cb) cb.checked = sel;
      return;
    }

    if (type === "folder") {
      const colState = pane.finder.cols[colIdx];
      if (colState?.onFolderOpen) {
        colState.onFolderOpen(name, path, colIdx);
      } else {
        openFolder(colIdx, joinPath(path, name), name, path);
      }
      return;
    }

    truncateCols(colIdx);
    const colState = pane.finder.cols[colIdx];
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

    const { preview } = pane.controller;
    const lower = name.toLowerCase();
    if (lower.endsWith(".zip")) {
      renderColView();
      pane.controller.archive.openZipInMain(item, preview.updatePreview, colIdx);
    } else if (lower.endsWith(".tar") || lower.endsWith(".tgz") || lower.endsWith(".gz")) {
      renderColView();
      pane.controller.archive.openTarInMain(item, preview.updatePreview, colIdx);
    } else {
      preview.updatePreview(item);
      renderColView();
    }
  });

  elementEvt(mainContent(), "contextmenu", (e) => {
    const itemEl = e.target.closest(".item");
    if (itemEl) {
      debug("[finder] item contextmenu", { pane: pane.id, props: itemEl.dataset });
      openCtx(e, itemEl, pane);
    }
  });

  // ─── Fetch helpers ────────────────────────────────────────────────────────────

  function _applyFetchResult(col, result) {
    if (result.error) {
      col.error = result.error;
    } else {
      // In the order chosen, as fsd or the folder's listing gave it (`sortedItems`).
      col.items = result.results;
      col.total = result.totalResults ?? col.items.length;
    }
    col.loading = false;
    col.loadingMore = false;
  }

  // ─── Navigation ───────────────────────────────────────────────────────────────

  async function openFolder(parentColIdx, folderPath, folderLabel, itemPath) {
    const parentCol = pane.finder.cols[parentColIdx];
    debug("[finder] openFolder", { pane: pane.id, parentColIdx, folderPath, folderLabel, itemPath });

    if (parentCol) {
      parentCol.selectedName = folderLabel;
      parentCol.selectedPath = itemPath ?? parentCol.path ?? "";
    }

    truncateCols(parentColIdx);
    pane.controller.preview.clearPreview();
    pane.finder.cols.push({ ...createEmptyCol(), path: folderPath, label: folderLabel, loading: true });
    renderColView();

    const result = await fetchResults("", 0, folderPath, PAGE_SIZE, pane);
    debug("[finder] openFolder fetch done", {
      pane: pane.id,
      folderPath,
      itemCount: result.results?.length ?? null,
      error: result.error ?? null,
    });

    const newCol = pane.finder.cols[parentColIdx + 1];
    if (newCol && newCol.path === folderPath) _applyFetchResult(newCol, result);

    renderColView();
  }

  async function loadMore(colIdx) {
    const col = pane.finder.cols[colIdx];
    if (!col || col.loadingMore || col.loading) return;
    col.loadingMore = true;
    renderColView();

    const offset = col.items.length;
    const data = col.path === null
      ? await fetchResults(pane.search.query, offset, null, PAGE_SIZE, pane)
      : await fetchResults("", offset, col.path, PAGE_SIZE, pane);

    if (data.error) {
      col.error = data.error;
    } else {
      col.items = col.items.concat(data.results);
      col.total = data.totalResults ?? col.total;
    }

    col.loadingMore = false;
    renderColView();
  }

  // Replaces the entire column stack with a single root column at targetPath —
  // unlike navigateColToPath, this drops any ancestor columns instead of preserving them.
  async function setFinderRoot(targetPath) {
    const norm = targetPath.replace(/\\+$/, "");
    debug("[finder] setFinderRoot", { pane: pane.id, norm });
    const label = norm.split("\\").findLast(Boolean) || norm;
    pane.finder.cols = [{ ...createEmptyCol(), path: norm, label, loading: true }];
    pane.finder.colWidths = pane.finder.colWidths.slice(0, 1);
    pane.controller.preview.clearPreview();
    renderColView();

    const result = await fetchResults("", 0, norm, PAGE_SIZE, pane);
    const col = pane.finder.cols[0];
    if (col && col.path === norm) {
      _applyFetchResult(col, result);
      renderColView();
    }
  }

  async function navigateColToPath(targetPath) {
    const norm = targetPath.replace(/\\+$/, "");
    const colIdx = pane.finder.cols.findIndex(
      (c) => c.path && c.path.toLowerCase() === norm.toLowerCase()
    );

    if (colIdx !== -1) {
      truncateCols(colIdx);
      pane.finder.cols[colIdx].selectedName = null;
      pane.controller.preview.clearPreview();
      renderColView();
      return;
    }

    const label = norm.split("\\").findLast(Boolean) || norm;
    pane.finder.cols = [{ ...createEmptyCol(), path: norm, label, loading: true }];
    pane.controller.preview.clearPreview();
    renderColView();

    const result = await fetchResults("", 0, norm, PAGE_SIZE, pane);
    const col = pane.finder.cols[0];
    if (col && col.path === norm) {
      _applyFetchResult(col, result);
      renderColView();
    }
  }

  /**
   * Lists again each folder's column for which `changed(path)` holds (all by default), as many of
   * its items as it showed, after its files changed. The selection, and the columns after, stay.
   */
  async function refreshCols(changed = () => true) {
    const cols = pane.finder.cols.filter((c) => c.path && !c.onFolderOpen && !c.onFileOpen && !c.loading && changed(c.path));
    await Promise.all(
      cols.map(async (col) => {
        const result = await fetchResults("", 0, col.path, Math.max(PAGE_SIZE, col.items.length), pane);
        if (!pane.finder.cols.includes(col) || result.error) return;
        col.items = result.results;
        col.total = result.totalResults ?? col.items.length;
      })
    );
    if (cols.length) renderColView();
  }

  // ─── Keys: ↑ ↓ through a column, ← to the one before, → into the folder picked

  /** The column the keys act in: the one last moved to, else the last with an item picked. */
  function keyColumn() {
    const cols = pane.finder.cols;
    if (_keyCol != null && _keyCol < cols.length) return _keyCol;
    for (let i = cols.length - 1; i >= 0; i--) if (cols[i].selectedName != null) return i;
    return cols.length ? 0 : null;
  }

  /** The rows drawn for column `i`. */
  const colRows = (i) => [...qa(`.col[data-col-idx="${i}"] .item`, q("#cols", mainContent()) ?? mainContent())];

  /** The item picked in the keys' column, as its list has it. */
  function keyItem() {
    const i = keyColumn();
    const col = i == null ? null : pane.finder.cols[i];
    if (!col || col.selectedName == null) return null;
    return (
      col.items.find((it) => it.name === col.selectedName && (it.path ?? "") === (col.selectedPath ?? "")) ??
      col.items.find((it) => it.name === col.selectedName) ??
      null
    );
  }

  /** Picks `row` of column `i` as a click does, and keeps it in sight. */
  function pickRow(i, row) {
    if (!row) return;
    _keyCol = i;
    row.click();
    // A folder's column is added as it opens; the row to keep in sight is the one in this column.
    colRows(i).find((r) => r.dataset.name === row.dataset.name && r.dataset.path === row.dataset.path)?.scrollIntoView({ block: "nearest" });
  }

  /** Handles a key in the column view; whether it did. */
  function columnKey(e) {
    const i = keyColumn();
    if (i == null) return false;
    const rows = colRows(i);
    const at = rows.findIndex((r) => r.classList.contains("selected"));
    switch (e.key) {
      case "ArrowDown":
        pickRow(i, rows[at + 1] ?? (at < 0 ? rows[0] : null));
        return true;
      case "ArrowUp":
        pickRow(i, at > 0 ? rows[at - 1] : at < 0 ? rows.at(-1) : null);
        return true;
      case "Home":
        pickRow(i, rows[0]);
        return true;
      case "End":
        pickRow(i, rows.at(-1));
        return true;
      case "ArrowRight":
      case "Enter": {
        // Into the folder picked: its column's first row, once it's listed.
        if (at < 0 || rows[at].dataset.type !== "folder") return e.key === "ArrowRight";
        const next = pane.finder.cols[i + 1];
        if (next && !next.loading) pickRow(i + 1, colRows(i + 1)[0]);
        return true;
      }
      case "ArrowLeft": {
        if (i === 0) return true;
        // Back to the folder this column lists, which stays picked; what was picked here isn't.
        const col = pane.finder.cols[i];
        col.selectedName = null;
        col.selectedPath = null;
        truncateCols(i);
        pane.controller.preview.clearPreview();
        _keyCol = i - 1;
        renderColView();
        colRows(i - 1).find((r) => r.classList.contains("selected"))?.scrollIntoView({ block: "nearest" });
        return true;
      }
    }
    return false;
  }

  // ─── Zip/tar finder column API ────────────────────────────────────────────────
  // Called by zip-viewer/tar-viewer to render archive contents as a finder column.
  // onFolderOpen(name, path, colIdx) — navigate into an archive sub-directory.
  // onFileOpen(name, path, colIdx)   — preview an archive entry.

  function openArchiveCol(parentColIdx, archivePath, archiveLabel, items, onFolderOpen = null, onFileOpen = null, loading = false) {
    debug("[finder] openArchiveCol", { pane: pane.id, parentColIdx, archivePath, archiveLabel, itemCount: items.length, loading });
    const parentCol = pane.finder.cols[parentColIdx];
    if (parentCol) {
      parentCol.selectedName = archiveLabel;
      parentCol.selectedPath = archivePath;
    }

    truncateCols(parentColIdx);
    pane.controller.preview.clearPreview({ keepZipViewer: true });
    pane.finder.cols.push({
      ...createEmptyCol(),
      path: archivePath,
      label: archiveLabel,
      items,
      total: items.length,
      loading,
      onFolderOpen,
      onFileOpen,
    });
    renderColView();
  }

  initColResizing();

  return {
    truncateCols,
    renderColView,
    openFolder,
    setFinderRoot,
    navigateColToPath,
    refreshCols,
    keyColumn,
    colRows,
    keyItem,
    pickRow,
    columnKey,
    openArchiveCol,
  };
}
