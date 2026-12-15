// TAR column viewer — column view integration
// Mirrors zip-viewer.js but for .tar / .tgz / .gz archives.

import { openTar, extractTarEntry } from "./tar.js";
import { debug, is, markArchiveVisited } from "../utils/utils.js";
import { fullPath } from "../utils/path.js";

/** One pane's TAR viewer: its own active-viewer state and selection callback. */
export function createTarViewerController(pane) {
  let _tv = null; // active viewer state
  let _onSelect = null; // callback: (item, opts) => void

  function isTarActive() {
    return _tv !== null;
  }

  function destroyTarViewer() {
    if (!_tv) return;
    debug("[tar-viewer] destroyTarViewer", { pane: pane.id });
    const tv = _tv;
    _tv = null;
    if (tv.blobUrl) URL.revokeObjectURL(tv.blobUrl);
    if (tv.colIdx !== null) {
      pane.controller.finder.truncateCols(tv.colIdx);
      pane.controller.finder.renderColView();
    }
    debug("[tar-viewer] destroyed", { pane: pane.id });
  }

  // ─── Public entry ─────────────────────────────────────────────────────────────

  function openTarInMain(item, onSelect, colIdx = null) {
    _onSelect = onSelect;
    _loadTar(item, colIdx);
  }

  // ─── Load ─────────────────────────────────────────────────────────────────────

  async function _loadTar(item, colIdx) {
    destroyTarViewer();
    markArchiveVisited(item.url);

    const tarPath = fullPath(item);

    const local = {
      url: item.url,
      entries: [],
      nodes: [],
      blobUrl: null,
      tarName: item.name,
      tarPath,
      colIdx,
    };

    debug("[tar-viewer] loading TAR", { pane: pane.id, url: item.url, name: item.name });

    // openArchiveCol calls clearPreview() → destroyTarViewer(), so _tv must be set after this.
    pane.controller.finder.openArchiveCol(colIdx, tarPath, item.name, [], null, null, true);

    _tv = local;

    try {
      const tar = await openTar(item.url);
      debug("[tar-viewer] TAR opened", { pane: pane.id, url: item.url, entries: tar.entries.length });
      if (local !== _tv) return;

      local.entries = tar.entries;
      local.nodes = _buildTree(tar.entries);

      const col = pane.finder.cols[colIdx + 1];
      if (col && col.path === tarPath) {
        const items = _nodeToFinderItems(local, 0);
        const { onFolderOpen, onFileOpen } = _makeHandlers(local, 0);
        col.loading = false;
        col.items = items;
        col.total = items.length;
        col.onFolderOpen = onFolderOpen;
        col.onFileOpen = onFileOpen;
        pane.controller.finder.renderColView();
      }

      debug("[tar-viewer] ready", { pane: pane.id, entries: local.entries.length, nodes: local.nodes.length });
    } catch (err) {
      if (local !== _tv) return;
      const col = pane.finder.cols[colIdx + 1];
      if (col && col.path === tarPath) {
        col.loading = false;
        col.error = `Failed to open archive: ${err.message}`;
        pane.controller.finder.renderColView();
      }
    }
  }

  // ─── Tree builder ─────────────────────────────────────────────────────────────
  // Converts a flat list of TAR entry paths into a node tree identical in shape
  // to the zip-viewer worker output: nodes[0] is root, children sorted folders-first.

  function _buildTree(entries) {
    const nodes = [{ name: "", parent: -1, children: [], entryIdx: -1 }];
    const pathMap = new Map([["", 0]]);

    for (let idx = 0; idx < entries.length; idx++) {
      const e = entries[idx];
      const parts = e.name.split("/").filter(Boolean);
      let path = "";
      let parent = 0;

      for (let pi = 0; pi < parts.length; pi++) {
        const part = parts[pi];
        const isLast = pi === parts.length - 1;
        path += "/" + part;

        if (pathMap.has(path)) {
          const eid = pathMap.get(path);
          if (isLast && nodes[eid].entryIdx === -1) nodes[eid].entryIdx = idx;
          parent = eid;
        } else {
          const nodeId = nodes.length;
          nodes.push({ name: part, parent, children: [], entryIdx: isLast ? idx : -1 });
          nodes[parent].children.push(nodeId);
          pathMap.set(path, nodeId);
          parent = nodeId;
        }
      }
    }

    let l = (i) => nodes[i].children.length;
    let n = (i) => nodes[i].name.toLowerCase();
    for (let n2 = 1; n2 < nodes.length; n2++) {
      if (!l(n2)) continue;
      nodes[n2].children.sort((a, b) => {
        const af = l(a) > 0;
        const bf = l(b) > 0;
        if (af !== bf) return af ? -1 : 1;
        const an = n(a);
        const bn = n(b);
        return an < bn ? -1 : an > bn ? 1 : 0;
      });
    }

    return nodes;
  }

  // ─── Finder mode helpers ──────────────────────────────────────────────────────

  function _nodeToFinderItems(local, nodeId) {
    return local.nodes[nodeId].children.map((childId) => {
      const node = local.nodes[childId];
      const isFolder = node.children.length > 0;
      const entry = !isFolder && node.entryIdx !== -1 ? local.entries[node.entryIdx] : null;
      return {
        name: node.name,
        type: isFolder ? "folder" : "file",
        path: String(childId),
        size: entry?.size != null ? String(entry.size) : "",
        date_modified: entry?.mtime ?? null,
      };
    });
  }

  function _makeHandlers(local, _nodeId) {
    return {
      onFolderOpen: (name, path, colIdx) => {
        if (local !== _tv) return;
        const childNodeId = Number.parseInt(path, 10);
        const parentPath = pane.finder.cols[colIdx]?.path || local.tarPath;
        _openNodeAsCol(local, colIdx, childNodeId, name, `${parentPath}/${name}`);
      },
      onFileOpen: (name, path, _colIdx) => {
        if (local !== _tv) return;
        const childNodeId = Number.parseInt(path, 10);
        const node = local.nodes[childNodeId];
        if (node && node.entryIdx !== -1) _previewEntry(local, node.entryIdx);
      },
    };
  }

  function _openNodeAsCol(local, parentColIdx, nodeId, label, colPath) {
    const items = _nodeToFinderItems(local, nodeId);
    const { onFolderOpen, onFileOpen } = _makeHandlers(local, nodeId);
    pane.controller.finder.openArchiveCol(parentColIdx, colPath, label, items, onFolderOpen, onFileOpen);
  }

  // ─── Image navigation (for navigateTar in preview) ───────────────────────────

  function navigateTar(delta, type) {
    if (!_tv) return;
    const local = _tv;

    // Find the currently selected entry across all finder cols
    const selCol = pane.finder.cols.find((c) => c.onFileOpen && c.selectedPath);
    if (!selCol) return;
    const selNodeId = Number.parseInt(selCol.selectedPath, 10);
    if (Number.isNaN(selNodeId)) return;

    const selNode = local.nodes[selNodeId];
    if (!selNode || selNode.children.length > 0) return;

    const siblings = local.nodes[selNode.parent].children;
    const imgIds = siblings.filter((id) => {
      const n = local.nodes[id];
      return n.children.length === 0 && n.entryIdx !== -1 && is(n.name, type);
    });

    const curIdx = imgIds.indexOf(selNodeId);
    if (curIdx === -1) return;
    const nextId = imgIds[curIdx + delta];
    if (nextId == null) return;

    const node = local.nodes[nextId];
    if (node && node.entryIdx !== -1) _previewEntry(local, node.entryIdx);
  }

  // ─── Entry extraction → preview pane ─────────────────────────────────────────

  async function _previewEntry(local, entryIdx) {
    if (local !== _tv || !_onSelect) return;

    const entry = local.entries[entryIdx];
    const name = entry.name.split("/").filter(Boolean).pop() || entry.name;

    _onSelect(
      { name, path: local.tarName, url: null, size: entry.size },
      { keepZipViewer: true, loading: true }
    );

    try {
      const bytes = await extractTarEntry(local.url, entry);
      if (local !== _tv) return;

      if (local.blobUrl) URL.revokeObjectURL(local.blobUrl);
      local.blobUrl = URL.createObjectURL(new Blob([bytes]));

      _onSelect(
        { name, path: local.tarName, url: local.blobUrl, size: entry.size },
        { keepZipViewer: true }
      );
    } catch (err) {
      if (local === _tv) {
        _onSelect(
          { name, path: local.tarName, url: null, size: 0 },
          { keepZipViewer: true, error: err.message }
        );
      }
    }
  }

  return { isTarActive, destroyTarViewer, openTarInMain, navigateTar };
}
