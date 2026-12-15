// What's selected (checkboxes, Ctrl/Cmd+click) and the bar that shows what can be done with it:
// one Map per pane, but one shared `#sel-bar` — it always reflects whichever pane is active.
import { elementEvt, qa, id } from "../utils/utils.js";
import { html } from "../utils/html.js";
import { fullPath } from "../utils/path.js";
import { activePane } from "../state.js";

export function itemKey(item) {
  return fullPath(item);
}

export function isSelected(pane, item) {
  return pane.selection.has(itemKey(item));
}

export function toggleSelection(pane, item) {
  const key = itemKey(item);
  if (pane.selection.has(key)) pane.selection.delete(key);
  else pane.selection.set(key, item);
  renderSelBar(pane);
}

export function clearSelection(pane) {
  pane.selection.clear();
  renderSelBar(pane);
  qa(".sel-cb, .sel-check-input, .sel-check-finder-input", pane.rootEl).forEach((cb) => (cb.checked = false));
  qa("tr.sel-active, .thumb-card.sel-active, .item.sel-active", pane.rootEl).forEach((el) =>
    el.classList.remove("sel-active")
  );
}

/** Shows `pane`'s selection in the shared `#sel-bar`; a no-op for a pane that isn't active. */
export function renderSelBar(pane) {
  if (pane.id !== activePane().id) return;
  const bar = id("sel-bar");
  if (!bar) return;
  const n = pane.selection.size;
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
    <button class="sel-bar-btn" id="sel-rename-btn">Rename…</button>
    <button class="sel-bar-btn" id="sel-copy-btn">Copy to…</button>
    <button class="sel-bar-btn" id="sel-move-btn">Move to…</button>
    <button class="sel-bar-btn" id="sel-trash-btn">Move to Trash</button>
    <button class="sel-bar-btn sel-bar-danger" id="sel-delete-btn">Delete for good…</button>
    <button class="sel-bar-btn sel-bar-clear" id="sel-clear-btn">Clear</button>
  `;
}

elementEvt(document, "click", (e) => {
  if (e.target.closest("#sel-clear-btn")) clearSelection(activePane());
});
