// What's selected (checkboxes, Ctrl/Cmd+click) and the bar that shows what can be done with it.
import { elementEvt, qa, id } from "../utils/utils.js";
import { isFsd } from "../server/server.js";
import { html } from "../utils/html.js";
import { fullPath } from "../utils/path.js";

export const selection = new Map(); // itemKey → item

export function itemKey(item) {
  return fullPath(item);
}

export function isSelected(item) {
  return selection.has(itemKey(item));
}

export function toggleSelection(item) {
  const key = itemKey(item);
  if (selection.has(key)) selection.delete(key);
  else selection.set(key, item);
  _renderBar();
}

export function clearSelection() {
  selection.clear();
  _renderBar();
  qa(".sel-cb, .sel-check-input, .sel-check-finder-input").forEach(cb => cb.checked = false);
  qa("tr.sel-active, .thumb-card.sel-active, .item.sel-active").forEach(el => el.classList.remove("sel-active"));
}

function _renderBar() {
  const bar = id("sel-bar");
  if (!bar) return;
  const n = selection.size;
  if (!n) {
    bar.className = "sel-bar hidden";
    bar.innerHTML = "";
    return;
  }
  bar.className = "sel-bar";
  bar.innerHTML = html`
    <span class="sel-bar-count">${n} item${n > 1 ? "s" : ""} selected</span>
    <button class="sel-bar-btn" id="sel-save-btn">
      <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.5">
        <path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/>
        <polyline points="7 10 12 15 17 10"/>
        <line x1="12" y1="15" x2="12" y2="3"/>
      </svg>
      Save to disk
    </button>
    ${isFsd()
      ? html`<button class="sel-bar-btn" id="sel-copy-btn">Copy to…</button>
          <button class="sel-bar-btn" id="sel-move-btn">Move to…</button>
          <button class="sel-bar-btn" id="sel-trash-btn">Move to Trash</button>
          <button class="sel-bar-btn sel-bar-danger" id="sel-delete-btn">Delete for good…</button>`
      : ""}
    <button class="sel-bar-btn sel-bar-clear" id="sel-clear-btn">Clear</button>
  `;
}

elementEvt(document, "click", (e) => {
  if (e.target.closest("#sel-clear-btn")) clearSelection();
});
