import { id, idEvt, qa, elementEvt, debug, addClass, removeClass, toggleClass, idToggleClass, show, q } from "../utils/utils.js";
import { escHtml } from "../utils/utils.js";
import { html } from "../utils/html.js";

export const _pdfState = {
  doc: null,
  url: null,
  body: null,
  pdfjs: null,
  scale: null,
  currentPage: 1,
  totalPages: 0,
  renderObserver: null,
  pageObserver: null,
  _baseWidth: null,
};

export function cleanupPdf() {
  _pdfState.renderObserver?.disconnect();
  _pdfState.pageObserver?.disconnect();
  _pdfState.doc = null;
}

let _pdfjsLib = null;
async function _getPdfjs() {
  if (_pdfjsLib) return _pdfjsLib;
  const url = "https://unpkg.com/pdfjs-dist@4.4.168/build/pdf";
  _pdfjsLib = await import(`${url}.min.mjs`);
  _pdfjsLib.GlobalWorkerOptions.workerSrc = `${url}.worker.min.mjs`;
  return _pdfjsLib;
}

export function _pdfFitScale() {
  const body = _pdfState.body;
  if (!body) return 1;
  const contentEl = q(".fcp-pdf-content", body) ?? body;
  const paneW = (contentEl.clientWidth || 480) - 24;
  return paneW / (_pdfState._baseWidth || paneW);
}

function _updatePdfZoomLabel() {
  const el = id("fcp-pdf-zoom-label");
  if (!el) return;
  el.textContent = _pdfState.scale === null ? "Fit" : `${Math.round(_pdfState.scale * 100)}%`;
}

function _updatePdfPageLabel(page) {
  const el = id("fcp-pdf-page-label");
  if (el) el.textContent = `${page} / ${_pdfState.totalPages}`;
  _pdfState.currentPage = page;
}

function _scrollToPage(pageNum, behavior = "smooth") {
  const scroller = q(".fcp-pdf-pages", _pdfState.body);
  q(`.fcp-pdf-page[data-idx="${pageNum - 1}"]`, scroller)
    ?.scrollIntoView({ behavior, block: "start" });
}

async function _buildPdfPages(body) {
  const pdf = _pdfState.doc;
  const pdfjs = _pdfState.pdfjs;
  if (!pdf || !body.isConnected) return;

  const dpr = window.devicePixelRatio || 1;

  const firstPage = await pdf.getPage(1);
  const baseVp0 = firstPage.getViewport({ scale: 1 });
  _pdfState._baseWidth = baseVp0.width;
  const contentEl = q(".fcp-pdf-content", body) ?? body;
  const paneW = (contentEl.clientWidth || 480) - 24;
  const fitScale = paneW / baseVp0.width;
  const scale = _pdfState.scale ?? fitScale;

  _updatePdfZoomLabel();

  const pageData = await Promise.all(
    Array.from({ length: pdf.numPages }, async (_, i) => {
      const page = await pdf.getPage(i + 1);
      const vp = page.getViewport({ scale });
      return { page, scale, cssW: Math.floor(vp.width), cssH: Math.floor(vp.height) };
    })
  );

  const scroller = q(".fcp-pdf-pages", body);
  if (!scroller) return;
  scroller.innerHTML = "";

  pageData.forEach(({ cssW, cssH }, i) => {
    const el = document.createElement("div");
    el.className = "fcp-pdf-page";
    el.style.width = cssW + "px";
    el.style.height = cssH + "px";
    el.dataset.idx = i;
    scroller.appendChild(el);
  });

  _pdfState.pageObserver?.disconnect();
  _pdfState.pageObserver = new IntersectionObserver(
    (entries) => {
      let best = null;
      for (const entry of entries) {
        if (entry.isIntersecting && (!best || entry.intersectionRatio > best.intersectionRatio))
          best = entry;
      }
      if (best) _updatePdfPageLabel(Number(best.target.dataset.idx) + 1);
    },
    { root: scroller, threshold: [0, 0.25, 0.5, 0.75, 1] }
  );

  _pdfState.renderObserver?.disconnect();
  _pdfState.renderObserver = new IntersectionObserver(
    async (entries) => {
      for (const { isIntersecting, target } of entries) {
        if (!isIntersecting || q("canvas", target)) continue;
        const { page, scale, cssW, cssH } = pageData[Number(target.dataset.idx)];

        const renderVp = page.getViewport({ scale: scale * dpr });
        const canvas = document.createElement("canvas");
        canvas.width = Math.floor(renderVp.width);
        canvas.height = Math.floor(renderVp.height);
        canvas.style.width = cssW + "px";
        canvas.style.height = cssH + "px";
        target.appendChild(canvas);
        await page.render({ canvasContext: canvas.getContext("2d"), viewport: renderVp }).promise;

        try {
          const textVp = page.getViewport({ scale });
          const textContent = await page.getTextContent();
          const textDiv = document.createElement("div");
          textDiv.className = "fcp-pdf-text-layer";
          target.appendChild(textDiv);
          const textLayer = new TextLayer({
            textContentSource: textContent,
            container: textDiv,
            viewport: textVp,
            textDivs: [],
          });
          await textLayer.render();
        } catch (_) {
          /* text layer is optional */
        }

        _pdfState.renderObserver.unobserve(target);
      }
    },
    { root: scroller, rootMargin: "400px" }
  );

  qa(".fcp-pdf-page", scroller).forEach((el) => {
    _pdfState.renderObserver.observe(el);
    _pdfState.pageObserver.observe(el);
  });

  _updatePdfPageLabel(1);
  debug("[preview] PDF pages built", { pages: pdf.numPages, scale });
}

async function _rerenderPdf() {
  const { body, currentPage } = _pdfState;
  if (!body?.isConnected || !_pdfState.doc) return;
  await _buildPdfPages(body);
  if (currentPage > 1) _scrollToPage(currentPage);
}

function _renderOutlineItem(item, pdf) {
  const el = document.createElement("div");
  el.className = "fcp-outline-item";

  const row = document.createElement("div");
  row.className = "fcp-outline-row";
  el.appendChild(row);

  if (item.items?.length) {
    const tog = document.createElement("button");
    tog.className = "fcp-outline-tog";
    tog.textContent = "▾";
    elementEvt(tog, "click", (e) => {
      e.stopPropagation();
      const collapsed = toggleClass(el, "collapsed");
      tog.textContent = collapsed ? "▸" : "▾";
    });
    row.appendChild(tog);
  } else {
    const sp = document.createElement("span");
    sp.className = "fcp-outline-tog-spacer";
    row.appendChild(sp);
  }

  const label = document.createElement("span");
  label.className = "fcp-outline-label";
  label.textContent = item.title || "(untitled)";
  row.appendChild(label);

  elementEvt(label, "click", async () => {
    qa(".fcp-outline-label.active").forEach((l) => removeClass(l, "active"));
    addClass(label, "active");
    try {
      const dest = item.dest;
      let pageIdx;
      if (typeof dest === "string") {
        const resolved = await pdf.getDestination(dest);
        pageIdx = await pdf.getPageIndex(resolved[0]);
      } else if (Array.isArray(dest) && dest.length) {
        pageIdx = await pdf.getPageIndex(dest[0]);
      }
      if (pageIdx !== undefined) _scrollToPage(pageIdx + 1);
    } catch (err) {
      console.debug("[preview] outline dest resolve failed", err);
    }
  });

  if (item.items?.length) {
    const children = document.createElement("div");
    children.className = "fcp-outline-children";
    item.items.forEach((child) => children.appendChild(_renderOutlineItem(child, pdf)));
    el.appendChild(children);
  }

  return el;
}

async function _buildOutline(pdf) {
  const outlineEl = id("fcp-pdf-outline");
  const innerEl = id("fcp-pdf-outline-inner");
  const toggleBtn = id("fcp-pdf-outline-btn");
  const toggleSep = id("fcp-pdf-outline-sep");
  if (!outlineEl || !innerEl) return;
  try {
    const outline = await pdf.getOutline();
    if (!outline?.length) return;
    innerEl.innerHTML = "";
    outline.forEach((item) => innerEl.appendChild(_renderOutlineItem(item, pdf)));
    show(toggleBtn);
    show(toggleSep);
    const pane = id("preview-pane");
    if (!pane || pane.offsetWidth >= 400) addClass(outlineEl, "open");
    debug("[preview] PDF outline built", { items: outline.length });
  } catch (err) {
    console.debug("[preview] PDF outline unavailable", err);
  }
}

export async function loadPdf(url, body) {
  try {
    const pdfjs = await _getPdfjs();
    const pdf = await pdfjs.getDocument(url).promise;
    if (!body.isConnected) return;

    _pdfState.doc = pdf;
    _pdfState.url = url;
    _pdfState.body = body;
    _pdfState.pdfjs = pdfjs;
    _pdfState.scale = null;
    _pdfState.totalPages = pdf.numPages;

    const metaEl = id("fcp-meta");
    if (metaEl) metaEl.textContent = `${pdf.numPages} page${pdf.numPages !== 1 ? "s" : ""}`;

    await Promise.all([_buildPdfPages(body), _buildOutline(pdf)]);
  } catch (err) {
    debug("[preview] PDF load error", err);
    const scroller = q(".fcp-pdf-pages", body);
    const target = scroller ?? body;
    if (target.isConnected || body.isConnected)
      target.innerHTML = html`<div class="fcp-msg">
        Failed to load PDF: ${escHtml(err.message)}
      </div>`;
  }
}

export function pdfEvt() {
  idEvt("fcp-pdf-zoom-in", "click", () => {
    _pdfState.scale = (_pdfState.scale ?? _pdfFitScale()) * 1.25;
    _rerenderPdf();
  });
  idEvt("fcp-pdf-zoom-out", "click", () => {
    _pdfState.scale = Math.max(0.25, (_pdfState.scale ?? _pdfFitScale()) / 1.25);
    _rerenderPdf();
  });
  idEvt("fcp-pdf-fit", "click", () => {
    _pdfState.scale = null;
    _rerenderPdf();
  });
  idEvt("fcp-pdf-prev", "click", () => {
    _scrollToPage(Math.max(1, _pdfState.currentPage - 1));
  });
  idEvt("fcp-pdf-next", "click", () => {
    _scrollToPage(Math.min(_pdfState.totalPages, _pdfState.currentPage + 1));
  });
  idEvt("fcp-pdf-outline-btn", "click", () => {
    idToggleClass("fcp-pdf-outline", "open");
  });
}

export function pdf() {
  return html`<div class="fcp-pdf-layout">
    <nav class="fcp-pdf-outline" id="fcp-pdf-outline">
      <div class="fcp-pdf-outline-hdr">Contents</div>
      <div class="fcp-pdf-outline-inner" id="fcp-pdf-outline-inner"></div>
    </nav>
    <div class="fcp-pdf-content">
      <div class="fcp-pdf-toolbar">
        <button
          class="fcp-media-btn"
          id="fcp-pdf-outline-btn"
          title="Toggle outline"
          style="display:none"
        >
          &#9776;
        </button>
        <span class="fcp-media-sep" id="fcp-pdf-outline-sep" style="display:none"></span>
        <button class="fcp-media-btn" id="fcp-pdf-prev" title="Previous page">&lt;</button>
        <span class="fcp-zoom-label" id="fcp-pdf-page-label">— / —</span>
        <button class="fcp-media-btn" id="fcp-pdf-next" title="Next page">&gt;</button>
        <span class="fcp-media-sep"></span>
        <button class="fcp-media-btn" id="fcp-pdf-zoom-out" title="Zoom out">-</button>
        <span class="fcp-zoom-label" id="fcp-pdf-zoom-label">Fit</span>
        <button class="fcp-media-btn" id="fcp-pdf-zoom-in" title="Zoom in">+</button>
        <button class="fcp-media-btn" id="fcp-pdf-fit" title="Fit to width">⟺</button>
      </div>
      <div class="fcp-pdf-pages" id="fcp-pdf-pages">
        <div class="fcp-loading">
          <div class="spinner"></div>
          <span>Loading PDF…</span>
        </div>
      </div>
    </div>
  </div>`;
}
