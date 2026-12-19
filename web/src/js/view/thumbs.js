import { escHtml, highlight, fmtSize, getFileExt, getIcon, is, isArchiveVisited } from "../utils/utils.js";
import { isSelected } from "../files/selection.js";
import { downloadUrl } from "../server/fetch.js";
import { html } from "../utils/html.js";
import { joinPath } from "../utils/path.js";

/** `name` split at its last dot: the stem (truncated with an ellipsis when the name doesn't
    fit) and the extension after it (kept whole, so a cut name still shows its kind). A folder's
    name is never split: a dot in it isn't an extension. */
function splitExt(name, isDir) {
  const i = isDir ? -1 : name.lastIndexOf(".");
  return i > 0 && i < name.length - 1 ? [name.slice(0, i), name.slice(i)] : [name, ""];
}

export function buildThumbCard(pane, item, query) {
  const name = item.name || "";
  const ext = getFileExt(name);
  const url = downloadUrl(item);
  const isImg = is(name, "image");
  const isDir = item.type === "folder";
  const [nameStem, nameExt] = splitExt(name, isDir);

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
      <div class="thumb-name">
        <span class="thumb-name-stem">${highlight(nameStem, query)}</span><span
          class="thumb-name-ext"
          >${highlight(nameExt, query)}</span
        >
      </div>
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
