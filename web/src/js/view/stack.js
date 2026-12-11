import { escHtml, getFileType, is, ICON_MAP } from "../utils/utils.js";
import { downloadUrl } from "../server/fetch.js";
import { html } from "../utils/html.js";
import { chevron } from "../icon.js";
import { state } from "../state.js";
import { buildThumbCard } from "./thumbs.js";

export const STACK_GROUPS = [
  { key: "folder", label: "Folders" },
  { key: "image",  label: "Images" },
  { key: "video",  label: "Videos" },
  { key: "audio",  label: "Audio" },
  { key: "doc",    label: "Documents" },
  { key: "code",   label: "Code" },
  { key: "arch",   label: "Archives" },
  { key: "file",   label: "Other" },
];

const ICON_BG = {
  folder: "rgba(245,166,35,0.15)",
  image: "rgba(108,99,255,0.15)",
  video: "rgba(231,76,60,0.15)",
  audio: "rgba(52,152,219,0.15)",
  doc: "rgba(108,99,255,0.12)",
  code: "rgba(46,204,113,0.15)",
  arch: "rgba(245,166,35,0.12)",
  file: "var(--bg4)",
};

export function renderStacks(results, query) {
  if (!results.length) return "";

  const groups = Object.fromEntries(STACK_GROUPS.map((g) => [g.key, []]));
  results.forEach((item) => {
    const type = getFileType(item.name || "", item.type === "folder");
    (groups[type] ?? groups["file"]).push(item);
  });

  return STACK_GROUPS.filter((g) => groups[g.key].length > 0)
    .map((g) => {
      const items = groups[g.key];
      const collapsed = state.stackCollapsed[g.key] ? "collapsed" : "";
      const bg = ICON_BG[g.key] || "var(--bg4)";

      const pile = html`<div class="stack-pile">
        ${items
          .slice(0, 3)
          .map((it, i) => {
            if (is(it.name || "", "image") && i === 0) {
              return html`<div class="stack-pile-card" style="background:${bg}">
                <img
                  src="${escHtml(downloadUrl(it))}"
                  class="stack-pile-img"
                  loading="lazy"
                  onerror="this.style.display='none'"
                />
              </div>`;
            }
            return html`<div class="stack-pile-card" style="background:${bg}">${ICON_MAP[g.key]?.[1] ?? ""}</div>`;
          })
          .join("")}
      </div>`;

      const bodyMaxH = collapsed ? "0px" : `${Math.ceil(items.length / 3) * 220 + 60}px`;

      return html`<div class="stack-section">
        <div class="stack-header ${collapsed}" data-group="${g.key}">
          <span class="stack-chevron">${chevron}</span>
          ${pile}
          <span class="stack-title">${g.label}</span>
          <span class="stack-count">${items.length.toLocaleString()}</span>
        </div>
        <div class="stack-body ${collapsed}" style="max-height:${bodyMaxH}">
          <div class="thumb-grid">
            ${items.map((item) => buildThumbCard(item, query)).join("")}
          </div>
        </div>
      </div>`;
    })
    .join("");
}
