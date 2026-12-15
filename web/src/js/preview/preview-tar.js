import { escHtml } from "../utils/xml.js";
import { fmtSize } from "../utils/format.js";
import { html } from "../utils/html.js";
import { openTar, NotTarError, makeReader } from "../archive/tar.js";
import { q } from "../utils/dom.js";

const DEC = new TextDecoder();

// ─── Listing renderer ─────────────────────────────────────────────────────────

function _renderListing(entries, body) {
  const files = entries.filter(e => !e.isDir).length;
  const dirs  = entries.filter(e => e.isDir).length;

  const rows = entries.map(e => {
    const icon = e.isDir ? "📁" : "📄";
    const sz   = e.isDir ? "—" : fmtSize(e.size ?? 0);
    const dt   = e.mtime
      ? e.mtime.toLocaleString(undefined, { dateStyle: "short", timeStyle: "short" })
      : "—";
    return html`<tr>
      <td class="fcp-tar-name">${icon} ${escHtml(e.name)}</td>
      <td class="fcp-tar-size">${escHtml(sz)}</td>
      <td class="fcp-tar-date">${escHtml(dt)}</td>
    </tr>`;
  }).join("");

  body.innerHTML = html`<div class="fcp-table-wrap">
    <table class="fcp-table fcp-tar-table">
      <thead><tr><th>Name</th><th>Size</th><th>Modified</th></tr></thead>
      <tbody>${rows}</tbody>
    </table>
  </div>`;

  const meta = q(".fcp-meta", body);
  if (meta) {
    const parts = [];
    if (files) parts.push(`${files} file${files !== 1 ? "s" : ""}`);
    if (dirs)  parts.push(`${dirs} dir${dirs !== 1 ? "s" : ""}`);
    meta.textContent = parts.join(", ");
  }
}

// ─── Text fallback for non-TAR .gz files ─────────────────────────────────────

async function _showGzText(url, body) {
  const LIMIT = 65536;
  const res = await fetch(url);
  if (!res.ok) throw new Error(`HTTP ${res.status}`);

  const br = makeReader(res.body.pipeThrough(new DecompressionStream("gzip")).getReader());
  try {
    const parts = [];
    let total = 0;
    while (total < LIMIT) {
      const chunk = await br.exact(Math.min(512, LIMIT - total));
      if (!chunk) break;
      parts.push(chunk);
      total += chunk.length;
    }
    const data = new Uint8Array(total);
    let off = 0;
    for (const p of parts) { data.set(p, off); off += p.length; }

    if (!data.subarray(0, 4096).includes(0)) {
      body.innerHTML = html`<pre class="fcp-tar-text">${escHtml(DEC.decode(data))}${total >= LIMIT ? "\n…" : ""}</pre>`;
    } else {
      body.innerHTML = html`<div class="fcp-msg"><span>Binary content (not a TAR archive)</span></div>`;
    }
  } finally {
    br.release();
  }
}

// ─── Entry point ─────────────────────────────────────────────────────────────

export async function loadTar(url, body, name) {
  try {
    const entries = await openTar(url).then(t => t.entries);
    if (!body.isConnected) return;
    _renderListing(entries, body);
  } catch (err) {
    if (!body.isConnected) return;
    if (err instanceof NotTarError && name.toLowerCase().endsWith(".gz")) {
      await _showGzText(url, body);
    } else {
      body.innerHTML = html`<div class="fcp-msg"><span>${escHtml(err.message)}</span></div>`;
    }
  }
}
