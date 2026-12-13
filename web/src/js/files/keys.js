// The app's keys for files, as Ferry has them (`keys.rs` in ferry-ui), where a browser lets the
// page have them: F2 rename, F7 new folder, copy, cut and paste, select all, hidden files, up,
// type a path, F5/F6 copy or move to, Delete and Cmd+Backspace, ↑ ↓ ← → in the column view, and
// typing a name's first letters to go to it. Not while typing in a field or a dialog is open.
import { elementEvt, id, qa, showToast } from "../utils/utils.js";
import { state } from "../state.js";
import { fullPath } from "../utils/path.js";
import { addressPath } from "../view/address.js";
import { colRows, columnKey, keyColumn, keyItem, pickRow } from "../view/finder.js";
import { isSelected, selection, toggleSelection } from "./selection.js";
import { newFolder, remove, rename, transfer, trash, upload } from "./ops.js";
import { renameMany, renameManyOpen } from "./rename-many.js";
import { dialogOpen } from "../ui/dialog.js";

const itemOf = ({ name, path, url, size, type }) => ({ name, path: path ?? "", url, size, type });

/** The item the keys act on when nothing is selected: the row focused, or the column's pick. */
function focused() {
  const el = document.activeElement?.closest?.("#main-content [data-name]");
  if (el) return itemOf(el.dataset);
  if (state.view === "col") return keyItem();
  return null;
}

/** What a command acts on: what's selected, else the item focused. */
function targets() {
  if (selection.size) return [...selection.values()];
  const one = focused();
  return one ? [one] : [];
}

/** The rows shown, in order: the list's or cards, or the keys' column in the column view. */
function shownRows() {
  if (state.view === "col") {
    const i = keyColumn();
    return i == null ? [] : colRows(i);
  }
  return [...qa("#main-content [data-name]")];
}

function busy(e) {
  if (e.target.closest?.("input, textarea, select, [contenteditable], .cm-editor")) return true;
  if (renameManyOpen()) return true;
  if (!id("signin")?.hidden || dialogOpen()) return true;
  return !!document.querySelector(".settings-overlay.open, .shortcuts-overlay.open, #ctx-menu.open");
}

function folderShown() {
  const folder = addressPath();
  if (!folder) showToast("Open a folder first.");
  return folder;
}

function renameTargets() {
  const items = targets();
  if (items.length === 1) rename(items[0]);
  else if (items.length > 1) renameMany(items);
}

function selectAll() {
  for (const row of shownRows()) {
    const item = itemOf(row.dataset);
    if (!isSelected(item)) toggleSelection(item);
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

// ─── Copy, cut and paste: the page's own clipboard of items; the system's gets their paths.
let _clip = null;

function copyItems(move) {
  const items = targets();
  if (!items.length) return false;
  _clip = { items, move };
  navigator.clipboard?.writeText(items.map(fullPath).join("\n")).catch(() => {});
  showToast(`${move ? "Cut" : "Copied"} ${items.length === 1 ? `"${items[0].name}"` : `${items.length} items`}: paste in a folder to ${move ? "move" : "copy"} ${items.length === 1 ? "it" : "them"}`);
  return true;
}

elementEvt(document, "paste", (e) => {
  if (busy(e)) return;
  const files = e.clipboardData?.files;
  // Files copied in the system's file manager: uploaded here.
  if (files?.length) {
    const folder = folderShown();
    if (!folder) return;
    e.preventDefault();
    upload(files, folder);
    return;
  }
  if (!_clip) return;
  const folder = folderShown();
  if (!folder) return;
  e.preventDefault();
  const { items, move } = _clip;
  // A cut is pasted once: the items aren't where they were any more.
  if (move) _clip = null;
  transfer(items, move, folder);
});

// ─── Typing a name's first letters goes to it.
let _typed = "";
let _typedAt = 0;

function typeAhead(ch) {
  const now = Date.now();
  _typed = now - _typedAt > 1000 ? ch : _typed + ch;
  _typedAt = now;
  const want = _typed.toLowerCase();
  const rows = shownRows();
  const row = rows.find((r) => (r.dataset.name || "").toLowerCase().startsWith(want));
  if (!row) return;
  if (state.view === "col") pickRow(keyColumn(), row);
  else {
    row.focus();
    row.scrollIntoView({ block: "nearest" });
  }
}

elementEvt(document, "keydown", (e) => {
  if (e.defaultPrevented || busy(e)) return;
  const mod = e.metaKey || e.ctrlKey;
  const key = e.key;
  const own = (f) => {
    e.preventDefault();
    f();
  };

  if (key === "F2" && !mod) return own(renameTargets);
  if (key === "F7" || (mod && e.shiftKey && key.toLowerCase() === "n"))
    return own(() => {
      const folder = folderShown();
      if (folder) newFolder(folder);
    });
  // F5 and F6 only with something selected, so F5 still reloads the page otherwise.
  if ((key === "F5" || key === "F6") && !mod && selection.size)
    return own(() => transfer(targets(), key === "F6"));

  if (mod && !e.shiftKey && !e.altKey) {
    switch (key.toLowerCase()) {
      case "a":
        return own(selectAll);
      case ".":
        return own(toggleHidden);
      case "l":
        return own(() => id("addr-edit")?.click());
      case "c":
      case "x":
        // Text selected on the page is copied as text.
        if (String(globalThis.getSelection?.() ?? "")) return;
        if (copyItems(key.toLowerCase() === "x")) e.preventDefault();
        return;
      case "arrowup":
        return own(() => id("addr-up")?.click());
      case "backspace": {
        const items = targets();
        if (items.length) own(() => trash(items));
        return;
      }
    }
  }
  if (e.altKey && !mod && key === "ArrowUp") return own(() => id("addr-up")?.click());

  if (key === "Delete" || (key === "Backspace" && e.shiftKey && !e.altKey)) {
    const items = targets();
    if (!items.length) return;
    return own(() => (e.shiftKey ? remove(items) : trash(items)));
  }
  if (key === "Backspace" && !mod && !e.altKey) return own(() => id("addr-up")?.click());

  if (mod || e.altKey) return;
  if (state.view === "col" && columnKey(e)) return e.preventDefault();

  // Letters and digits go to a name; the page's own one-key commands (/, ?, 1–4) stay theirs.
  if (key.length === 1 && key !== " " && !"/?1234".includes(key)) typeAhead(key);
});
