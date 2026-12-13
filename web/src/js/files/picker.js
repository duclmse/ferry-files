// Choosing a folder on fsd, for a copy or move: browse from a folder or type one.
import { elementEvt, idEvt, id, escHtml } from "../utils/utils.js";
import { html } from "../utils/html.js";
import { state } from "../state.js";
import { fsdJson } from "../server/server.js";
import { crumbs, parentOf } from "../utils/path.js";
import { askText } from "../ui/dialog.js";

const q = (p) => encodeURIComponent(p);

export const picker = {
  overlay: id("pick-overlay"),
  title: id("pick-title"),
  crumbs: id("pick-crumbs"),
  list: id("pick-list"),
  path: id("pick-path"),
  resolve: null,
};

/** Asks for a folder, browsing fsd's from `start`; the path typed or browsed to, or null. */
export function pickFolder(title, start) {
  if (!picker.overlay) return askText(title, { value: start || "/", ok: "Choose" }).then((p) => p || null);
  picker.title.textContent = title;
  picker.overlay.classList.add("open");
  showPicked(start || "/");
  setTimeout(() => picker.path.focus(), 0);
  return new Promise((resolve) => (picker.resolve = resolve));
}

function closePicker(path) {
  picker.overlay.classList.remove("open");
  picker.resolve?.(path);
  picker.resolve = null;
}

async function showPicked(folder) {
  picker.path.value = folder;
  picker.crumbs.innerHTML = crumbs(folder)
    .map((c) => html`<button class="pick-crumb" data-pick="${escHtml(c.path)}">${escHtml(c.name)}</button>`)
    .join('<span class="crumb-sep">›</span>');
  picker.list.innerHTML = html`<div class="pick-note">Loading…</div>`;
  try {
    const list = await fsdJson(`/fs/read?path=${q(folder)}`);
    if (picker.path.value !== folder) return;
    const dirs = list
      .filter((e) => e.is_dir && (state.showHidden || !e.name.startsWith(".")))
      .sort((a, b) => a.name.localeCompare(b.name, undefined, { numeric: true, sensitivity: "base" }));
    picker.list.innerHTML = dirs.length
      ? dirs.map((d) => html`<button class="pick-row" data-pick="${escHtml(d.path)}">📁 ${escHtml(d.name)}</button>`).join("")
      : html`<div class="pick-note">No folders in here</div>`;
  } catch (e) {
    picker.list.innerHTML = html`<div class="pick-note">${escHtml(e.message)}</div>`;
  }
}

if (picker.overlay) {
  elementEvt(picker.overlay, "click", (e) => {
    if (e.target === picker.overlay) return closePicker(null);
    const to = e.target.closest("[data-pick]")?.dataset.pick;
    if (to) showPicked(to);
  });
  idEvt("pick-up", "click", () => {
    const up = parentOf(picker.path.value);
    if (up) showPicked(up);
  });
  idEvt("pick-cancel", "click", () => closePicker(null));
  idEvt("pick-ok", "click", () => closePicker(picker.path.value.trim() || null));
  elementEvt(picker.path, "keydown", (e) => {
    if (e.key === "Enter") showPicked(picker.path.value.trim());
    if (e.key === "Escape") closePicker(null);
  });
}
