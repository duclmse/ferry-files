// Changing files through fsd's /fs/* routes: new folder, rename, copy, move, Trash, delete,
// upload. fsd asks for its token for all of them (Settings › fsd token).
import { debug, idEvt, id, showToast } from "../utils/utils.js";
import { state } from "../state.js";
import { base, fsdHeaders, fsdJson } from "../server/server.js";
import { baseName, fullPath, joinPath, parentOf, sepOf } from "../utils/path.js";
import { clearSelection } from "./selection.js";
import { refreshShown } from "../search.js";
import { fromTo, hideProgress, putFile, showProgress } from "./progress.js";
import { pickFolder } from "./picker.js";
import { askText, askYes } from "../ui/dialog.js";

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
  refreshShown();
}

const badName = (name) =>
  !name ? "Type a name." : /[\\/]/.test(name) ? "A name can't hold / or \\." : name === "." || name === ".." ? `"${name}" can't be a name.` : null;

/** A name for something new or renamed, asked in the page: one name, not a path; null when cancelled. */
async function askName(title, { text, value = "", ok, selectTo } = {}) {
  return (await askText(title, { text, value, ok, selectTo, check: badName })) || null;
}

export async function newFolder(inFolder) {
  if (!inFolder) return;
  const name = await askName("New folder", { text: `In ${inFolder}`, value: "New folder", ok: "Make folder" });
  if (!name) return;
  run(async () => {
    await vacant("", joinPath(inFolder, name));
    await fsdJson(`/fs/mkdir?path=${q(joinPath(inFolder, name))}`, { method: "POST" });
  }, `Made "${name}"`);
}

// The page looks first and asks before replacing anything. What's replaced goes to the Trash first
// (or, with no Trash, is deleted for good, as the question says), never written over: the page
// never sends fsd's replace=true, so a name taken after it looked is refused (409), not replaced.
// An older fsd, which replaced without asking, is kept safe by the look alone.

/** Whether something is at `path` on fsd. */
async function exists(path) {
  const res = await fetch(`${base()}/fs/read?path=${q(path)}`, { method: "HEAD", headers: fsdHeaders() });
  if (res.status === 404) return false;
  if (res.ok) return true;
  if (res.status === 401) throw new Error("fsd wants its token for this: set it in Settings.");
  throw new Error(`Couldn't check ${baseName(path)} (HTTP ${res.status})`);
}

/** Throws when `to` is taken, unless it's `from` itself under another case. */
async function vacant(from, to) {
  if (from.toLowerCase() === to.toLowerCase()) return;
  if (await exists(to)) throw new Error(`There's already a "${baseName(to)}" in ${baseName(parentOf(to)) || parentOf(to)}`);
}

/**
 * Of `pairs` ([from, to]), the `to`s something is at already: `from` itself under another case
 * doesn't count. Throws when a `to` holds its `from`, which replacing it would take away too.
 */
async function taken(pairs) {
  const out = [];
  for (const [from, to] of pairs) {
    if (from.toLowerCase() === to.toLowerCase() || !(await exists(to))) continue;
    if (from && `${from}${sepOf(from)}`.startsWith(`${to}${sepOf(to)}`))
      throw new Error(`"${baseName(to)}" holds "${baseName(from)}", so it can't be replaced by it`);
    out.push(to);
  }
  return out;
}

/**
 * Asks before replacing what's at `paths` in `folder`: the set of paths to replace (empty when
 * nothing's in the way), or null when the user says no.
 */
async function askReplace(paths, folder) {
  if (!paths.length) return new Set();
  const names = paths.map((p) => `"${baseName(p)}"`);
  const shown = names.length <= 5 ? names.join(", ") : `${names.slice(0, 5).join(", ")} and ${names.length - 5} more`;
  const where = baseName(folder) || folder;
  const head =
    paths.length === 1 ? `There's already a ${shown} in ${where}.` : `${paths.length} of these are already in ${where}: ${shown}.`;
  const fate = state.fsdTrash
    ? `The one${paths.length === 1 ? "" : "s"} there now go${paths.length === 1 ? "es" : ""} to the Trash.`
    : `This fsd has no Trash: the one${paths.length === 1 ? "" : "s"} there now ${paths.length === 1 ? "is" : "are"} deleted for good, which can't be undone.`;
  const yes = await askYes(`Replace ${paths.length === 1 ? shown : `${paths.length} items`}?`, {
    text: `${head}\n${fate}`,
    ok: "Replace",
    cancel: "Don't replace",
    danger: !state.fsdTrash,
  });
  return yes ? new Set(paths) : null;
}

/** `askReplace` for `pairs` going into `folder`; null (said why) when not to go on. */
async function checkFirst(pairs, folder) {
  try {
    return await askReplace(await taken(pairs), folder);
  } catch (e) {
    showToast(e.message);
    return null;
  }
}

/** Takes what's at `path` out of the way of what replaces it: to the Trash, or for good without one. */
async function clearWay(path) {
  if (!state.fsdTrash) return fsdJson(`/fs/delete?path=${q(path)}`, { method: "DELETE" });
  try {
    await fsdJson(`/fs/delete?path=${q(path)}&trash=true`, { method: "DELETE" });
  } catch (e) {
    throw new Error(`Couldn't move "${baseName(path)}" to the Trash, so it wasn't replaced: ${e.message}`);
  }
}

/** Clears `to` when it's one the user said to replace, else makes sure it's free. */
async function makeWay(from, to, replacing) {
  if (replacing?.has(to)) await clearWay(to);
  else await vacant(from, to);
}

let _aside = 0;

/**
 * Renames `from` to `name` in its folder, and gives its new path. A change of case alone goes
 * through a name of its own first, as a disk that ignores case sees the new name as taken.
 */
async function renameTo(from, name, replacing = null) {
  const to = joinPath(parentOf(from), name);
  if (from === to) return to;
  await makeWay(from, to, replacing);
  if (from.toLowerCase() === to.toLowerCase()) {
    const step = `${from}.renaming-${Date.now()}-${++_aside}`;
    await fromTo("move", from, step);
    await fromTo("move", step, to);
  } else {
    await fromTo("move", from, to);
  }
  return to;
}

export async function rename(item) {
  const from = fullPath(item);
  const dot = item.type === "folder" ? -1 : item.name.lastIndexOf(".");
  const name = await askName(`Rename "${item.name}"`, {
    value: item.name,
    ok: "Rename",
    selectTo: dot > 0 ? dot : undefined,
  });
  if (!name || name === item.name) return;
  const replacing = await checkFirst([[from, joinPath(parentOf(from), name)]], parentOf(from));
  if (!replacing) return;
  run(() => renameTo(from, name, replacing), `Renamed to "${name}"`);
}

/**
 * Renames each `[item, new name]`, in an order where none takes a name another still has (two
 * swapping names: one steps aside first), as Ferry's `rename_all` does.
 */
export async function renameAll(pairs) {
  const pending = pairs
    .filter(([item, name]) => name !== item.name)
    .map(([item, name]) => ({ now: fullPath(item), name, was: item.name }));
  if (!pending.length) return;
  const n = pending.length;
  // A name another of these has now is freed by the order below; only one held by something else is asked about.
  const ours = new Set(pending.map((p) => p.now.toLowerCase()));
  const outside = pending
    .map((p) => [p.now, joinPath(parentOf(p.now), p.name)])
    .filter(([, to]) => !ours.has(to.toLowerCase()));
  const replacing = await checkFirst(outside, parentOf(pending[0].now));
  if (!replacing) return;
  run(async () => {
    let done = 0;
    while (pending.length) {
      const free = pending.findIndex(
        (p) => !pending.some((o) => o !== p && o.now.toLowerCase() === joinPath(parentOf(p.now), p.name).toLowerCase())
      );
      const i = free < 0 ? 0 : free;
      const p = pending[i];
      showProgress(`Renaming ${done + 1} of ${n}: "${p.was}"`, done / n);
      try {
        if (free < 0) {
          // A ring of names: this one steps aside.
          const aside = `${p.was}.renaming-${Date.now()}-${++_aside}`;
          await renameTo(p.now, aside);
          p.now = joinPath(parentOf(p.now), aside);
          continue;
        }
        await renameTo(p.now, p.name, replacing);
      } catch (e) {
        const note = baseName(p.now) !== p.was ? ` ("${p.was}" is called "${baseName(p.now)}" for now.)` : "";
        throw new Error(`${e.message}${note}`);
      }
      pending.splice(i, 1);
      done++;
    }
    clearSelection();
  }, `Renamed ${n === 1 ? "1 item" : `${n} items`}`);
}

/** Copies or moves `items` into `dest`, or into a folder chosen in the picker. */
export async function transfer(items, move, dest = null) {
  if (!items.length) return;
  const start = state.search.folderPath || parentOf(fullPath(items[0]));
  dest ??= await pickFolder(`${move ? "Move" : "Copy"} ${what(items)} into…`, start);
  if (!dest) return;
  const pairs = items.map((item) => [fullPath(item), joinPath(dest, item.name)]);
  for (const [[from, to], item] of pairs.map((p, i) => [p, items[i]])) {
    const why =
      from === to
        ? `"${item.name}" is already there`
        : `${to}${sepOf(to)}`.startsWith(`${from}${sepOf(from)}`)
          ? `"${item.name}" can't go into itself`
          : null;
    if (why) return showToast(why);
  }
  const replacing = await checkFirst(pairs, dest);
  if (!replacing) return;
  run(async () => {
    for (const [i, item] of items.entries()) {
      const [from, to] = pairs[i];
      await makeWay(from, to, replacing);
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
  if (!state.fsdTrash) return remove(items, `This fsd has no Trash to move ${items.length === 1 ? "it" : "them"} to. `);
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
      if (await askForGood(left.map(([i]) => i), why)) {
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

/** Asks before deleting `items` for good; `why` says why they don't go to the Trash. */
function askForGood(items, why = "") {
  return askYes(`Delete ${what(items)} for good?`, {
    text: `${why}This can't be undone.`,
    ok: "Delete for good",
    danger: true,
  });
}

/** Deletes `items` for good, once the user says so. */
export async function remove(items, why = "") {
  if (!items.length) return;
  if (!(await askForGood(items, why))) return;
  run(async () => {
    for (const item of items) await fsdJson(`/fs/delete?path=${q(fullPath(item))}`, { method: "DELETE" });
    clearSelection();
  }, `Deleted ${what(items)}`);
}

export async function upload(files, inFolder) {
  if (!inFolder || !files?.length) return;
  const list = [...files];
  const replacing = await checkFirst(
    list.map((file) => ["", joinPath(inFolder, file.name)]),
    inFolder
  );
  if (!replacing) return;
  run(async () => {
    for (const [i, file] of list.entries()) {
      const label = `Uploading ${list.length > 1 ? `${i + 1} of ${list.length}: ` : ""}"${file.name}"`;
      await makeWay("", joinPath(inFolder, file.name), replacing);
      showProgress(label, 0);
      await putFile(joinPath(inFolder, file.name), file, label);
    }
  }, `Uploaded ${list.length === 1 ? `"${list[0].name}"` : `${list.length} files`} to ${baseName(inFolder)}`);
}
