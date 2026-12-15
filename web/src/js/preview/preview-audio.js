import { qEvt, debug } from "../utils/utils.js";
import { escHtml } from "../utils/utils.js";
import { html } from "../utils/html.js";

const RATES = [1, 1.25, 1.5, 2];

export function audBar() {
  return html`<div class="fcp-media-bar">
    <button class="fcp-media-btn fcp-aud-prev" title="Previous">&lt;</button>
    <button class="fcp-media-btn fcp-aud-next" title="Next">&gt;</button>
    <span class="fcp-media-sep"></span>
    <button class="fcp-media-btn fcp-seek-back" title="Back 10s">-10s</button>
    <button class="fcp-media-btn fcp-seek-fwd10" title="Forward 10s">+10s</button>
    <button class="fcp-media-btn fcp-seek-fwd30" title="Forward 30s">+30s</button>
    <span class="fcp-media-sep"></span>
    <button class="fcp-media-btn fcp-aud-rate" title="Playback speed">1x</button>
  </div>`;
}

export function aud(url) {
  return html`<div class="fcp-audio-wrap">
    <div class="fcp-audio-art">🎵</div>
    <audio class="fcp-audio-player" src="${escHtml(url)}" controls></audio>
  </div>`;
}

/** One pane's audio preview: playback-rate cycling and its seek/next/prev buttons. */
export function createAudioPreview(pane) {
  function audioEvt(navigate) {
    const root = pane.previewEl;
    let rateIdx = 0;

    const seek = (delta) => {
      const audEl = root.querySelector("audio");
      if (audEl) {
        audEl.currentTime = Math.max(0, audEl.currentTime + delta);
        debug("[preview] aud seek", { pane: pane.id, delta, currentTime: audEl.currentTime });
      }
    };

    qEvt(".fcp-seek-back", "click", () => seek(-10), root);
    qEvt(".fcp-seek-fwd10", "click", () => seek(10), root);
    qEvt(".fcp-seek-fwd30", "click", () => seek(30), root);

    qEvt(".fcp-aud-rate", "click", () => {
      const audEl = root.querySelector("audio");
      if (!audEl) return;
      rateIdx = (rateIdx + 1) % RATES.length;
      audEl.playbackRate = RATES[rateIdx];
      const btn = root.querySelector(".fcp-aud-rate");
      if (btn) btn.textContent = RATES[rateIdx] === 1 ? "1x" : `${RATES[rateIdx]}x`;
      debug("[preview] aud rate", { pane: pane.id, rate: RATES[rateIdx] });
    }, root);

    if (navigate) {
      qEvt(".fcp-aud-prev", "click", () => {
        debug("[preview] aud prev", { pane: pane.id });
        navigate(-1);
      }, root);
      qEvt(".fcp-aud-next", "click", () => {
        debug("[preview] aud next", { pane: pane.id });
        navigate(1);
      }, root);
    }
  }

  return { audioEvt };
}
