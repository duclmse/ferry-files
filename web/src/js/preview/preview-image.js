import { qEvt, debug, addClass, removeClass } from "../utils/utils.js";
import { escHtml } from "../utils/utils.js";
import { html } from "../utils/html.js";

/** One pane's image preview: zoom/rotate/pan state and its wheel/pointer gestures. */
export function createImagePreview(pane) {
  let _imgState = { scale: 1, rotate: 0, tx: 0, ty: 0 };
  let _rafId = null;
  const previewEl = () => pane.previewEl;

  function resetImgState() {
    _imgState = { scale: 1, rotate: 0, tx: 0, ty: 0 };
  }

  function _applyImgTransform() {
    if (_rafId) return;
    _rafId = requestAnimationFrame(() => {
      const imgEl = previewEl().querySelector(".fcp-img");
      const wrap = previewEl().querySelector(".fcp-img-wrap");
      if (imgEl && wrap) {
        let { offsetWidth: iw, offsetHeight: ih } = imgEl;
        let { clientWidth: ww, clientHeight: wh } = wrap;
        debug("[preview] calculating img transform", { pane: pane.id, iw, ih, ww, wh, ..._imgState });
        const rad = (_imgState.rotate * Math.PI) / 180;
        const cos = Math.abs(Math.cos(rad));
        const sin = Math.abs(Math.sin(rad));
        const visW = iw * cos + ih * sin;
        const visH = iw * sin + ih * cos;
        const maxTx = Math.max(0, (visW * _imgState.scale - ww) / 2);
        const maxTy = Math.max(0, (visH * _imgState.scale - wh) / 2);
        _imgState.tx = Math.max(-maxTx, Math.min(maxTx, _imgState.tx));
        _imgState.ty = Math.max(-maxTy, Math.min(maxTy, _imgState.ty));
        debug("[preview] apply img transform", JSON.stringify({ pane: pane.id, ..._imgState, maxTx, maxTy }));
        imgEl.style.transform = `translate(${_imgState.tx}px,${_imgState.ty}px) rotate(${_imgState.rotate}deg) scale(${_imgState.scale})`;
      }
      const label = previewEl().querySelector(".fcp-zoom-label");
      if (label) label.textContent = `${Math.round(_imgState.scale * 100)}%`;
      _rafId = null;
    });
  }

  function _maxScale() {
    const img = previewEl().querySelector(".fcp-img");
    if (!img?.naturalWidth || !img.offsetWidth) return 8;
    return 8 * img.naturalWidth / img.offsetWidth;
  }

  // navigate is a callback (preview.js's _navigate) — avoids circular import
  function imageEvt(navigate) {
    const root = previewEl();
    qEvt(
      ".fcp-img-wrap",
      "wheel",
      (e) => {
        e.preventDefault();
        const linePx = e.deltaMode === 1 ? 16 : e.deltaMode === 2 ? 300 : 1;
        if (e.ctrlKey) {
          const d = e.deltaY || e.deltaX;
          if (!d) return;
          const factor = d < 0 ? 1.15 : 1 / 1.15;
          const newScale = Math.min(_maxScale(), Math.max(0.1, _imgState.scale * factor));
          const ratio = newScale / _imgState.scale;
          const wrap = e.currentTarget;
          const rect = wrap.getBoundingClientRect();
          const cx = e.clientX - rect.left;
          const cy = e.clientY - rect.top;
          _imgState.tx = cx - (cx - _imgState.tx) * ratio;
          _imgState.ty = cy - (cy - _imgState.ty) * ratio;
          _imgState.scale = newScale;
          debug("[preview] img wheel zoom", { pane: pane.id, scale: _imgState.scale });
        } else {
          _imgState.tx -= e.deltaX * linePx;
          _imgState.ty -= e.deltaY * linePx;
          debug("[preview] img wheel scroll", { pane: pane.id, tx: _imgState.tx, ty: _imgState.ty });
        }
        _applyImgTransform();
      },
      root,
      { passive: false }
    );

    qEvt(".fcp-zoom-in", "click", () => {
      _imgState.scale = Math.min(_maxScale(), _imgState.scale * 1.25);
      _applyImgTransform();
    }, root);

    qEvt(".fcp-zoom-out", "click", () => {
      _imgState.scale = Math.max(0.1, _imgState.scale / 1.25);
      _applyImgTransform();
    }, root);

    qEvt(".fcp-zoom-label", "click", () => {
      _imgState.scale = 1;
      _imgState.tx = 0;
      _imgState.ty = 0;
      _applyImgTransform();
    }, root);

    qEvt(".fcp-zoom-reset", "click", () => {
      const img = previewEl().querySelector(".fcp-img");
      if (img?.naturalWidth && img.offsetWidth) {
        _imgState.scale = img.naturalWidth / img.offsetWidth;
      }
      _applyImgTransform();
    }, root);

    qEvt(".fcp-rot-cw", "click", () => {
      _imgState.rotate += 90;
      _applyImgTransform();
    }, root);

    qEvt(".fcp-rot-ccw", "click", () => {
      _imgState.rotate -= 90;
      _applyImgTransform();
    }, root);

    qEvt(".fcp-img-prev", "click", () => navigate(-1), root);
    qEvt(".fcp-img-next", "click", () => navigate(1), root);

    // Pan + pinch-to-zoom via pointer events; click on non-drag to navigate
    const activePointers = new Map();
    let panStart = null;
    let pinchStart = null;
    let moved = false;

    function _updateCursor(wrap, clientX) {
      if (moved) {
        wrap.style.cursor = "grabbing";
      } else if (_imgState.scale > 1.05 || _imgState.tx !== 0 || _imgState.ty !== 0) {
        wrap.style.cursor = "grab";
      } else {
        const x = clientX - wrap.getBoundingClientRect().left;
        wrap.style.cursor = x < wrap.clientWidth / 2 ? "w-resize" : "e-resize";
      }
    }

    qEvt(".fcp-img-wrap", "pointerdown", (e) => {
      if (e.pointerType === "mouse" && e.button !== 0) return;
      const wrap = e.currentTarget;
      activePointers.set(e.pointerId, { x: e.clientX, y: e.clientY });
      if (activePointers.size === 1) {
        panStart = { x: e.clientX, y: e.clientY, tx: _imgState.tx, ty: _imgState.ty };
        moved = false;
        wrap.setPointerCapture(e.pointerId);
      } else if (activePointers.size === 2) {
        const pts = [...activePointers.values()];
        pinchStart = {
          dist: Math.hypot(pts[1].x - pts[0].x, pts[1].y - pts[0].y),
          scale: _imgState.scale,
        };
      }
    }, root);

    qEvt(".fcp-img-wrap", "pointermove", (e) => {
      if (!activePointers.has(e.pointerId)) return;
      const wrap = e.currentTarget;
      activePointers.set(e.pointerId, { x: e.clientX, y: e.clientY });

      if (activePointers.size >= 2 && pinchStart) {
        const pts = [...activePointers.values()];
        const dist = Math.hypot(pts[1].x - pts[0].x, pts[1].y - pts[0].y);
        _imgState.scale = Math.min(_maxScale(), Math.max(0.1, pinchStart.scale * (dist / pinchStart.dist)));
        moved = true;
        addClass(wrap, "panning");
        _applyImgTransform();
      } else if (activePointers.size === 1 && panStart) {
        const dx = e.clientX - panStart.x;
        const dy = e.clientY - panStart.y;
        if (!moved && Math.hypot(dx, dy) > 5) {
          moved = true;
          addClass(wrap, "panning");
        }
        if (moved) {
          _imgState.tx = panStart.tx + dx;
          _imgState.ty = panStart.ty + dy;
          _applyImgTransform();
        }
      }
      _updateCursor(wrap, e.clientX);
    }, root);

    qEvt(".fcp-img-wrap", "pointerup", (e) => {
      const wrap = e.currentTarget;
      activePointers.delete(e.pointerId);
      if (activePointers.size < 2) pinchStart = null;
      if (activePointers.size === 0) {
        removeClass(wrap, "panning");
        panStart = null;
      }
      _updateCursor(wrap, e.clientX);
    }, root);

    qEvt(".fcp-img-wrap", "pointercancel", (e) => {
      const wrap = e.currentTarget;
      activePointers.delete(e.pointerId);
      if (activePointers.size === 0) {
        removeClass(wrap, "panning");
        panStart = null;
        moved = false;
      }
    }, root);

    qEvt(".fcp-img-wrap", "pointerleave", (e) => {
      if (activePointers.size === 0) e.currentTarget.style.cursor = "";
    }, root);

    // Prevent browser page-zoom on multi-touch (iOS Safari ignores viewport user-scalable)
    qEvt(".fcp-img-wrap", "touchmove", (e) => {
      if (e.touches.length > 1) e.preventDefault();
    }, root, { passive: false });

    // Prevent swipe-navigation handler on parent pane from firing when we panned
    qEvt(".fcp-img-wrap", "touchend", (e) => {
      if (moved) e.stopPropagation();
    }, root);

    qEvt(".fcp-img-wrap", "click", (e) => {
      if (moved) return;
      if (e.ctrlKey || e.metaKey) return;
      const wrap = e.currentTarget;
      const x = e.clientX - wrap.getBoundingClientRect().left;
      const half = x < wrap.clientWidth / 2;
      navigate(half ? -1 : 1);
    }, root);
  }

  return { resetImgState, imageEvt };
}

export function imgBar() {
  return html`<div class="fcp-media-bar">
    <button class="fcp-media-btn fcp-img-prev" title="Previous image">&lt;</button>
    <button class="fcp-media-btn fcp-img-next" title="Next image">&gt;</button>
    <span class="fcp-media-sep"></span>
    <button class="fcp-media-btn fcp-zoom-out" title="Zoom out">-</button>
    <span
      class="fcp-zoom-label"
      title="Reset to 100%"
      >100%</span
    >
    <button class="fcp-media-btn fcp-zoom-in" title="Zoom in">+</button>
    <button class="fcp-media-btn fcp-zoom-reset" title="Zoom to actual size">1:1</button>
    <span class="fcp-media-sep"></span>
    <button class="fcp-media-btn fcp-rot-ccw" title="Rotate left">↺</button>
    <button class="fcp-media-btn fcp-rot-cw" title="Rotate right">↻</button>
  </div>`;
}

export function img(url, name) {
  return html`<div class="fcp-img-wrap">
    <div class="fcp-img-inner">
      <img
        class="fcp-img"
        src="${escHtml(url)}"
        alt="${escHtml(name)}"
        onerror="this.style.display='none'"
      />
    </div>
  </div>`;
}
