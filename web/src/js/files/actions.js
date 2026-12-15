// Where fsd's file changes are offered: the context menu, the address bar's buttons, the
// selection bar, files dropped on a pane's list, and Ctrl/Cmd+Z; the other keys are keys.js's.
//
// The address bar's own buttons (New folder, Upload) and the drop target are inside each pane, but
// a click or drop there always fires that pane's capture-phase `mousedown` first (panes.js), so
// `activePane()` already names the right pane by the time these handlers run.
import { elementEvt, q } from "../utils/utils.js";
import { activePane } from "../state.js";
import { fullPath } from "../utils/path.js";
import { newFolder, remove, rename, transfer, trash, undoTrash, upload, undoOffered } from "./ops.js";
import { renameMany } from "./rename-many.js";
import "./keys.js";

const target = () => activePane().ctxTarget && { ...activePane().ctxTarget };
const chosen = () => [...activePane().selection.values()];

let uploadInto = null;

elementEvt(document, "click", (e) => {
  // Rename on one of several selected renames them all (Rename many).
  if (e.target.closest("#ctx-rename")) {
    const t = target();
    if (!t) return;
    const pane = activePane();
    if (pane.selection.size > 1 && pane.selection.has(fullPath(t))) renameMany(chosen());
    else rename(t);
    return;
  }
  if (e.target.closest("#ctx-copy-to")) return target() && transfer([target()], false, null, activePane());
  if (e.target.closest("#ctx-move-to")) return target() && transfer([target()], true, null, activePane());
  if (e.target.closest("#ctx-trash")) return target() && trash([target()], activePane());
  if (e.target.closest("#ctx-delete")) return target() && remove([target()], "", activePane());
  if (e.target.closest("#ctx-new-folder")) return target() && newFolder(fullPath(target()));
  if (e.target.closest("#ctx-upload")) {
    if (!target()) return;
    const pane = activePane();
    uploadInto = fullPath(target());
    q(".upload-input", pane.rootEl)?.click();
    return;
  }

  if (e.target.closest(".addr-new-folder")) return newFolder(activePane().search.folderPath);
  if (e.target.closest(".addr-upload")) {
    const pane = activePane();
    uploadInto = pane.search.folderPath;
    q(".upload-input", pane.rootEl)?.click();
    return;
  }

  if (e.target.closest("#sel-rename-btn")) {
    const items = chosen();
    if (items.length === 1) rename(items[0]);
    else renameMany(items);
  } else if (e.target.closest("#sel-copy-btn")) transfer(chosen(), false, null, activePane());
  else if (e.target.closest("#sel-move-btn")) transfer(chosen(), true, null, activePane());
  else if (e.target.closest("#sel-trash-btn")) trash(chosen(), activePane());
  else if (e.target.closest("#sel-delete-btn")) remove(chosen(), "", activePane());
});

elementEvt(document, "change", (e) => {
  const fileInput = e.target.closest(".upload-input");
  if (fileInput) {
    upload(fileInput.files, uploadInto, activePane());
    fileInput.value = "";
  }
});

/** Files dropped on `pane`'s list go into `pane`'s folder shown, wired once per pane at init. */
export function wireDragDrop(pane) {
  const main = q(".main-content", pane.rootEl);
  if (!main) return;
  const can = (e) => pane.search.folderPath && [...(e.dataTransfer?.types || [])].includes("Files");
  elementEvt(main, "dragover", (e) => {
    if (!can(e)) return;
    e.preventDefault();
    main.classList.add("drop-target");
  });
  elementEvt(main, "dragleave", () => main.classList.remove("drop-target"));
  elementEvt(main, "drop", (e) => {
    main.classList.remove("drop-target");
    if (!can(e)) return;
    e.preventDefault();
    upload(e.dataTransfer.files, pane.search.folderPath, pane);
  });
}

elementEvt(document, "keydown", (e) => {
  if (e.key.toLowerCase() !== "z" || !(e.ctrlKey || e.metaKey) || e.shiftKey || !undoOffered()) return;
  if (e.target.closest?.("input, textarea, [contenteditable]")) return;
  if (undoTrash()) e.preventDefault();
});
