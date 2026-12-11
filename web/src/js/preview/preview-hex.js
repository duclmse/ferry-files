import { escHtml, fmtSize, debug, id } from "../utils/utils.js";
import { fetchRangeFallback } from "../server/range.js";

const HEX_CHUNK = 64 * 1024;

function _renderHex(bytes, baseOffset = 0) {
  const lines = [];
  for (let i = 0; i < bytes.length; i += 16) {
    const chunk = bytes.subarray(i, i + 16);
    const offset = (baseOffset + i).toString(16).padStart(8, "0");
    const hex = Array.from(chunk, (b) => b.toString(16).padStart(2, "0"));
    const hexStr = [hex.slice(0, 8).join(" "), hex.slice(8).join(" ")]
      .join("  ")
      .padEnd(48);
    const ascii = Array.from(chunk, (b) =>
      b >= 0x20 && b < 0x7f ? String.fromCharCode(b) : "."
    ).join("");
    lines.push(`${offset}  ${hexStr}  | ${ascii} |`);
  }
  return lines.join("\n");
}

export async function loadHex(url, body, meta = {}) {
  body.innerHTML = `<div class="fcp-loading"><div class="spinner"></div><span>Loading…</span></div>`;
  try {
    const knownSize = Number.parseInt(meta.size, 10) || 0;
    const useRange = knownSize === 0 || knownSize > HEX_CHUNK;
    const res = useRange
      ? await fetchRangeFallback(url, `bytes=0-${HEX_CHUNK - 1}`)
      : await fetch(url);
    if (!res.ok) throw new Error(`HTTP ${res.status}`);
    const buf = await res.arrayBuffer();
    const rangeTotal = parseInt(res.headers.get("Content-Range")?.split("/")[1], 10);
    const totalSize = rangeTotal || knownSize || buf.byteLength;
    const bytes = new Uint8Array(buf, 0, Math.min(buf.byteLength, HEX_CHUNK));
    let loaded = bytes.length;
    debug("[preview] hex loaded", { bytes: loaded, totalSize });
    if (!body.isConnected) return;

    const metaEl = id("fcp-meta");
    function updateMeta() {
      if (metaEl)
        metaEl.textContent =
          loaded < totalSize
            ? `${fmtSize(loaded)} shown · ${fmtSize(totalSize)} total`
            : fmtSize(totalSize);
    }
    updateMeta();

    body.innerHTML = "";
    const pre = document.createElement("pre");
    pre.className = "fcp-hex";
    pre.textContent = _renderHex(bytes);
    body.appendChild(pre);

    if (loaded < totalSize) {
      const notice = document.createElement("div");
      notice.className = "fcp-hex-notice";
      const noticeText = document.createElement("span");
      const btn = document.createElement("button");
      btn.className = "fcp-action";
      btn.textContent = "Load more";

      function updateNotice() {
        noticeText.textContent = `Showing ${fmtSize(loaded)} of ${fmtSize(totalSize)}`;
      }
      updateNotice();

      elementEvt(btn, "click", async () => {
        if (btn.disabled) return;
        btn.disabled = true;
        btn.textContent = "Loading…";
        try {
          const end = Math.min(loaded + HEX_CHUNK - 1, totalSize - 1);
          const r = await fetchRangeFallback(url, `bytes=${loaded}-${end}`);
          if (!r.ok) throw new Error(`HTTP ${r.status}`);
          const moreBytes = new Uint8Array(await r.arrayBuffer());
          pre.appendChild(document.createTextNode("\n" + _renderHex(moreBytes, loaded)));
          loaded += moreBytes.length;
          updateMeta();
          if (loaded >= totalSize) {
            notice.remove();
          } else {
            updateNotice();
            btn.disabled = false;
            btn.textContent = "Load more";
          }
        } catch (err) {
          debug("[preview] hex load-more error", err);
          btn.disabled = false;
          btn.textContent = "Retry";
        }
      });

      notice.append(noticeText, document.createTextNode(" · "), btn);
      body.appendChild(notice);
    }
  } catch (err) {
    debug("[preview] hex load error", err);
    if (body.isConnected)
      body.innerHTML = `<div class="fcp-msg"><span>Failed to load: ${escHtml(err.message)}</span></div>`;
  }
}
