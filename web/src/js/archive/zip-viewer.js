// ZIP column viewer — main-content area
// Backend: zip.js (fsd's /fs/zip lists the zip; an entry is a range of it, unpacked in WebAssembly)

import { openZip, extractEntry } from "./zip.js";
import { q, elementEvt, removeClass } from "../utils/dom.js";
import { escHtml, debug, is, markArchiveVisited } from "../utils/utils.js";
import { html } from "../utils/html.js";
import { makeInlineWorker } from "../utils/worker.js";
import { fullPath } from "../utils/path.js";

const ROW_H = 24;
const BUFFER = 3;

// ─── Inline tree-builder worker (one shared instance; a stateless unzip-index service keyed by
// request id, so both panes can safely use it at once) ───────────────────────
// Input: string[] of filenames from central directory
// Output: flat node array  { name, parent, children[], entryIndex }
// entryIndex = index into zipEntries[], -1 for directories

const WORKER_CODE = `
self.onmessage = function(e) {
  var id = e.data.id;
  var filenames = e.data.filenames;
  var nodes = [{ name: '', parent: -1, children: [], entryIndex: -1 }];
  var pathMap = new Map();
  pathMap.set('', 0);
  for (var idx = 0; idx < filenames.length; idx++) {
    var fn = filenames[idx];
    if (!fn) continue;
    var parts = fn.split('/');
    var path = '';
    var parent = 0;
    for (var pi = 0; pi < parts.length; pi++) {
      var part = parts[pi];
      if (!part) continue;
      var isLast = true;
      for (var pj = pi + 1; pj < parts.length; pj++) {
        if (parts[pj]) { isLast = false; break; }
      }
      path += '/' + part;
      if (pathMap.has(path)) {
        var eid = pathMap.get(path);
        if (isLast && nodes[eid].entryIndex === -1) nodes[eid].entryIndex = idx;
        parent = eid;
      } else {
        var node = { name: part, parent: parent, children: [], entryIndex: isLast ? idx : -1 };
        var nid = nodes.length;
        nodes.push(node);
        nodes[parent].children.push(nid);
        pathMap.set(path, nid);
        parent = nid;
      }
    }
  }
  for (var n = 1; n < nodes.length; n++) {
    if (!nodes[n].children.length) continue;
    nodes[n].children.sort(function(a, b) {
      var af = nodes[a].children.length > 0, bf = nodes[b].children.length > 0;
      if (af !== bf) return af ? -1 : 1;
      var an = nodes[a].name.toLowerCase(), bn = nodes[b].name.toLowerCase();
      return an < bn ? -1 : an > bn ? 1 : 0;
    });
  }
  self.postMessage({ id: id, nodes: nodes });
};
`;

let _worker = null;
let _workerReqId = 0;
const _workerPending = new Map(); // id → resolve

function _getWorker() {
  if (!_worker) {
    _worker = makeInlineWorker(WORKER_CODE);
    _worker.onmessage = ({ data: { id, nodes } }) => {
      const resolve = _workerPending.get(id);
      if (resolve) {
        _workerPending.delete(id);
        resolve(nodes);
      }
    };
  }
  return _worker;
}

/** One pane's ZIP viewer: its own active-viewer state, snapshot and selection callback. */
export function createZipViewerController(pane) {
  let _zv = null; // active viewer state
  let _snap = null; // saved DOM snapshot for restore
  let _onSelect = null; // callback: (item, opts) => void

  function isZipActive() {
    return _zv !== null;
  }

  function navigateZip(delta, type) {
    if (!_zv) return;
    debug("[zip-viewer] navigateZip", { pane: pane.id, delta, type });
    const local = _zv;

    const selNodeId = local.selectedPath[local.selectedPath.length - 1];
    if (selNodeId == null) {
      debug("[zip-viewer] navigateZip: no selected node");
      return;
    }
    const selNode = local.nodes[selNodeId];
    if (!selNode || selNode.children.length > 0) {
      debug("[zip-viewer] navigateZip: selected node is not a file");
      return;
    }

    const siblings = local.nodes[selNode.parent].children;
    const imgIds = siblings.filter((id) => {
      const n = local.nodes[id];
      return n.children.length === 0 && n.entryIndex !== -1 && is(n.name, type);
    });

    const curIdx = imgIds.indexOf(selNodeId);
    if (curIdx === -1) {
      debug("[zip-viewer] navigateZip: selected node not found in image list");
      return;
    }
    const nextId = imgIds[curIdx + delta];
    if (nextId == null) {
      debug("[zip-viewer] navigateZip: no next node");
      return;
    }

    const colIndex = local.selectedPath.length - 1;
    _selectNode(local, nextId, colIndex);
  }

  function destroyZipViewer() {
    if (!_zv) return;
    debug("[zip-viewer] destroyZipViewer", { pane: pane.id });
    const zv = _zv;
    _zv = null;
    if (zv.blobUrl) URL.revokeObjectURL(zv.blobUrl);
    if (!zv.columnMode) {
      _restoreSnapshot();
    } else if (zv.colIdx !== null) {
      // Remove the zip col(s) so a stuck loading spinner never lingers.
      pane.controller.finder.truncateCols(zv.colIdx);
      pane.controller.finder.renderColView();
    }
    debug("[zip-viewer] destroyed", { pane: pane.id });
  }

  // ─── Public entry ─────────────────────────────────────────────────────────────

  function openZipInMain(item, onSelect, colIdx = null) {
    _onSelect = onSelect;
    _loadZip(item, colIdx);
  }

  // ─── Load ─────────────────────────────────────────────────────────────────────

  async function _loadZip(item, colIdx) {
    destroyZipViewer();
    markArchiveVisited(item.url);

    const columnMode = colIdx !== null;
    // Full path used as the column identity to guard stale async updates.
    const zipPath = fullPath(item);

    const local = {
      url: item.url,
      zipEntries: [],
      nodes: [],
      selectedPath: [], // overlay mode only
      blobUrl: null,
      zipName: item.name,
      zipPath,
      columnMode,
      colIdx,
      finderEl: null, // overlay mode: the zip-main-finder element
    };

    const mainContent = q(".main-content", pane.rootEl);
    const resultCount = q(".result-count", pane.rootEl);

    debug("[zip-viewer] loading ZIP", { pane: pane.id, url: item.url, name: item.name, columnMode });
    if (columnMode) {
      // openArchiveCol calls clearPreview() → destroyZipViewer(), so _zv must be set after this.
      pane.controller.finder.openArchiveCol(colIdx, zipPath, item.name, [], null, null, true);
    } else {
      _saveSnapshot(mainContent, resultCount);
      _renderZipAddress(item.name);
      mainContent.innerHTML = html`<div class="fcp-loading">
        <div class="spinner"></div>
        <span>Reading ZIP index…</span>
      </div>`;
    }

    _zv = local;

    try {
      const zip = await openZip(item.url);
      debug("[zip-viewer] ZIP opened", { pane: pane.id, url: item.url, entries: zip.entries.length });
      if (local !== _zv) return;

      local.zipEntries = zip.entries;

      if (!columnMode) {
        mainContent.innerHTML = html`<div class="fcp-loading">
          <div class="spinner"></div>
          <span>Building tree…</span>
        </div>`;
      }

      local.nodes = await new Promise((resolve) => {
        const id = _workerReqId++;
        _workerPending.set(id, resolve);
        _getWorker().postMessage({ id, filenames: local.zipEntries.map((e) => e.filename) });
      });
      if (local !== _zv) return;

      if (columnMode) {
        const col = pane.finder.cols[colIdx + 1];
        if (col && col.path === zipPath) {
          const items = _nodeToFinderItems(local, 0);
          const { onFolderOpen, onFileOpen } = _makeZipColHandlers(local, 0);
          col.loading = false;
          col.items = items;
          col.total = items.length;
          col.onFolderOpen = onFolderOpen;
          col.onFileOpen = onFileOpen;
          pane.controller.finder.renderColView();
        }
      } else {
        const total = local.nodes.length - 1;
        if (resultCount) resultCount.textContent = `${total.toLocaleString()} entries`;
        mainContent.innerHTML = "";
        const finder = document.createElement("div");
        finder.className = "zip-main-finder";
        mainContent.appendChild(finder);
        local.finderEl = finder;
        _renderColumns(local, local.finderEl);
      }

      debug("[zip-viewer] ready", {
        pane: pane.id,
        entries: local.zipEntries.length,
        nodes: local.nodes.length,
        columnMode,
      });
    } catch (err) {
      if (local !== _zv) return;
      if (columnMode) {
        const col = pane.finder.cols[colIdx + 1];
        if (col && col.path === zipPath) {
          col.loading = false;
          col.error = `Failed to open ZIP: ${err.message}`;
          pane.controller.finder.renderColView();
        }
      } else {
        mainContent.innerHTML = html`<div class="state-box">
          <span>Failed to open ZIP: ${escHtml(err.message)}</span>
        </div>`;
      }
    }
  }

  // ─── Finder mode helpers ──────────────────────────────────────────────────────

  function _nodeToFinderItems(local, nodeId) {
    return local.nodes[nodeId].children.map((childId) => {
      const node = local.nodes[childId];
      const isFolder = node.children.length > 0;
      const entry = !isFolder && node.entryIndex !== -1 ? local.zipEntries[node.entryIndex] : null;
      return {
        name: node.name,
        type: isFolder ? "folder" : "file",
        path: String(childId), // nodeId encoded as path for callback lookup
        size: entry ? String(entry.uncompressedSize) : "",
        date_modified: null,
      };
    });
  }

  function _makeZipColHandlers(local, _nodeId) {
    return {
      onFolderOpen: (name, path, colIdx) => {
        debug("[zip-viewer] folder open", { pane: pane.id, name, path, colIdx, local });
        if (local !== _zv) return;
        const childNodeId = Number.parseInt(path, 10);
        const parentPath = pane.finder.cols[colIdx]?.path || local.zipPath;
        _openNodeAsCol(local, colIdx, childNodeId, name, `${parentPath}/${name}`);
      },
      onFileOpen: (name, path, _colIdx) => {
        debug("[zip-viewer] file open", { pane: pane.id, name, path, _colIdx, local });
        if (local !== _zv) return;
        const childNodeId = Number.parseInt(path, 10);
        const node = local.nodes[childNodeId];
        if (node && node.entryIndex !== -1) {
          local.selectedPath = [childNodeId];
          _previewEntry(local, node.entryIndex);
        }
      },
    };
  }

  function _openNodeAsCol(local, parentColIdx, nodeId, label, colPath) {
    const items = _nodeToFinderItems(local, nodeId);
    const { onFolderOpen, onFileOpen } = _makeZipColHandlers(local, nodeId);
    debug("[zip-viewer] openNodeAsCol", {
      pane: pane.id,
      parentColIdx,
      nodeId,
      label,
      itemCount: items.length,
      colPath,
    });
    pane.controller.finder.openArchiveCol(parentColIdx, colPath, label, items, onFolderOpen, onFileOpen);
  }

  // ─── Address bar (overlay mode only) ─────────────────────────────────────────

  function _renderZipAddress(zipName) {
    const bc = q(".breadcrumb", pane.rootEl);
    q(".address-bar", pane.rootEl)?.classList.remove("in-folder");
    if (!bc) return;
    bc.style.display = "";

    const backBtn = document.createElement("button");
    backBtn.className = "crumb";
    backBtn.textContent = "← Back";
    elementEvt(backBtn, "click", () => destroyZipViewer());

    const sep = document.createElement("span");
    sep.className = "crumb-sep";
    sep.textContent = ">";

    const label = document.createElement("span");
    label.className = "crumb active";
    label.textContent = `📦 ${zipName}`;

    bc.innerHTML = "";
    bc.appendChild(backBtn);
    bc.appendChild(sep);
    bc.appendChild(label);

    const editBtn = q(".addr-edit-btn", pane.rootEl);
    if (editBtn) editBtn.style.display = "none";
    removeClass(q(".path-input", pane.rootEl), "visible");
  }

  // ─── Snapshot save / restore (overlay mode only) ─────────────────────────────

  function _saveSnapshot(mainContent, resultCount) {
    const bc = q(".breadcrumb", pane.rootEl);
    q(".address-bar", pane.rootEl)?.classList.remove("in-folder");
    const editBtn = q(".addr-edit-btn", pane.rootEl);
    _snap = {
      mainHtml: mainContent?.innerHTML ?? "",
      countText: resultCount?.textContent ?? "",
      bcHtml: bc?.innerHTML ?? "",
      bcDisplay: bc?.style.display ?? "",
      editDisplay: editBtn?.style.display ?? "",
    };
  }

  function _restoreSnapshot() {
    if (!_snap) return;
    const mainContent = q(".main-content", pane.rootEl);
    const resultCount = q(".result-count", pane.rootEl);
    const bc = q(".breadcrumb", pane.rootEl);
    q(".address-bar", pane.rootEl)?.classList.remove("in-folder");
    const editBtn = q(".addr-edit-btn", pane.rootEl);

    if (mainContent) mainContent.innerHTML = _snap.mainHtml;
    if (resultCount) resultCount.textContent = _snap.countText;
    if (bc) {
      bc.innerHTML = _snap.bcHtml;
      bc.style.display = _snap.bcDisplay;
    }
    if (editBtn) editBtn.style.display = _snap.editDisplay;
    _snap = null;
  }

  // ─── Virtualized column rendering (overlay mode only) ────────────────────────

  function _renderColumns(local, finder) {
    finder.innerHTML = "";
    const renders = [];
    let parentId = 0;

    for (let colIndex = 0; colIndex <= local.selectedPath.length; colIndex++) {
      const { el, render } = _createColumn(local, parentId, colIndex);
      finder.appendChild(el);
      renders.push(render);
      if (local.selectedPath[colIndex] == null) break;
      parentId = local.selectedPath[colIndex];
    }

    renders.forEach((r) => r());
    finder.scrollLeft = finder.scrollWidth;
  }

  function _createColumn(local, nodeId, colIndex) {
    const childIds = local.nodes[nodeId].children;

    const el = document.createElement("div");
    el.className = "zip-col";

    const spacer = document.createElement("div");
    spacer.style.height = `${childIds.length * ROW_H}px`;
    el.appendChild(spacer);

    const pool = new Map();

    function render() {
      const scrollTop = el.scrollTop;
      const height = el.clientHeight || 400;
      const start = Math.max(0, Math.floor(scrollTop / ROW_H) - BUFFER);
      const end = Math.min(childIds.length, Math.ceil((scrollTop + height) / ROW_H) + BUFFER);

      for (const [i, item] of pool) {
        if (i < start || i >= end) {
          item.remove();
          pool.delete(i);
        }
      }

      for (let i = start; i < end; i++) {
        if (pool.has(i)) continue;
        const childId = childIds[i];
        const node = local.nodes[childId];
        const isFolder = node.children.length > 0;
        const isSelected = local.selectedPath[colIndex] === childId;

        const item = document.createElement("div");
        item.className = "zip-item" + (isFolder ? " folder" : "") + (isSelected ? " selected" : "");
        item.style.top = `${i * ROW_H}px`;
        item.textContent = node.name;
        item.onclick = () => _selectNode(local, childId, colIndex);

        el.appendChild(item);
        pool.set(i, item);
      }
    }

    elementEvt(el, "scroll", render, { passive: true });
    return { el, render };
  }

  function _selectNode(local, nodeId, colIndex) {
    if (local !== _zv) return;
    local.selectedPath = local.selectedPath.slice(0, colIndex);
    local.selectedPath[colIndex] = nodeId;

    if (local.finderEl) _renderColumns(local, local.finderEl);

    const node = local.nodes[nodeId];
    if (node.children.length === 0 && node.entryIndex !== -1) {
      _previewEntry(local, node.entryIndex);
    }
  }

  // ─── Entry extraction → preview pane ─────────────────────────────────────────

  async function _previewEntry(local, entryIndex) {
    if (local !== _zv || !_onSelect) return;

    const entry = local.zipEntries[entryIndex];
    const name = entry.filename.split("/").filter(Boolean).pop() || entry.filename;

    // Show loading state in preview pane immediately
    _onSelect(
      { name, path: local.zipName, url: null, size: entry.uncompressedSize },
      { keepZipViewer: true, loading: true }
    );

    // fsd names the method; WebAssembly's reader gives its number.
    const c = entry.compression;
    const method = typeof c === "string" ? c : c === 0 ? "STORED" : c === 8 ? "DEFLATE" : `method-${c}`;
    console.log(`[zip] preview "${name}" — ${method}, compressed=${entry.compressedSize}, uncompressed=${entry.uncompressedSize} (${((entry.compressedSize / entry.uncompressedSize) * 100).toFixed(1)}%)`);

    try {
      // Range-fetch only this entry's compressed data, decompress in browser
      const t0 = performance.now();
      const bytes = await extractEntry(local.url, entry);
      console.log(`[zip] "${name}" extracted in ${(performance.now() - t0).toFixed(0)} ms, bytes=${bytes.byteLength}`);
      if (local !== _zv) return;

      if (local.blobUrl) URL.revokeObjectURL(local.blobUrl);
      local.blobUrl = URL.createObjectURL(new Blob([bytes]));

      _onSelect(
        { name, path: local.zipName, url: local.blobUrl, size: entry.uncompressedSize },
        { keepZipViewer: true }
      );
    } catch (err) {
      if (local === _zv) {
        _onSelect(
          { name, path: local.zipName, url: null, size: 0 },
          { keepZipViewer: true, error: err.message }
        );
      }
    }
  }

  return { isZipActive, navigateZip, destroyZipViewer, openZipInMain };
}
