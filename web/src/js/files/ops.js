// Changing files through fsd's /fs/* routes: new folder, rename, copy, move, Trash, delete,
// upload. fsd asks for its token for all of them (Settings › fsd token); Everything's server
// can't change files, so none of this is offered there.
import { debug, idEvt, id, showToast } from "../utils/utils.js";
import { state } from "../state.js";
import { fsdJson } from "../server/server.js";
import { baseName, fullPath, joinPath, parentOf } from "../utils/path.js";
import { clearSelection } from "./selection.js";
import { doSearch } from "../search.js";
import { fromTo, hideProgress, showProgress } from "./progress.js";
import { pickFolder } from "./picker.js";

const q = (p) => encodeURIComponent(p);
const what = (items) => (items.length === 1 ? `"${items[0].name}"` : `${items.length} items`);

/** Runs `work`, says how it went, and shows the folder again as it now is. */
async function run(work, done) {
  try {
    await work();
    if (done) showToast(done);
  } catch (e) {
    debug("[fileops] failed", { error: e.message });
    showToast(e.message);
  }
  hideProgress();
  doSearch(0);
}

/** A name for something new or renamed: one name, not a path. */
function askName(message, initial = "") {
  const name = window.prompt(message, initial)?.trim();
  if (!name) return null;
  if (/[\\/]/.test(name) || name === "." || name === "..") {
    showToast("A name can't hold / or \\");
    return null;
  }
  return name;
}

export function newFolder(inFolder) {
  if (!inFolder) return;
  const name = askName(`New folder in ${inFolder}:`, "New folder");
  if (!name) return;
  run(() => fsdJson(`/fs/mkdir?path=${q(joinPath(inFolder, name))}`, { method: "POST" }), `Made "${name}"`);
}

export function rename(item) {
  const from = fullPath(item);
  const name = askName("Rename to:", item.name);
  if (!name || name === item.name) return;
  run(() => fromTo("move", from, joinPath(parentOf(from), name)), `Renamed to "${name}"`);
}

/** Copies or moves `items` into a folder chosen in the picker. */
export async function transfer(items, move) {
  if (!items.length) return;
  const start = state.search.folderPath || parentOf(fullPath(items[0]));
  const dest = await pickFolder(`${move ? "Move" : "Copy"} ${what(items)} into…`, start);
  if (!dest) return;
  run(async () => {
    for (const [i, item] of items.entries()) {
      const from = fullPath(item);
      const to = joinPath(dest, item.name);
      if (from === to) throw new Error(`"${item.name}" is already there`);
      const label = `${move ? "Moving" : "Copying"} ${items.length > 1 ? `${i + 1} of ${items.length}: ` : ""}"${item.name}"`;
      showProgress(label, 0);
      await fromTo(move ? "move" : "copy", from, to, label);
    }
    clearSelection();
  }, `${move ? "Moved" : "Copied"} ${what(items)} to ${baseName(dest)}`);
}

// ─── Trash and delete

/** Moves `items` to the Trash; those that can't go there (no Trash on that disk) may be deleted for good. */
export function trash(items) {
  if (!items.length) return;
  if (!state.fsdTrash) return remove(items, "This fsd has no Trash to move them to. ");
  run(async () => {
    const left = [];
    const went = [];
    for (const item of items) {
      try {
        await fsdJson(`/fs/delete?path=${q(fullPath(item))}&trash=true`, { method: "DELETE" });
        went.push(item);
      } catch (e) {
        left.push([item, e.message]);
      }
    }
    clearSelection();
    if (went.length) offerUndo(went);
    if (left.length) {
      const why = left.length === 1 ? `${left[0][1]}. ` : `${left.length} of them couldn't go to the Trash. `;
      if (window.confirm(`${why}Delete ${what(left.map(([i]) => i))} for good? This can't be undone.`)) {
        for (const [item] of left) await fsdJson(`/fs/delete?path=${q(fullPath(item))}`, { method: "DELETE" });
      } else {
        throw new Error(`Left ${what(left.map(([i]) => i))} where ${left.length === 1 ? "it was" : "they were"}`);
      }
    }
  });
}

// ─── Undo: the last move to the Trash, put back while its bar shows (or by Ctrl/Cmd+Z)

const undoBar = id("undo-bar");
let undoItems = null;
let undoTimer;

function offerUndo(items) {
  if (!undoBar) return;
  undoItems = state.fsdRestore ? items : null;
  id("undo-text").textContent = `Moved ${what(items)} to the Trash`;
  id("undo-btn").style.display = undoItems ? "" : "none";
  undoBar.classList.add("open");
  clearTimeout(undoTimer);
  undoTimer = setTimeout(() => {
    undoBar.classList.remove("open");
    undoItems = null;
  }, 10000);
}

/** Whether an undo is on offer now. */
export const undoOffered = () => undoItems !== null;

export function undoTrash() {
  const items = undoItems;
  if (!items) return false;
  undoItems = null;
  clearTimeout(undoTimer);
  undoBar?.classList.remove("open");
  run(async () => {
    for (const item of items) await fsdJson(`/fs/restore?path=${q(fullPath(item))}`, { method: "POST" });
  }, `Put ${what(items)} back`);
  return true;
}

idEvt("undo-btn", "click", () => undoTrash());

/** Deletes `items` for good, once the user says so. */
export function remove(items, why = "") {
  if (!items.length) return;
  if (!window.confirm(`${why}Delete ${what(items)} for good? This can't be undone.`)) return;
  run(async () => {
    for (const item of items) await fsdJson(`/fs/delete?path=${q(fullPath(item))}`, { method: "DELETE" });
    clearSelection();
  }, `Deleted ${what(items)}`);
}

export function upload(files, inFolder) {
  if (!inFolder || !files?.length) return;
  const list = [...files];
  run(async () => {
    for (const [i, file] of list.entries()) {
      showProgress(`Uploading ${list.length > 1 ? `${i + 1} of ${list.length}: ` : ""}"${file.name}"`, i / list.length);
      await fsdJson(`/fs/write?path=${q(joinPath(inFolder, file.name))}`, { method: "PUT", body: file });
    }
  }, `Uploaded ${list.length === 1 ? `"${list[0].name}"` : `${list.length} files`} to ${baseName(inFolder)}`);
}
