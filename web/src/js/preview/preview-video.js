import { qEvt, elementEvt, debug, addClass, removeClass } from "../utils/utils.js";
import { escHtml } from "../utils/utils.js";
import { html } from "../utils/html.js";

const VID_HOLD_MS = 300;
const VID_SPEED_DEFAULT = 2;

/** One pane's video preview: rotate state and its hold-to-speed-up / seek gestures. */
export function createVideoPreview(pane) {
  let _vidState = { rotate: 0 };
  const previewEl = () => pane.previewEl;

  function resetVidState() {
    _vidState = { rotate: 0 };
  }

  function _applyVidTransform() {
    const vid = previewEl().querySelector(".fcp-vid");
    const wrap = previewEl().querySelector(".fcp-vid-wrap");
    if (!vid || !wrap) return;
    const transposed = _vidState.rotate % 180 !== 0;
    if (transposed) {
      vid.style.width = wrap.clientHeight + "px";
      vid.style.height = wrap.clientWidth + "px";
    } else {
      vid.style.width = "";
      vid.style.height = "";
    }
    vid.style.transform = `rotate(${_vidState.rotate}deg)`;
  }

  function _attachVideoGestures(vid) {
    let holdTimer = null;
    let holding = false;
    let holdStartX = 0;
    let holdStartY = 0;
    let indicator = null;

    function _indicator() {
      if (!indicator) {
        indicator = document.createElement("div");
        indicator.className = "vid-speed-indicator";
        vid.closest(".fcp-vid-wrap")?.appendChild(indicator);
      }
      return indicator;
    }

    function _showSpeed(rate) {
      _indicator().textContent = `${rate.toFixed(2).replace(/\.?0+$/, "")}×`;
      addClass(_indicator(), "visible");
    }

    function _calcSpeed(currentX, currentY) {
      const rot = ((_vidState.rotate % 360) + 360) % 360;
      let delta;
      if (rot === 90)       delta = (currentX - holdStartX) / 100;
      else if (rot === 270) delta = (holdStartX - currentX) / 100;
      else                  delta = (holdStartY - currentY) / 100;
      return Math.max(0.25, Math.min(4, VID_SPEED_DEFAULT + delta));
    }

    function endHold(e) {
      e.preventDefault();
      clearTimeout(holdTimer);
      holdTimer = null;
      if (holding) {
        holding = false;
        vid.playbackRate = 1;
        removeClass(indicator, "visible");
        debug("[preview] vid hold release", { pane: pane.id });
      }
    }

    elementEvt(vid, "pointerdown", (e) => {
      if (e.button !== 0) return;
      holdStartX = e.clientX;
      holdStartY = e.clientY;
      holdTimer = setTimeout(() => {
        holding = true;
        vid.playbackRate = VID_SPEED_DEFAULT;
        _showSpeed(VID_SPEED_DEFAULT);
        debug("[preview] vid hold start", { pane: pane.id, rate: VID_SPEED_DEFAULT });
      }, VID_HOLD_MS);
    });

    elementEvt(vid, "pointermove", (e) => {
      if (!holding) return;
      const rate = _calcSpeed(e.clientX, e.clientY);
      vid.playbackRate = rate;
      _showSpeed(rate);
    });

    elementEvt(vid, "pointerup", endHold);
    elementEvt(vid, "pointercancel", endHold);
    elementEvt(vid, "pointerleave", endHold);

    elementEvt(vid, "dblclick", (e) => {
      e.preventDefault();
      clearTimeout(holdTimer);
      holdTimer = null;
      endHold(e);
      const rect = vid.getBoundingClientRect();
      const delta = e.clientX - rect.left < rect.width / 2 ? -10 : 10;
      debug("[preview] vid dblclick seek", { pane: pane.id, delta, currentTime: vid.currentTime });
      vid.currentTime = Math.max(0, vid.currentTime + delta);
    });
  }

  function videoEvt() {
    const root = previewEl();
    const vidEl = root.querySelector(".fcp-vid");
    if (vidEl) {
      _attachVideoGestures(vidEl);
      elementEvt(vidEl, "contextmenu", (e) => e.preventDefault());
    }
    qEvt(".fcp-vid-rot", "click", () => {
      _vidState.rotate = _vidState.rotate + 90;
      debug("[preview] vid rotate", { pane: pane.id, rotate: _vidState.rotate });
      _applyVidTransform();
    }, root);
    const seek = (delta) => {
      const v = root.querySelector(".fcp-vid");
      if (v) {
        v.currentTime = Math.max(0, v.currentTime + delta);
        debug("[preview] vid seek", { pane: pane.id, delta, currentTime: v.currentTime });
      }
    };
    qEvt(".fcp-seek-back", "click", () => seek(-10), root);
    qEvt(".fcp-seek-fwd10", "click", () => seek(10), root);
    qEvt(".fcp-seek-fwd30", "click", () => seek(30), root);
  }

  return { resetVidState, videoEvt };
}

export function vid(url) {
  return html`<div class="fcp-vid-wrap">
    <video class="fcp-vid" src="${escHtml(url)}" controls allow="fullscreen"></video>
    <div class="fcp-vid-controls">
      <button class="fcp-media-btn fcp-vid-rot" title="Rotate 90°">↻ 90°</button>
      <span class="fcp-media-sep"></span>
      <button class="fcp-media-btn fcp-seek-back" title="Back 10s">-10s</button>
      <button class="fcp-media-btn fcp-seek-fwd10" title="Forward 10s">+10s</button>
      <button class="fcp-media-btn fcp-seek-fwd30" title="Forward 30s">+30s</button>
    </div>
  </div>`;
}
