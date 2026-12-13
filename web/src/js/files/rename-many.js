// Rename many: find and replace (plain or a regular expression), a name with numbers and dates,
// and case, shown before anything is renamed. The new names are Ferry's own
// (`ferry_logic::rename::plan`, through `renamePlan`), so they're the ones the app would give.
import { elementEvt, idEvt, id, escHtml } from "../utils/utils.js";
import { html } from "../utils/html.js";
import { fullPath } from "../utils/path.js";
import { listFolder } from "../server/fetch.js";
import { renamePlan } from "../wasm/logic.js";
import { renameAll } from "./ops.js";

const el = {
  overlay: id("ren-overlay"),
  title: id("ren-title"),
  find: id("ren-find"),
  replace: id("ren-replace"),
  pattern: id("ren-pattern"),
  matchCase: id("ren-case"),
  wholeWord: id("ren-word"),
  keepCase: id("ren-keep"),
  template: id("ren-template"),
  start: id("ren-start"),
  recase: id("ren-recase"),
  list: id("ren-list"),
  note: id("ren-note"),
  ok: id("ren-ok"),
};

// What the dialog is renaming: the items, each with its folder's key and time, and what else
// each folder holds.
let _items = [];
let _taken = {};
let _rows = null;

// A folder as rename.rs keys it: with "/" between its parts, as its dirname splits there.
const folderKey = (path) => (path || "/").replace(/\\/g, "/");

export const renameManyOpen = () => !!el.overlay?.classList.contains("open");

/** Opens Rename many for `items` (two or more, though one works). */
export async function renameMany(items) {
  if (!el.overlay || !items.length) return;
  el.title.textContent = `Rename ${items.length === 1 ? `"${items[0].name}"` : `${items.length} items`}`;
  _items = items.map((i) => ({ item: i, folder: folderKey(i.path), name: i.name, dir: i.type === "folder", mtime: 0 }));
  _taken = {};
  _rows = null;
  el.list.innerHTML = html`<div class="pick-note">Looking in the folders…</div>`;
  el.note.textContent = "";
  el.ok.disabled = true;
  el.overlay.classList.add("open");
  setTimeout(() => el.find.focus(), 0);

  // What else each folder holds (a new name mustn't take it), and each item's time for {date}.
  const mine = new Set(items.map((i) => fullPath(i).toLowerCase()));
  try {
    for (const path of new Set(items.map((i) => i.path))) {
      const listing = await listFolder(path);
      const key = folderKey(path);
      _taken[key] = listing.filter((e) => !mine.has(fullPath(e).toLowerCase())).map((e) => e.name);
      for (const e of listing) {
        const it = _items.find((x) => x.folder === key && x.name === e.name);
        if (it) it.mtime = (e.date_modified || 0) / 1e8;
      }
    }
  } catch (e) {
    if (!renameManyOpen()) return;
    el.list.innerHTML = html`<div class="pick-note">${escHtml(e.message)}</div>`;
    return;
  }
  if (renameManyOpen()) update();
}

function rule() {
  return {
    swaps: [
      {
        find: el.find.value,
        replace: el.replace.value,
        pattern: el.pattern.checked,
        matchCase: el.matchCase.checked,
        wholeWord: el.wholeWord.checked,
        keepCase: el.keepCase.checked,
      },
    ],
    template: el.template.value,
    start: Number.parseInt(el.start.value, 10) || 0,
    case: Number(el.recase.value) || 0,
  };
}

function update() {
  if (!_items.length) return;
  try {
    _rows = renamePlan(_items, rule(), _taken);
  } catch (e) {
    _rows = null;
    el.note.textContent = e.message;
    el.note.className = "ren-note bad";
    el.ok.disabled = true;
    return;
  }
  const bad = _rows.filter((r) => r.problem).length;
  const changed = _rows.filter((r, i) => !r.problem && r.new !== _items[i].name).length;
  el.list.innerHTML = _rows
    .map((r, i) => {
      const from = _items[i].name;
      const kind = r.problem ? " bad" : r.new === from ? " same" : "";
      return html`<div class="ren-row${kind}">
        <span title="${escHtml(from)}">${escHtml(from)}</span><span class="ren-arrow">→</span>
        <span class="ren-to" title="${escHtml(r.new)}">${escHtml(r.problem ? `${r.new || "—"}: ${r.problem}` : r.new)}</span>
      </div>`;
    })
    .join("");
  el.note.className = bad ? "ren-note bad" : "ren-note";
  el.note.textContent = bad
    ? `${bad} can't be renamed like this: change the rule`
    : changed
      ? `${changed} of ${_rows.length} will be renamed`
      : "Nothing changes yet";
  el.ok.disabled = !!bad || !changed;
}

function close() {
  el.overlay.classList.remove("open");
  _items = [];
  _rows = null;
}

function go() {
  if (el.ok.disabled || !_rows) return;
  const pairs = _items.map((it, i) => [it.item, _rows[i].new]);
  close();
  renameAll(pairs);
}

if (el.overlay) {
  for (const f of [el.find, el.replace, el.template, el.start]) elementEvt(f, "input", update);
  for (const f of [el.pattern, el.matchCase, el.wholeWord, el.keepCase, el.recase]) elementEvt(f, "change", update);
  elementEvt(el.overlay, "click", (e) => {
    if (e.target === el.overlay) close();
  });
  elementEvt(el.overlay, "keydown", (e) => {
    if (e.key === "Escape") {
      e.stopPropagation();
      close();
    } else if (e.key === "Enter" && e.target.matches("input")) {
      e.preventDefault();
      go();
    }
  });
  idEvt("ren-cancel", "click", close);
  idEvt("ren-ok", "click", go);
}
