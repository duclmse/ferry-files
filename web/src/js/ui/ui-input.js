// The header's search box: shared chrome, always editing whichever pane is active.
import { persist, debug, id, q, elementEvt, addClass, removeClass, toggleClass } from "../utils/utils.js";
import { persistSearch, activePane } from "../state.js";
import { doSearch, parseUrlParams, updateUrl } from "../search.js";
import { parseSearchBox, parseBool } from "./ui-search.js";
import { initFilterUI, updateModButtons } from "./ui-filter.js";
import { VIEWS } from "./ui-view.js";
import { createEmptyCol } from "../view/finder.js";
import { serverPath, typedPath } from "../utils/path.js";

const searchInput = id("search-input");
const searchClear = id("search-clear");

/** The search box's value and controls reflect the pane that's now active. */
export function syncSearchBox() {
  const pane = activePane();
  searchInput.value = pane.search.folderPath
    ? `path:${typedPath(pane.search.folderPath)}`
    : pane.search.query;
  toggleClass(searchClear, "visible", !!searchInput.value);
  pane.controller.view.updateSortMenu();
  initFilterUI();
  pane.controller.view.setViewButtons(pane.view);
  updateModButtons();
}

// ─── Apply URL params to app state + update UI
export function readUrlParams() {
  const pane = activePane();
  const p = parseUrlParams();
  const searchQuery = [];
  if (p.q !== null) {
    pane.search.query = p.q;
    searchQuery.push(pane.search.query);
    toggleClass(searchClear, "visible", !!pane.search.query);
  }
  const search = {};
  if (p.sort) search.sort = p.sort;
  if (p.asc !== null) search.asc = p.asc;
  if (p.filter) search.filter = p.filter;
  if (p.size) search.size = p.size;
  if (p.date) search.date = p.date;
  if (p.view) pane.view = p.view;
  if (p.path) {
    search.folderPath = p.path;
    searchQuery.push(`path:${typedPath(p.path)}`);
    addClass(searchClear, "visible");
  }
  if (p.regex) search.regex = p.regex;
  if (p.case) search.caseSensitive = p.case;
  if (p.ww) search.wholeWord = p.ww;

  Object.assign(pane.search, search);
  searchInput.value = searchQuery.join(" ");

  pane.controller.view.updateSortMenu();
  initFilterUI();
  pane.controller.view.setViewButtons(pane.view);
  updateModButtons();
  return p.path;
}

// ─── Navigate to a folder path in the current view
export async function openFolderInApp(folderPath) {
  if (!folderPath) return;
  const pane = activePane();
  pane.search.query = "";
  pane.search.folderPath = folderPath;
  searchInput.value = `path:${typedPath(folderPath)}`;
  addClass(searchClear, "visible");
  updateUrl({ path: folderPath });

  if (pane.view === "col") {
    const { finder, preview } = pane.controller;
    if (!pane.finder.cols.length) pane.finder.cols = [createEmptyCol()];
    preview.clearPreview();
    finder.renderColView();
    await finder.navigateColToPath(folderPath);
  } else {
    doSearch(0);
  }
}

function applyParsedSearch(parsed) {
  const pane = activePane();
  if (parsed.sort && parsed.sort !== pane.search.sort) {
    pane.search.sort = parsed.sort;
    pane.controller.view.updateSortMenu();
  }
  if (parsed.view && VIEWS.includes(parsed.view) && parsed.view !== pane.view) {
    pane.controller.preview.clearPreview();
    pane.view = parsed.view;
    persist("view", pane.view);
    pane.controller.view.setViewButtons(parsed.view);
  }
  if (parsed.type && parsed.type !== pane.search.filter) {
    pane.search.filter = parsed.type;
    initFilterUI();
  }
  const regex = parseBool(parsed.re);
  if (regex !== null && regex !== pane.search.regex) {
    pane.search.regex = regex;
    updateModButtons();
  }
  const cs = parseBool(parsed.cs);
  if (cs !== null && cs !== pane.search.caseSensitive) {
    pane.search.caseSensitive = cs;
    updateModButtons();
  }
  const ww = parseBool(parsed.ww);
  if (ww !== null && ww !== pane.search.wholeWord) {
    pane.search.wholeWord = ww;
    updateModButtons();
  }

  persistSearch(pane);

  const path = parsed.path ? serverPath(parsed.path) : null;
  const query = parsed.query.trim();

  if (path && !query) {
    openFolderInApp(path);
    return;
  }

  pane.search.query = query;
  pane.search.folderPath = path;
  updateUrl(path ? { path } : undefined);
  doSearch(0);
}

// ─── Search input events
elementEvt(searchInput, "input", () => {
  const pane = activePane();
  const raw = searchInput.value;
  toggleClass(searchClear, "visible", !!raw);
  clearTimeout(pane.debounceTimer);
  pane.debounceTimer = setTimeout(() => {
    if (!raw.trim()) {
      pane.search.query = "";
      pane.search.folderPath = null;
      updateUrl();
      doSearch(0);
      return;
    }
    applyParsedSearch(parseSearchBox(raw));
  }, 400);
});

elementEvt(searchInput, "keydown", (e) => {
  const pane = activePane();
  if (e.key === "Escape") {
    clearTimeout(pane.debounceTimer);
    searchInput.value = "";
    pane.search.query = "";
    pane.search.folderPath = null;
    removeClass(searchClear, "visible");
    updateUrl();
    doSearch(0);
    return;
  }
  if (e.key === "Enter") {
    clearTimeout(pane.debounceTimer);
    const raw = searchInput.value;
    if (!raw.trim()) {
      pane.search.query = "";
      pane.search.folderPath = null;
      updateUrl();
      doSearch(0);
      return;
    }
    applyParsedSearch(parseSearchBox(raw));
    return;
  }
  if (e.key === "ArrowDown") {
    e.preventDefault();
    const first = q("tr[data-name], .thumb-card, .item", pane.rootEl);
    if (first) first.focus();
  }
});

elementEvt(searchClear, "click", () => {
  debug("[ui] search clear click");
  const pane = activePane();
  searchInput.value = "";
  pane.search.query = "";
  pane.search.folderPath = null;
  removeClass(searchClear, "visible");
  pane.controller.preview.clearPreview();
  updateUrl();
  doSearch(0);
  searchInput.focus();
});

// ─── Home — back to the drives / welcome screen (header logo, breadcrumb ⌂)
export function goHome() {
  debug("[ui] go home");
  const pane = activePane();
  searchInput.value = "";
  pane.search.query = "";
  pane.search.folderPath = null;
  removeClass(searchClear, "visible");
  pane.controller.preview.clearPreview();
  updateUrl();
  doSearch(0);
}

elementEvt(id("home-btn"), "click", (e) => {
  e.preventDefault();
  goHome();
});
