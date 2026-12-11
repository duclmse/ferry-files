import {
  escHtml, fmtSize, getFileExt, debug, is, ICON_MAP, getFileType, getPreviewType,
  showToast, initSwipe,
} from "../utils/utils.js";
import { id, idEvt, qa, q, qEvt, elementEvt, addClass, removeClass, toggleClass, idRemoveClass } from "../utils/dom.js";
import { state } from "../state.js";
import { textViewer, createEditorView } from "./preview-text.js";
import { downloadUrl } from "../server/fetch.js";
import { html } from "../utils/html.js";
import { renderColView } from "../view/finder.js";
import { destroyZipViewer, isZipActive, navigateZip } from "../archive/zip-viewer.js";
import { destroyTarViewer, isTarActive, navigateTar } from "../archive/tar-viewer.js";
import { resetImgState, imageEvt, imgBar, img } from "./preview-image.js";
import { resetVidState, videoEvt, vid } from "./preview-video.js";
import { cleanupPdf, pdfEvt, pdf, loadPdf } from "./preview-pdf.js";
import { audBar, aud, audioEvt } from "./preview-audio.js";
import { close, expand, compress } from "../icon.js";
import { loadHex } from "./preview-hex.js";
import { loadFont } from "./preview-font.js";
import { loadEpub } from "./preview-epub.js";
import { loadDocx } from "./preview-docx.js";
import { loadXlsx, xlsxHasUnsavedChanges, clearXlsxDirtyCheck } from "./xlsx/preview-xlsx.js";
import { loadTar } from "./preview-tar.js";
import { joinPath } from "../utils/path.js";

let _paneWidth = 600;
let _paneMaximized = false;
let _forceView = null; // "text" | "hex" | null
let _fontCleanup = null; // removes injected @font-face <style> on next preview

// Warn on tab close/reload/navigate-away while an xlsx has edits that were never
// downloaded — updatePreview()/clearPreview() handle switching within the app.
window.addEventListener("beforeunload", (e) => {
  if (!xlsxHasUnsavedChanges()) return;
  e.preventDefault();
  e.returnValue = "";
});

// Blocks switching/closing the preview while the currently-displayed xlsx has edits
// that were never downloaded — otherwise they're silently discarded (loadXlsx always
// re-fetches from scratch). window.confirm blocks synchronously, so an early return
// here cleanly aborts before any teardown happens. Clearing the check on a pass (rather
// than waiting for loadXlsx/_loadContent) matters because image/video/audio previews
// skip _loadContent entirely, which would otherwise leave the flag stuck on.
function _confirmDiscardXlsxEdits() {
  if (!xlsxHasUnsavedChanges()) return true;
  const ok = window.confirm(`Discard unsaved changes in "${state.selected?.name ?? "this file"}"?`);
  if (ok) clearXlsxDirtyCheck();
  return ok;
}

export function updatePreview(
  item,
  { keepZipViewer = false, loading = false, error = null, forceView = null } = {}
) {
  if (!_confirmDiscardXlsxEdits()) return;
  if (!keepZipViewer) { destroyZipViewer(); destroyTarViewer(); }
  if (textViewer.paneView) {
    textViewer.paneView.destroy();
    textViewer.paneView = null;
  }
  resetImgState();
  resetVidState();
  cleanupPdf();
  if (_fontCleanup) {
    _fontCleanup();
    _fontCleanup = null;
  }
  _forceView = forceView;
  state.selected = item;
  state._previewLoading = loading;
  state._previewError = error;
  debug("[preview] updatePreview", { item, loading, error, forceView });
  _render();
}

export function clearPreview({ keepZipViewer = false } = {}) {
  if (!_confirmDiscardXlsxEdits()) return;
  if (!keepZipViewer) { destroyZipViewer(); destroyTarViewer(); }
  debug("[preview] clearPreview");
  const media = q("#preview-pane audio, #preview-pane video");
  if (media) {
    media.pause();
    media.src = "";
  }
  if (textViewer.paneView) {
    textViewer.paneView.destroy();
    textViewer.paneView = null;
  }
  cleanupPdf();
  state.selected = null;
  _render();
}

function _navigate(delta, type) {
  if (isZipActive()) { return navigateZip(delta, type); }
  if (isTarActive()) { return navigateTar(delta, type); }
  const cur = state.selected;
  const name = cur?.name ?? "";
  const path = cur?.path ?? "";
  const col = state.finder?.cols?.find(
    (c) => c.selectedName === name && (c.selectedPath ?? "") === (path ?? "")
  );
  const pool = col ? col.items : state.results.items;
  const items = pool.filter((r) => is(r.name || "", type));
  const idx = items.findIndex((r) => r.name === name && (r.path || "") === (path || ""));
  debug(`[preview] navigate:${type}`, { pool: pool.length, items: items.length, idx, delta });
  if (idx === -1 || idx + delta < 0 || idx + delta >= items.length) {
    return showToast(`No more ${type} files.`);
  }
  const next = items[idx + delta];
  if (!next) return;
  if (col) {
    col.selectedName = next.name;
    col.selectedPath = next.path ?? "";
    renderColView();
  }
  updatePreview({
    name: next.name,
    path: next.path,
    url: downloadUrl(next),
    size: next.size,
  });
}

// ─── Shared render helpers ────────────────────────────────────────────────────

function _mediaBarHtml(type) {
  return (
    {
      image: imgBar(),
      audio: audBar(),
    }[type] || ""
  );
}

function _bodyHtml(type, url, name) {
  switch (type) {
    case "image":
      return img(url, name);
    case "video":
      return vid(url);
    case "audio":
      return aud(url);
    case "pdf":
      return pdf();
    default:
      return _loading();
  }
}

function _attachMediaControls(type) {
  switch (type) {
    case "image":
      return imageEvt((delta) => _navigate(delta, "image"));
    case "video":
      return videoEvt();
    case "audio":
      return audioEvt((delta) => _navigate(delta, "audio"));
    case "pdf":
      return pdfEvt();
  }
}

function _loading() {
  return html`<div class="fcp-loading">
    <div class="spinner"></div>
    <span>Loading…</span>
  </div>`;
}

// ─── Main render ─────────────────────────────────────────────────────────────

function _render() {
  const pane = id("preview-pane");
  const handle = id("split-handle");
  if (!pane) return;

  const item = state.selected;
  if (!item) {
    removeClass(pane, "open");
    removeClass(handle, "visible");
    return;
  }

  addClass(pane, "open");
  toggleClass(pane, "maximized", _paneMaximized);
  pane.style.width = _paneWidth + "px";
  addClass(handle, "visible");

  const name = item.name || "";
  const url = item.url;
  const itemPath = joinPath(item.path || "", name);

  if (state._previewError) {
    const bodyHtml = html`<div class="fcp-msg"><span>${escHtml(state._previewError)}</span></div>`;
    state._previewError = null;
    pane.innerHTML = html`<div class="fcp-header">
        <span class="fcp-icon">${ICON_MAP[getFileType(name, false)][1]}</span>
        <span class="fcp-name" title="${escHtml(name)}">${escHtml(name)}</span>
        <span class="fcp-meta" id="fcp-meta"></span>
        <button class="fcp-btn" id="fcp-close-btn" title="Close">${close}</button>
      </div>
      <div class="fcp-body" id="fcp-body">${bodyHtml}</div>`;
    qEvt("#fcp-close-btn", "click", () => clearPreview(), pane);
    return;
  }
  if (state._previewLoading || !url) {
    state._previewLoading = false;
    pane.innerHTML = html`<div class="fcp-header">
        <span class="fcp-icon">${ICON_MAP[getFileType(name, false)][1]}</span>
        <span class="fcp-name" title="${escHtml(name)}">${escHtml(name)}</span>
        <span class="fcp-meta" id="fcp-meta"></span>
        <button class="fcp-btn" id="fcp-close-btn" title="Close">${close}</button>
      </div>
      <div class="fcp-body" id="fcp-body">
        <div class="fcp-loading">
          <div class="spinner"></div>
          <span>Extracting…</span>
        </div>
      </div>`;
    qEvt("#fcp-close-btn", "click", () => clearPreview(), pane);
    return;
  }

  const type =
    _forceView === "text" || _forceView === "hex" ? "other" : (getPreviewType(name) ?? "file");
  const bodyHtml = _bodyHtml(type, url, name);

  pane.innerHTML = html`
    <div class="fcp-header">
      <span class="fcp-icon">${ICON_MAP[getFileType(name, false)][1]}</span>
      <span class="fcp-name" title="${escHtml(name)}">${escHtml(name)}</span>
      <span class="fcp-meta" id="fcp-meta"
        >${item.size ? fmtSize(Number.parseInt(item.size, 10) || 0) : ""}</span
      >
      <div class="fcp-actions">
        <button class="fcp-action" id="fcp-open-btn" data-url="${escHtml(url)}">Open ↗</button>
        <button class="fcp-action" id="fcp-copy-btn" data-copy-path="${escHtml(itemPath)}">
          Copy path
        </button>
      </div>
      <button
        class="fcp-btn"
        id="fcp-maximize-btn"
        title="${_paneMaximized ? "Restore" : "Maximize"}"
      >
        ${_paneMaximized ? compress : expand}
      </button>
      <button class="fcp-btn" id="fcp-close-btn" title="Close">${close}</button>
    </div>
    ${_mediaBarHtml(type)}
    <div class="fcp-body" id="fcp-body">${bodyHtml}</div>
  `;

  qEvt(
    "#fcp-open-btn",
    "click",
    (e) => {
      debug("[preview] open btn", { url: e.currentTarget.dataset.url });
      window.open(e.currentTarget.dataset.url, "_blank");
    },
    pane
  );

  qEvt(
    "#fcp-copy-btn",
    "click",
    (e) => {
      debug("[preview] copy path btn", { path: e.currentTarget.dataset.copyPath });
      navigator.clipboard
        .writeText(e.currentTarget.dataset.copyPath)
        .then(() => showToast("Path copied"))
        .catch(() => showToast("Failed to copy path"));
    },
    pane
  );

  qEvt(
    "#fcp-maximize-btn",
    "click",
    () => {
      _paneMaximized = !_paneMaximized;
      toggleClass(pane, "maximized", _paneMaximized);
      const btn = q("#fcp-maximize-btn", pane);
      if (btn) {
        btn.title = _paneMaximized ? "Restore" : "Maximize";
        btn.innerHTML = _paneMaximized ? compress : expand;
      }
      debug("[preview] maximize toggle", { maximized: _paneMaximized });
    },
    pane
  );

  qEvt(
    "#fcp-close-btn",
    "click",
    () => {
      debug("[preview] close btn");
      const media = q("audio, video", pane);
      if (media) {
        media.pause();
        media.src = "";
      }
      if (state.view === "col") {
        const lastSelCol = [...state.finder.cols].reverse().find((c) => c.selectedName);
        if (lastSelCol) {
          lastSelCol.selectedName = null;
          lastSelCol.selectedPath = null;
        }
        renderColView();
      }
      if (textViewer.paneView) {
        textViewer.paneView.destroy();
        textViewer.paneView = null;
      }
      state.selected = null;
      _paneMaximized = false;
      removeClass(pane, "open", "maximized");
      idRemoveClass("split-handle", "visible");
    },
    pane
  );

  _attachMediaControls(type);

  if (!["image", "video", "audio"].includes(type)) {
    _loadContent(name, url, { size: item.size });
  }
}

// ─── Content loader ───────────────────────────────────────────────────────────

function _setMeta(label, size) {
  const el = id("fcp-meta");
  if (el) el.textContent = label + (size ? ` · ${fmtSize(Number.parseInt(size, 10) || 0)}` : "");
}

async function _fetchText(url) {
  let text = textViewer.textCache[url];
  if (text === undefined) {
    const res = await fetch(url);
    if (!res.ok) throw new Error(`HTTP ${res.status}`);
    text = await res.text();
    textViewer.textCache[url] = text;
  }
  return text;
}

function _parseCsv(text) {
  const rows = [];
  let row = [],
    field = "",
    inQuote = false;
  for (let i = 0; i < text.length; i++) {
    const ch = text[i],
      nx = text[i + 1];
    if (inQuote) {
      if (ch === '"' && nx === '"') {
        field += '"';
        i++;
      } else if (ch === '"') inQuote = false;
      else field += ch;
    } else {
      if (ch === '"') inQuote = true;
      else if (ch === ",") {
        row.push(field);
        field = "";
      } else if (ch === "\n" || (ch === "\r" && nx === "\n")) {
        if (ch === "\r") i++;
        row.push(field);
        field = "";
        if (row.some(Boolean) || rows.length) rows.push(row);
        row = [];
      } else field += ch;
    }
  }
  if (row.length || field) {
    row.push(field);
    if (row.some(Boolean)) rows.push(row);
  }
  return rows;
}

function _renderCsvTable(rows) {
  if (!rows.length) return `<div class="fcp-msg"><span>Empty file</span></div>`;
  const MAX = 500;
  const display = rows.slice(0, MAX);
  const cols = Math.min(Math.max(...display.map((r) => r.length)), 100);
  const [head, ...body] = display;
  const th = head
    .slice(0, cols)
    .map((c) => `<th>${escHtml(c)}</th>`)
    .join("");
  const td = body
    .map(
      (r) =>
        `<tr>${r
          .slice(0, cols)
          .map((c) => `<td>${escHtml(c)}</td>`)
          .join("")}</tr>`
    )
    .join("");
  const note =
    rows.length > MAX
      ? `<div class="fcp-hex-notice">Showing first ${MAX} of ${rows.length.toLocaleString()} rows</div>`
      : "";
  return `<table class="fcp-table"><thead><tr>${th}</tr></thead><tbody>${td}</tbody></table>${note}`;
}

function _sourceBar(btnId, label) {
  return `<div class="fcp-source-bar"><button class="fcp-action" id="${btnId}">${label}</button></div>`;
}

async function _loadContent(name, url, meta = {}) {
  const body = id("fcp-body");
  if (!body) return;

  if (_forceView === "hex") {
    loadHex(url, body, meta);
    return;
  }

  const type = _forceView === "text" ? "text" : (getPreviewType(name) ?? "file");
  debug("[preview] loadContent", { name, type, forceView: _forceView });

  try {
    switch (type) {
      case "pdf":
        loadPdf(url, body);
        break;

      case "font":
        _fontCleanup = loadFont(url, name, body) ?? null;
        break;

      case "epub":
        await loadEpub(url, body);
        break;

      case "docx":
        await loadDocx(url, body);
        break;

      case "xlsx":
        await loadXlsx(url, body, name);
        break;

      case "tar":
        await loadTar(url, body, name);
        break;

      case "markdown": {
        const text = await _fetchText(url);
        if (!body.isConnected) return;
        const { marked } = await import("https://esm.sh/marked@18.0.2");
        _setMeta(`${text.split("\n").length.toLocaleString()} lines`, meta.size);
        body.innerHTML =
          _sourceBar("fcp-view-raw", "View source") +
          `<div class="fcp-md">${marked.parse(text)}</div>`;
        idEvt("fcp-view-raw", "click", () => {
          _forceView = "text";
          _loadContent(name, url, meta);
        });
        break;
      }

      case "csv": {
        const text = await _fetchText(url);
        if (!body.isConnected) return;
        const rows = _parseCsv(text);
        _setMeta(`${rows.length.toLocaleString()} rows`, meta.size);
        body.innerHTML =
          _sourceBar("fcp-view-raw", "View source") +
          `<div class="fcp-table-wrap">${_renderCsvTable(rows)}</div>`;
        idEvt("fcp-view-raw", "click", () => {
          _forceView = "text";
          _loadContent(name, url, meta);
        });
        break;
      }

      case "text": {
        const text = await _fetchText(url);
        if (!body.isConnected) return;
        const lines = text.split("\n").length;
        _setMeta(`${lines.toLocaleString()} lines`, meta.size);
        body.innerHTML = "";
        textViewer.paneView = await createEditorView(text, body, getFileExt(name));
        break;
      }

      default:
        body.innerHTML = html`<div class="fcp-msg">
          <span style="font-size:48px">${ICON_MAP[getFileType(name, false)][1]}</span>
          <span>No preview available</span>
          <div class="fcp-open-as">
            <button class="fcp-action" id="fcp-as-text">Open as Text</button>
            <button class="fcp-action" id="fcp-as-hex">Open as Hex</button>
          </div>
        </div>`;
        idEvt("fcp-as-text", "click", () => {
          _forceView = "text";
          _loadContent(name, url, meta);
        });
        idEvt("fcp-as-hex", "click", () => {
          _forceView = "hex";
          _loadContent(name, url, meta);
        });
    }
  } catch (err) {
    debug("[preview] load error", { type, name, err });
    if (body.isConnected)
      body.innerHTML = html`<div class="fcp-msg">Failed to load: ${escHtml(err.message)}</div>`;
  }
}

// ─── Pane resize ─────────────────────────────────────────────────────────────

export function initPreviewResizing() {
  const paneEl = id("preview-pane");
  if (paneEl) {
    const go = (delta) => {
      if (is(state.selected?.name || "", "image")) navigateImage(delta);
    };
    initSwipe(paneEl, {
      onUp: () => go(-1),
      onDown: () => go(1),
      onLeft: () => go(1),
      onRight: () => go(-1),
    });
  }

  let resizing = null;
  const handle = id("split-handle");
  if (!handle) return;

  elementEvt(handle, "mousedown", (e) => {
    e.preventDefault();
    const pane = id("preview-pane");
    resizing = { startX: e.clientX, startW: pane ? pane.offsetWidth : _paneWidth };
    debug("[preview] resize start", { startW: resizing.startW });
    addClass(document.body, "col-resizing");
  });

  elementEvt(document, "mousemove", (e) => {
    if (!resizing) return;
    const newW = Math.max(200, resizing.startW - (e.clientX - resizing.startX));
    _paneWidth = newW;
    const pane = id("preview-pane");
    if (pane) pane.style.width = newW + "px";
  });

  elementEvt(document, "mouseup", () => {
    if (!resizing) return;
    debug("[preview] resize end", { finalW: _paneWidth });
    resizing = null;
    removeClass(document.body, "col-resizing");
  });
}
