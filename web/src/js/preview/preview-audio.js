import { id, idEvt, debug, q } from "../utils/utils.js";
import { escHtml } from "../utils/utils.js";
import { html } from "../utils/html.js";

const RATES = [1, 1.25, 1.5, 2];

export function audBar() {
  return html`<div class="fcp-media-bar" id="fcp-media-bar">
    <button class="fcp-media-btn" id="fcp-aud-prev" title="Previous">&lt;</button>
    <button class="fcp-media-btn" id="fcp-aud-next" title="Next">&gt;</button>
    <span class="fcp-media-sep"></span>
    <button class="fcp-media-btn" id="fcp-seek-back" title="Back 10s">-10s</button>
    <button class="fcp-media-btn" id="fcp-seek-fwd10" title="Forward 10s">+10s</button>
    <button class="fcp-media-btn" id="fcp-seek-fwd30" title="Forward 30s">+30s</button>
    <span class="fcp-media-sep"></span>
    <button class="fcp-media-btn" id="fcp-aud-rate" title="Playback speed">1x</button>
  </div>`;
}

export function aud(url) {
  return html`<div class="fcp-audio-wrap">
    <div class="fcp-audio-art">🎵</div>
    <audio class="fcp-audio-player" src="${escHtml(url)}" controls></audio>
  </div>`;
}

export function audioEvt(navigate) {
  let rateIdx = 0;

  const seek = (delta) => {
    const audEl = q("#preview-pane audio");
    if (audEl) {
      audEl.currentTime = Math.max(0, audEl.currentTime + delta);
      debug("[preview] aud seek", { delta, currentTime: audEl.currentTime });
    }
  };

  idEvt("fcp-seek-back", "click", () => seek(-10));
  idEvt("fcp-seek-fwd10", "click", () => seek(10));
  idEvt("fcp-seek-fwd30", "click", () => seek(30));

  idEvt("fcp-aud-rate", "click", () => {
    const audEl = q("#preview-pane audio");
    if (!audEl) return;
    rateIdx = (rateIdx + 1) % RATES.length;
    audEl.playbackRate = RATES[rateIdx];
    const btn = id("fcp-aud-rate");
    if (btn) btn.textContent = RATES[rateIdx] === 1 ? "1x" : `${RATES[rateIdx]}x`;
    debug("[preview] aud rate", { rate: RATES[rateIdx] });
  });

  if (navigate) {
    idEvt("fcp-aud-prev", "click", () => {
      debug("[preview] aud prev");
      navigate(-1);
    });
    idEvt("fcp-aud-next", "click", () => {
      debug("[preview] aud next");
      navigate(1);
    });
  }
}
