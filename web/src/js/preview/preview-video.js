import { id, idEvt, elementEvt, debug, addClass, removeClass } from "../utils/utils.js";
import { escHtml } from "../utils/utils.js";
import { html } from "../utils/html.js";

export let _vidState = { rotate: 0 };

export function resetVidState() {
  _vidState = { rotate: 0 };
}

export function _applyVidTransform() {
  const vid = id("fcp-vid");
  const wrap = id("fcp-vid-wrap");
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

const VID_HOLD_MS = 300;
const VID_SPEED_DEFAULT = 2;

export function _attachVideoGestures(vid) {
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
      debug("[preview] vid hold release");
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
      debug("[preview] vid hold start", { rate: VID_SPEED_DEFAULT });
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
    debug("[preview] vid dblclick seek", { delta, currentTime: vid.currentTime });
    vid.currentTime = Math.max(0, vid.currentTime + delta);
  });

  const wrap = vid.closest(".fcp-vid-wrap");
  // if (wrap) {
  //   elementEvt(vid, "fullscreenchange", () => {
  //     if (document.fullscreenElement === vid) {
  //       debug("[preview] vid fullscreen", { action: "enter" });
  //       document.exitFullscreen().then(() => wrap.requestFullscreen?.());
  //     }
  //   });
  //   elementEvt(vid, "webkitfullscreenchange", () => {
  //     if (document.webkitFullscreenElement === vid) {
  //       debug("[preview] vid fullscreen", { action: "enter" });
  //       document.webkitExitFullscreen?.();
  //       wrap.webkitRequestFullscreen?.();
  //     }
  //   });
  // }
}

export function videoEvt() {
  const vidEl = id("fcp-vid");
  if (vidEl) {
    _attachVideoGestures(vidEl);
    elementEvt(vidEl, "contextmenu", (e) => e.preventDefault());
  }
  idEvt("fcp-vid-rot", "click", () => {
    _vidState.rotate = _vidState.rotate + 90;
    debug("[preview] vid rotate", { rotate: _vidState.rotate });
    _applyVidTransform();
  });
  const seek = (delta) => {
    const v = id("fcp-vid");
    if (v) {
      v.currentTime = Math.max(0, v.currentTime + delta);
      debug("[preview] vid seek", { delta, currentTime: v.currentTime });
    }
  };
  idEvt("fcp-seek-back", "click", () => seek(-10));
  idEvt("fcp-seek-fwd10", "click", () => seek(10));
  idEvt("fcp-seek-fwd30", "click", () => seek(30));
}

export function vid(url) {
  return html`<div class="fcp-vid-wrap" id="fcp-vid-wrap">
    <video id="fcp-vid" src="${escHtml(url)}" controls allow="fullscreen"></video>
    <div class="fcp-vid-controls" id="fcp-vid-controls">
      <button class="fcp-media-btn" id="fcp-vid-rot" title="Rotate 90°">↻ 90°</button>
      <span class="fcp-media-sep"></span>
      <button class="fcp-media-btn" id="fcp-seek-back" title="Back 10s">-10s</button>
      <button class="fcp-media-btn" id="fcp-seek-fwd10" title="Forward 10s">+10s</button>
      <button class="fcp-media-btn" id="fcp-seek-fwd30" title="Forward 30s">+30s</button>
    </div>
  </div>`;
}
