import {
  escHtml, fmtSize, getFileExt, debug, is, ICON_MAP, getFileType, getPreviewType,
  showToast, initSwipe,
} from "../utils/utils.js";
import { q, qa, qEvt, elementEvt, addClass, removeClass, toggleClass } from "../utils/dom.js";
import { createEditorView } from "./preview-text.js";
import { downloadUrl } from "../server/fetch.js";
import { html } from "../utils/html.js";
import { createImagePreview, imgBar, img } from "./preview-image.js";
import { createVideoPreview, vid } from "./preview-video.js";
import { createAudioPreview, audBar, aud } from "./preview-audio.js";
import { createPdfPreview, pdf } from "./preview-pdf.js";
import { close, expand, compress } from "../icon.js";
import { loadHex } from "./preview-hex.js";
import { loadFont } from "./preview-font.js";
import { loadEpub } from "./preview-epub.js";
import { loadDocx } from "./preview-docx.js";
import { loadXlsx, showWorkbook } from "./preview-xlsx.js";
import { delimitedSheet } from "../wasm/logic.js";
import { loadTar } from "./preview-tar.js";
import { joinPath } from "../utils/path.js";

// The last few texts read, newest last, as { text, cut } by address. A pure URL-keyed cache, safe
// to share across both panes.
const TEXT_MOST = 2 * 1024 * 1024;
const _texts = new Map();
const TEXTS_KEPT = 8;

/** The start of the file at `url` as text, and whether it was cut at `TEXT_MOST`. */
async function _fetchText(url) {
  const kept = _texts.get(url);
  if (kept) {
    _texts.delete(url);
    _texts.set(url, kept);
    return kept;
  }
  const res = await fetch(url, { headers: { Range: `bytes=0-${TEXT_MOST - 1}` } });
  if (!res.ok) throw new Error(`HTTP ${res.status}`);
  const bytes = new Uint8Array(await res.arrayBuffer());
  // A 206 says how long the whole file is; a server that sent it all anyway is cut here.
  const whole = Number(res.headers.get("Content-Range")?.split("/")[1]);
  const cut = (res.status === 206 && whole > bytes.length) || bytes.length > TEXT_MOST;
  let text = new TextDecoder().decode(bytes.subarray(0, TEXT_MOST));
  // Cut inside a character: its first bytes are dropped rather than shown as �.
  if (cut) text = text.replace(/�$/, "");
  const got = { text, cut };
  _texts.set(url, got);
  if (_texts.size > TEXTS_KEPT) _texts.delete(_texts.keys().next().value);
  return got;
}

/** "1,234 lines", and that it's only the start when it was cut. */
function _linesLabel({ text, cut }, what = "lines") {
  const n = text.split("\n").length.toLocaleString();
  return cut ? `First ${n} ${what} (the first ${fmtSize(TEXT_MOST)})` : `${n} ${what}`;
}

function _sourceBar(cls, label) {
  return `<div class="fcp-source-bar"><button class="fcp-action ${cls}">${label}</button></div>`;
}

/** One pane's file preview: its own selection, resize state and media sub-viewers. */
export function createPreviewController(pane) {
  let _paneWidth = 600;
  let _paneMaximized = false;
  let _forceView = null; // "text" | "hex" | null
  let _fontCleanup = null; // removes injected @font-face <style> on next preview

  const imagePreview = createImagePreview(pane);
  const videoPreview = createVideoPreview(pane);
  const audioPreview = createAudioPreview(pane);
  const pdfPreview = createPdfPreview(pane);

  const previewPane = () => pane.previewEl;
  const splitHandle = () => q(".split-handle", pane.rootEl);

  /** Closing the preview returns the keyboard to the file list: the row it was showing, else the
      first row shown. The column view keeps its own focus on the column, untouched. */
  function _focusFileBrowser(item) {
    if (pane.view === "col") return;
    const rows = [...qa(".main-content [data-name]", pane.rootEl)];
    if (!rows.length) return;
    const match =
      item &&
      rows.find((r) => r.dataset.name === item.name && (r.dataset.path || "") === (item.path || ""));
    (match || rows[0]).focus();
  }

  /** Shift+Tab from the file list: the keyboard goes to the preview, with nothing previewed. */
  function focusPreview() {
    if (!pane.selected) return;
    previewPane()?.focus();
  }

  /** Shift+Tab back from the preview: the row it's showing takes the keyboard again. */
  function focusFileList() {
    _focusFileBrowser(pane.selected);
  }

  function _setMaximized(val) {
    _paneMaximized = val;
    const paneEl = previewPane();
    toggleClass(paneEl, "maximized", _paneMaximized);
    const btn = q(".fcp-maximize-btn", paneEl);
    if (btn) {
      btn.title = _paneMaximized ? "Restore" : "Maximize";
      btn.innerHTML = _paneMaximized ? compress : expand;
    }
    debug("[preview] maximize toggle", { pane: pane.id, maximized: _paneMaximized });
  }

  /** Fills the pane with the preview, or restores it beside the files; does nothing with no file
      previewed. */
  function toggleMaximize() {
    if (!pane.selected) return;
    _setMaximized(!_paneMaximized);
  }

  function updatePreview(item, { keepZipViewer = false, loading = false, error = null, forceView = null } = {}) {
    const { archive } = pane.controller;
    if (!keepZipViewer) { archive.destroyZipViewer(); archive.destroyTarViewer(); }
    if (pane.textEditorView) {
      pane.textEditorView.destroy();
      pane.textEditorView = null;
    }
    imagePreview.resetImgState();
    videoPreview.resetVidState();
    pdfPreview.cleanupPdf();
    if (_fontCleanup) {
      _fontCleanup();
      _fontCleanup = null;
    }
    _forceView = forceView;
    pane.selected = item;
    pane._previewLoading = loading;
    pane._previewError = error;
    debug("[preview] updatePreview", { pane: pane.id, item, loading, error, forceView });
    _render();
  }

  function clearPreview({ keepZipViewer = false, restoreFocus = false } = {}) {
    const { archive } = pane.controller;
    if (!keepZipViewer) { archive.destroyZipViewer(); archive.destroyTarViewer(); }
    debug("[preview] clearPreview", { pane: pane.id });
    const media = q("audio, video", previewPane());
    if (media) {
      media.pause();
      media.src = "";
    }
    if (pane.textEditorView) {
      pane.textEditorView.destroy();
      pane.textEditorView = null;
    }
    pdfPreview.cleanupPdf();
    const item = pane.selected;
    pane.selected = null;
    _render();
    if (restoreFocus) _focusFileBrowser(item);
  }

  function _navigate(delta, type) {
    const { archive } = pane.controller;
    if (archive.isZipActive()) { return archive.navigateZip(delta, type); }
    if (archive.isTarActive()) { return archive.navigateTar(delta, type); }
    const cur = pane.selected;
    const name = cur?.name ?? "";
    const path = cur?.path ?? "";
    const col = pane.finder?.cols?.find(
      (c) => c.selectedName === name && (c.selectedPath ?? "") === (path ?? "")
    );
    const pool = col ? col.items : pane.results.items;
    const items = pool.filter((r) => is(r.name || "", type));
    const idx = items.findIndex((r) => r.name === name && (r.path || "") === (path || ""));
    debug(`[preview] navigate:${type}`, { pane: pane.id, pool: pool.length, items: items.length, idx, delta });
    if (idx === -1 || idx + delta < 0 || idx + delta >= items.length) {
      return showToast(`No more ${type} files.`);
    }
    const next = items[idx + delta];
    if (!next) return;
    if (col) {
      col.selectedName = next.name;
      col.selectedPath = next.path ?? "";
      pane.controller.finder.renderColView();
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
        return imagePreview.imageEvt((delta) => _navigate(delta, "image"));
      case "video":
        return videoPreview.videoEvt();
      case "audio":
        return audioPreview.audioEvt((delta) => _navigate(delta, "audio"));
      case "pdf":
        return pdfPreview.pdfEvt();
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
    const paneEl = previewPane();
    const handle = splitHandle();
    if (!paneEl) return;

    const item = pane.selected;
    if (!item) {
      removeClass(paneEl, "open");
      removeClass(handle, "visible");
      return;
    }

    addClass(paneEl, "open");
    toggleClass(paneEl, "maximized", _paneMaximized);
    paneEl.style.width = _paneWidth + "px";
    addClass(handle, "visible");

    const name = item.name || "";
    const url = item.url;
    const itemPath = joinPath(item.path || "", name);

    if (pane._previewError) {
      const bodyHtml = html`<div class="fcp-msg"><span>${escHtml(pane._previewError)}</span></div>`;
      pane._previewError = null;
      paneEl.innerHTML = html`<div class="fcp-header">
          <span class="fcp-icon">${ICON_MAP[getFileType(name, false)][1]}</span>
          <span class="fcp-name" title="${escHtml(name)}">${escHtml(name)}</span>
          <span class="fcp-meta"></span>
          <button class="fcp-btn fcp-close-btn" title="Close">${close}</button>
        </div>
        <div class="fcp-body">${bodyHtml}</div>`;
      qEvt(".fcp-close-btn", "click", () => clearPreview({ restoreFocus: true }), paneEl);
      return;
    }
    if (pane._previewLoading || !url) {
      pane._previewLoading = false;
      paneEl.innerHTML = html`<div class="fcp-header">
          <span class="fcp-icon">${ICON_MAP[getFileType(name, false)][1]}</span>
          <span class="fcp-name" title="${escHtml(name)}">${escHtml(name)}</span>
          <span class="fcp-meta"></span>
          <button class="fcp-btn fcp-close-btn" title="Close">${close}</button>
        </div>
        <div class="fcp-body">
          <div class="fcp-loading">
            <div class="spinner"></div>
            <span>Extracting…</span>
          </div>
        </div>`;
      qEvt(".fcp-close-btn", "click", () => clearPreview({ restoreFocus: true }), paneEl);
      return;
    }

    const type =
      _forceView === "text" || _forceView === "hex" ? "other" : (getPreviewType(name) ?? "file");
    const bodyHtml = _bodyHtml(type, url, name);

    paneEl.innerHTML = html`
      <div class="fcp-header">
        <span class="fcp-icon">${ICON_MAP[getFileType(name, false)][1]}</span>
        <span class="fcp-name" title="${escHtml(name)}">${escHtml(name)}</span>
        <span class="fcp-meta"
          >${item.size ? fmtSize(Number.parseInt(item.size, 10) || 0) : ""}</span
        >
        <div class="fcp-actions">
          <button class="fcp-action fcp-open-btn" data-url="${escHtml(url)}">Open ↗</button>
          <button class="fcp-action fcp-copy-btn" data-copy-path="${escHtml(itemPath)}">
            Copy path
          </button>
        </div>
        <button
          class="fcp-btn fcp-maximize-btn"
          title="${_paneMaximized ? "Restore" : "Maximize"}"
        >
          ${_paneMaximized ? compress : expand}
        </button>
        <button class="fcp-btn fcp-close-btn" title="Close">${close}</button>
      </div>
      ${_mediaBarHtml(type)}
      <div class="fcp-body">${bodyHtml}</div>
    `;

    qEvt(
      ".fcp-open-btn",
      "click",
      (e) => {
        debug("[preview] open btn", { pane: pane.id, url: e.currentTarget.dataset.url });
        window.open(e.currentTarget.dataset.url, "_blank");
      },
      paneEl
    );

    qEvt(
      ".fcp-copy-btn",
      "click",
      (e) => {
        debug("[preview] copy path btn", { pane: pane.id, path: e.currentTarget.dataset.copyPath });
        navigator.clipboard
          .writeText(e.currentTarget.dataset.copyPath)
          .then(() => showToast("Path copied"))
          .catch(() => showToast("Failed to copy path"));
      },
      paneEl
    );

    qEvt(".fcp-maximize-btn", "click", () => _setMaximized(!_paneMaximized), paneEl);

    qEvt(
      ".fcp-close-btn",
      "click",
      () => {
        debug("[preview] close btn", { pane: pane.id });
        const media = q("audio, video", paneEl);
        if (media) {
          media.pause();
          media.src = "";
        }
        if (pane.view === "col") {
          const lastSelCol = [...pane.finder.cols].reverse().find((c) => c.selectedName);
          if (lastSelCol) {
            lastSelCol.selectedName = null;
            lastSelCol.selectedPath = null;
          }
          pane.controller.finder.renderColView();
        }
        if (pane.textEditorView) {
          pane.textEditorView.destroy();
          pane.textEditorView = null;
        }
        const item = pane.selected;
        pane.selected = null;
        _paneMaximized = false;
        removeClass(paneEl, "open", "maximized");
        removeClass(splitHandle(), "visible");
        _focusFileBrowser(item);
      },
      paneEl
    );

    _attachMediaControls(type);

    if (!["image", "video", "audio"].includes(type)) {
      _loadContent(name, url, { size: item.size });
    }
  }

  // ─── Content loader ───────────────────────────────────────────────────────────

  function _setMeta(label, size) {
    const el = q(".fcp-meta", previewPane());
    if (el) el.textContent = label + (size ? ` · ${fmtSize(Number.parseInt(size, 10) || 0)}` : "");
  }

  async function _loadContent(name, url, meta = {}) {
    const body = q(".fcp-body", previewPane());
    if (!body) return;

    if (_forceView === "hex") {
      loadHex(url, body, meta);
      return;
    }

    const type = _forceView === "text" ? "text" : (getPreviewType(name) ?? "file");
    debug("[preview] loadContent", { pane: pane.id, name, type, forceView: _forceView });

    try {
      switch (type) {
        case "pdf":
          pdfPreview.loadPdf(url, body);
          break;

        case "font":
          _fontCleanup = loadFont(url, name, body) ?? null;
          break;

        case "epub":
          await loadEpub(url, body, pane);
          break;

        case "docx":
          await loadDocx(url, body);
          break;

        case "xlsx":
          await loadXlsx(url, body);
          break;

        case "tar":
          await loadTar(url, body, name);
          break;

        case "markdown": {
          const got = await _fetchText(url);
          const { text } = got;
          if (!body.isConnected) return;
          const { marked } = await import("https://esm.sh/marked@18.0.2");
          _setMeta(_linesLabel(got), meta.size);
          body.innerHTML =
            _sourceBar("fcp-view-raw", "View source") +
            `<div class="fcp-md">${marked.parse(text)}</div>`;
          qEvt(".fcp-view-raw", "click", () => {
            _forceView = "text";
            _loadContent(name, url, meta);
          }, body);
          break;
        }

        case "csv": {
          const { text, cut } = await _fetchText(url);
          if (!body.isConnected) return;
          // Cut short: the last row, likely cut too, is left out.
          const rows = cut ? text.slice(0, text.lastIndexOf("\n") + 1) : text;
          const wb = delimitedSheet(new TextEncoder().encode(rows), getFileExt(name));
          showWorkbook(body, wb, _sourceBar("fcp-view-raw", "View source"));
          const [sheet] = wb.sheets;
          const n = (sheet.rows.length + sheet.moreRows).toLocaleString();
          _setMeta(cut ? `First ${n} rows (the first ${fmtSize(TEXT_MOST)})` : `${n} rows`, meta.size);
          qEvt(".fcp-view-raw", "click", () => {
            _forceView = "text";
            _loadContent(name, url, meta);
          }, body);
          break;
        }

        case "text": {
          const got = await _fetchText(url);
          const { text } = got;
          if (!body.isConnected) return;
          _setMeta(_linesLabel(got), meta.size);
          body.innerHTML = "";
          pane.textEditorView = await createEditorView(text, body, getFileExt(name));
          break;
        }

        default:
          body.innerHTML = html`<div class="fcp-msg">
            <span style="font-size:48px">${ICON_MAP[getFileType(name, false)][1]}</span>
            <span>No preview available</span>
            <div class="fcp-open-as">
              <button class="fcp-action fcp-as-text">Open as Text</button>
              <button class="fcp-action fcp-as-hex">Open as Hex</button>
            </div>
          </div>`;
          qEvt(".fcp-as-text", "click", () => {
            _forceView = "text";
            _loadContent(name, url, meta);
          }, body);
          qEvt(".fcp-as-hex", "click", () => {
            _forceView = "hex";
            _loadContent(name, url, meta);
          }, body);
      }
    } catch (err) {
      debug("[preview] load error", { pane: pane.id, type, name, err });
      if (body.isConnected)
        body.innerHTML = html`<div class="fcp-msg">Failed to load: ${escHtml(err.message)}</div>`;
    }
  }

  // ─── Pane resize ─────────────────────────────────────────────────────────────

  function _initPreviewResizing() {
    const paneEl = previewPane();
    if (paneEl) {
      const go = (delta) => {
        if (is(pane.selected?.name || "", "image")) _navigate(delta, "image");
      };
      initSwipe(paneEl, {
        onUp: () => go(-1),
        onDown: () => go(1),
        onLeft: () => go(1),
        onRight: () => go(-1),
      });
    }

    let resizing = null;
    const handle = splitHandle();
    if (!handle) return;

    elementEvt(handle, "mousedown", (e) => {
      e.preventDefault();
      const paneEl2 = previewPane();
      resizing = { startX: e.clientX, startW: paneEl2 ? paneEl2.offsetWidth : _paneWidth };
      debug("[preview] resize start", { pane: pane.id, startW: resizing.startW });
      addClass(document.body, "col-resizing");
    });

    elementEvt(document, "mousemove", (e) => {
      if (!resizing) return;
      const newW = Math.max(200, resizing.startW - (e.clientX - resizing.startX));
      _paneWidth = newW;
      const paneEl2 = previewPane();
      if (paneEl2) paneEl2.style.width = newW + "px";
    });

    elementEvt(document, "mouseup", () => {
      if (!resizing) return;
      debug("[preview] resize end", { pane: pane.id, finalW: _paneWidth });
      resizing = null;
      removeClass(document.body, "col-resizing");
    });
  }

  _initPreviewResizing();

  return { updatePreview, clearPreview, toggleMaximize, focusPreview, focusFileList };
}
