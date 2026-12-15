// The app's keys for files, as Ferry has them (`keys.rs` in ferry-ui), where a browser lets the
// page have them: F2 rename, F7 new folder, copy, cut and paste, select all, hidden files, up,
// type a path, F5/F6 copy or move to, Delete and Cmd+Backspace, ↑ ↓ ← → in the column view, and
// typing a name's first letters to go to it. Not while typing in a field or a dialog is open. All
// of these act on the active pane.
import { elementEvt, id, q, qa, showToast } from "../utils/utils.js";
import { activePane } from "../state.js";
import { fullPath } from "../utils/path.js";
import { isSelected, toggleSelection } from "./selection.js";
import { newFolder, remove, rename, transfer, trash, upload } from "./ops.js";
import { renameMany, renameManyOpen } from "./rename-many.js";
import { dialogOpen } from "../ui/dialog.js";

const itemOf = ({ name, path, url, size, type }) => ({ name, path: path ?? "", url, size, type });

/** The item the keys act on when nothing is selected: the row focused, or the column's pick. */
function focused(pane) {
  const el = document.activeElement?.closest?.(".main-content [data-name]");
  if (el && pane.rootEl.contains(el)) return itemOf(el.dataset);
  if (pane.view === "col") return pane.controller.finder.keyItem();
  return null;
}

/** What a command acts on: what's selected, else the item focused. */
function targets(pane) {
  if (pane.selection.size) return [...pane.selection.values()];
  const one = focused(pane);
  return one ? [one] : [];
}

/** The rows shown, in order: the list's or cards, or the keys' column in the column view. */
function shownRows(pane) {
  if (pane.view === "col") {
    const i = pane.controller.finder.keyColumn();
    return i == null ? [] : pane.controller.finder.colRows(i);
  }
  return [...qa(".main-content [data-name]", pane.rootEl)];
}

function busy(e) {
  if (e.target.closest?.("input, textarea, select, [contenteditable], .cm-editor")) return true;
  if (renameManyOpen()) return true;
  if (!id("signin")?.hidden || dialogOpen()) return true;
  return !!document.querySelector(".settings-overlay.open, .shortcuts-overlay.open, #ctx-menu.open");
}

function folderShown(pane) {
  const folder = pane.controller.address.addressPath();
  if (!folder) showToast("Open a folder first.");
  return folder;
}

function renameTargets(pane) {
  const items = targets(pane);
  if (items.length === 1) rename(items[0]);
  else if (items.length > 1) renameMany(items);
}

function selectAll(pane) {
  for (const row of shownRows(pane)) {
    const item = itemOf(row.dataset);
    if (!isSelected(pane, item)) toggleSelection(pane, item);
    row.classList.add("sel-active");
    const cb = row.querySelector(".sel-cb, .sel-check-input, .sel-check-finder-input");
    if (cb) cb.checked = true;
  }
}

function toggleHidden() {
  const toggle = id("hidden-toggle");
  if (!toggle) return;
  toggle.checked = !toggle.checked;
  toggle.dispatchEvent(new Event("change"));
  showToast(toggle.checked ? "Hidden files shown" : "Hidden files hidden");
}

// ─── Copy, cut and paste: the page's own clipboard of items, shared across both panes (the point
// of two panes is pasting what was copied in one into the other); the system's gets their paths.
let _clip = null;

function copyItems(pane, move) {
  const items = targets(pane);
  if (!items.length) return false;
  _clip = { items, move };
  navigator.clipboard?.writeText(items.map(fullPath).join("\n")).catch(() => {});
  showToast(`${move ? "Cut" : "Copied"} ${items.length === 1 ? `"${items[0].name}"` : `${items.length} items`}: paste in a folder to ${move ? "move" : "copy"} ${items.length === 1 ? "it" : "them"}`);
  return true;
}

elementEvt(document, "paste", (e) => {
  if (busy(e)) return;
  const pane = activePane();
  const files = e.clipboardData?.files;
  // Files copied in the system's file manager: uploaded here.
  if (files?.length) {
    const folder = folderShown(pane);
    if (!folder) return;
    e.preventDefault();
    upload(files, folder, pane);
    return;
  }
  if (!_clip) return;
  const folder = folderShown(pane);
  if (!folder) return;
  e.preventDefault();
  const { items, move } = _clip;
  // A cut is pasted once: the items aren't where they were any more.
  if (move) _clip = null;
  transfer(items, move, folder, pane);
});

// ─── Typing a name's first letters goes to it.
let _typed = "";
let _typedAt = 0;

function typeAhead(pane, ch) {
  const now = Date.now();
  _typed = now - _typedAt > 1000 ? ch : _typed + ch;
  _typedAt = now;
  const want = _typed.toLowerCase();
  const rows = shownRows(pane);
  const row = rows.find((r) => (r.dataset.name || "").toLowerCase().startsWith(want));
  if (!row) return;
  if (pane.view === "col") pane.controller.finder.pickRow(pane.controller.finder.keyColumn(), row);
  else {
    row.focus();
    row.scrollIntoView({ block: "nearest" });
  }
}

elementEvt(document, "keydown", (e) => {
  if (e.defaultPrevented || busy(e)) return;
  const pane = activePane();
  const mod = e.metaKey || e.ctrlKey;
  const key = e.key;
  const own = (f) => {
    e.preventDefault();
    f();
  };

  if (key === "F2" && !mod) return own(() => renameTargets(pane));
  if (key === "F7" || (mod && e.shiftKey && key.toLowerCase() === "n"))
    return own(() => {
      const folder = folderShown(pane);
      if (folder) newFolder(folder);
    });
  // F5 and F6 only with something selected, so F5 still reloads the page otherwise.
  if ((key === "F5" || key === "F6") && !mod && pane.selection.size)
    return own(() => transfer(targets(pane), key === "F6", null, pane));

  if (mod && !e.shiftKey && !e.altKey) {
    switch (key.toLowerCase()) {
      case "a":
        return own(() => selectAll(pane));
      case ".":
        return own(toggleHidden);
      case "l":
        return own(() => q(".addr-edit-btn", pane.rootEl)?.click());
      case "c":
      case "x":
        // Text selected on the page is copied as text.
        if (String(globalThis.getSelection?.() ?? "")) return;
        if (copyItems(pane, key.toLowerCase() === "x")) e.preventDefault();
        return;
      case "arrowup":
        return own(() => q(".addr-up", pane.rootEl)?.click());
      case "backspace": {
        const items = targets(pane);
        if (items.length) own(() => trash(items, pane));
        return;
      }
    }
  }
  if (e.altKey && !mod && key === "ArrowUp") return own(() => q(".addr-up", pane.rootEl)?.click());

  if (key === "Delete" || (key === "Backspace" && e.shiftKey && !e.altKey)) {
    const items = targets(pane);
    if (!items.length) return;
    return own(() => (e.shiftKey ? remove(items, "", pane) : trash(items, pane)));
  }
  if (key === "Backspace" && !mod && !e.altKey) return own(() => q(".addr-up", pane.rootEl)?.click());

  if (mod || e.altKey) return;
  if (pane.view === "col" && pane.controller.finder.columnKey(e)) return e.preventDefault();

  // Letters and digits go to a name; the page's own one-key commands (/, ?, 1–4) stay theirs.
  if (key.length === 1 && key !== " " && !"/?1234".includes(key)) typeAhead(pane, key);
});
