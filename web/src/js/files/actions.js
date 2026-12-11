// Where fsd's file changes are offered: the context menu, the address bar's buttons, the
// selection bar, files dropped on the list, and the Delete and Ctrl/Cmd+Z keys.
import { elementEvt, idEvt, id } from "../utils/utils.js";
import { state } from "../state.js";
import { isFsd } from "../server/server.js";
import { fullPath } from "../utils/path.js";
import { selection } from "./selection.js";
import { newFolder, remove, rename, transfer, trash, undoTrash, upload, undoOffered } from "./ops.js";
import { picker } from "./picker.js";

const target = () => state.ctxTarget && { ...state.ctxTarget };
const chosen = () => [...selection.values()];

idEvt("ctx-rename", "click", () => target() && rename(target()));
idEvt("ctx-copy-to", "click", () => target() && transfer([target()], false));
idEvt("ctx-move-to", "click", () => target() && transfer([target()], true));
idEvt("ctx-trash", "click", () => target() && trash([target()]));
idEvt("ctx-delete", "click", () => target() && remove([target()]));
idEvt("ctx-new-folder", "click", () => target() && newFolder(fullPath(target())));

const fileInput = id("upload-input");
let uploadInto = null;
idEvt("ctx-upload", "click", () => {
  if (!target()) return;
  uploadInto = fullPath(target());
  fileInput?.click();
});
idEvt("addr-upload", "click", () => {
  uploadInto = state.search.folderPath;
  fileInput?.click();
});
idEvt("addr-new-folder", "click", () => newFolder(state.search.folderPath));
if (fileInput)
  elementEvt(fileInput, "change", () => {
    upload(fileInput.files, uploadInto);
    fileInput.value = "";
  });

elementEvt(document, "click", (e) => {
  if (e.target.closest("#sel-copy-btn")) transfer(chosen(), false);
  else if (e.target.closest("#sel-move-btn")) transfer(chosen(), true);
  else if (e.target.closest("#sel-trash-btn")) trash(chosen());
  else if (e.target.closest("#sel-delete-btn")) remove(chosen());
});

// Files dropped on the list go into the folder shown.
const main = id("main-content");
if (main) {
  const can = (e) => isFsd() && state.search.folderPath && [...(e.dataTransfer?.types || [])].includes("Files");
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
    upload(e.dataTransfer.files, state.search.folderPath);
  });
}

elementEvt(document, "keydown", (e) => {
  if (e.key.toLowerCase() !== "z" || !(e.ctrlKey || e.metaKey) || e.shiftKey || !undoOffered()) return;
  if (e.target.closest?.("input, textarea, [contenteditable]")) return;
  if (undoTrash()) e.preventDefault();
});

// Delete moves what's selected to the Trash, Shift+Delete deletes it for good; not while typing.
elementEvt(document, "keydown", (e) => {
  if (e.key !== "Delete" || !isFsd() || !selection.size) return;
  if (e.target.closest?.("input, textarea, [contenteditable]")) return;
  if (picker.overlay?.classList.contains("open")) return;
  e.preventDefault();
  if (e.shiftKey) remove(chosen());
  else trash(chosen());
});
