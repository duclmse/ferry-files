import { escHtml, highlight, fmtSize, getFileExt, getIcon, is, isArchiveVisited } from "../utils/utils.js";
import { isSelected } from "../files/selection.js";
import { downloadUrl } from "../server/fetch.js";
import { html } from "../utils/html.js";
import { joinPath } from "../utils/path.js";

export function buildThumbCard(pane, item, query) {
  const name = item.name || "";
  const ext = getFileExt(name);
  const url = downloadUrl(item);
  const isImg = is(name, "image");
  const isDir = item.type === "folder";

  const preview = isImg
    ? html`<img
          src="${escHtml(url)}"
          loading="lazy"
          alt="${escHtml(name)}"
          onerror="this.style.display='none';this.nextElementSibling.style.display='flex'"
        />
        <div class="thumb-img-fallback">${getIcon(name, false, true)}</div>`
    : getIcon(name, isDir, true);

  const sel = isSelected(pane, item);
  return html`<div
    class="thumb-card${isArchiveVisited(url) ? " zip-visited" : ""}${sel ? " sel-active" : ""}"
    tabindex="-1"
    data-name="${escHtml(name)}"
    data-path="${escHtml(item.path || "")}"
    data-url="${escHtml(url)}"
    data-size="${escHtml(String(item.size ?? ""))}"
    data-type="${item.type}"
    title="${escHtml(joinPath(item.path || "", name))}"
  >
    <div class="thumb-preview">
      ${preview}
      ${!isDir && ext && !isImg ? html`<span class="ext-badge">${escHtml(ext)}</span>` : ""}
      <label class="sel-check">
        <input type="checkbox" class="sel-check-input" tabindex="-1" ${sel ? " checked" : ""} />
      </label>
    </div>
    <div class="thumb-info">
      <div class="thumb-name">${highlight(name, query)}</div>
      <div class="thumb-meta">${isDir ? escHtml(item.path || "") : fmtSize(item.size)}</div>
    </div>
  </div>`;
}

export function renderThumbs(pane, results, query) {
  if (!results.length) return "";
  return html`<div class="thumb-grid">
    ${results.map((item) => buildThumbCard(pane, item, query)).join("")}
  </div>`;
}
