import { persist, debug, id, q, elementEvt, addClass, removeClass, toggleClass } from "../utils/utils.js";
import { state, persistSearch } from "../state.js";
import { doSearch, parseUrlParams, updateUrl } from "../search.js";
import { parseSearchBox, parseBool } from "./ui-search.js";
import { clearPreview } from "../preview/preview.js";
import { renderColView, navigateColToPath, createEmptyCol } from "../view/finder.js";
import { updateSortMenu, setViewButtons, VIEWS } from "./ui-view.js";
import { initFilterUI, updateModButtons } from "./ui-filter.js";
import { serverPath, typedPath } from "../utils/path.js";

const searchInput = id("search-input");
const searchClear = id("search-clear");
const mainEl = id("main");

// ─── Apply URL params to app state + update UI
export function readUrlParams() {
  const p = parseUrlParams();
  const searchQuery = [];
  if (p.q !== null) {
    state.search.query = p.q;
    searchQuery.push(state.search.query);
    toggleClass(searchClear, "visible", !!state.search.query);
  }
  const search = {};
  if (p.sort) search.sort = p.sort;
  if (p.asc !== null) search.asc = p.asc;
  if (p.filter) search.filter = p.filter;
  if (p.size) search.size = p.size;
  if (p.date) search.date = p.date;
  if (p.view) state.view = p.view;
  if (p.path) {
    search.folderPath = p.path;
    searchQuery.push(`path:${typedPath(p.path)}`);
    addClass(searchClear, "visible");
  }
  if (p.regex) search.regex = p.regex;
  if (p.case) search.caseSensitive = p.case;
  if (p.ww) search.wholeWord = p.ww;

  Object.assign(state.search, search);
  searchInput.value = searchQuery.join(" ");

  updateSortMenu();
  initFilterUI();
  setViewButtons(state.view);
  updateModButtons();
  return p.path;
}

// ─── Navigate to a folder path in the current view
export async function openFolderInApp(folderPath) {
  if (!folderPath) return;
  state.search.query = "";
  state.search.folderPath = folderPath;
  searchInput.value = `path:${typedPath(folderPath)}`;
  addClass(searchClear, "visible");
  updateUrl({ path: folderPath });

  if (state.view === "col") {
    if (!state.finder.cols.length) state.finder.cols = [createEmptyCol()];
    clearPreview();
    renderColView();
    await navigateColToPath(folderPath);
  } else {
    doSearch(0);
  }
}

function applyParsedSearch(parsed) {
  if (parsed.sort && parsed.sort !== state.search.sort) {
    state.search.sort = parsed.sort;
    updateSortMenu();
  }
  if (parsed.view && VIEWS.includes(parsed.view) && parsed.view !== state.view) {
    clearPreview();
    state.view = parsed.view;
    persist("view", state.view);
    setViewButtons(parsed.view);
  }
  if (parsed.type && parsed.type !== state.search.filter) {
    state.search.filter = parsed.type;
    initFilterUI();
  }
  const regex = parseBool(parsed.re);
  if (regex !== null && regex !== state.search.regex) {
    state.search.regex = regex;
    updateModButtons();
  }
  const cs = parseBool(parsed.cs);
  if (cs !== null && cs !== state.search.caseSensitive) {
    state.search.caseSensitive = cs;
    updateModButtons();
  }
  const ww = parseBool(parsed.ww);
  if (ww !== null && ww !== state.search.wholeWord) {
    state.search.wholeWord = ww;
    updateModButtons();
  }

  persistSearch();

  const path = parsed.path ? serverPath(parsed.path) : null;
  const query = parsed.query.trim();

  if (path && !query) {
    openFolderInApp(path);
    return;
  }

  state.search.query = query;
  state.search.folderPath = path;
  updateUrl(path ? { path } : undefined);
  doSearch(0);
}

// ─── Search input events
elementEvt(searchInput, "input", () => {
  const raw = searchInput.value;
  toggleClass(searchClear, "visible", !!raw);
  clearTimeout(state.debounceTimer);
  state.debounceTimer = setTimeout(() => {
    if (!raw.trim()) {
      state.search.query = "";
      state.search.folderPath = null;
      updateUrl();
      doSearch(0);
      return;
    }
    applyParsedSearch(parseSearchBox(raw));
  }, 400);
});

elementEvt(searchInput, "keydown", (e) => {
  if (e.key === "Escape") {
    clearTimeout(state.debounceTimer);
    searchInput.value = "";
    state.search.query = "";
    state.search.folderPath = null;
    removeClass(searchClear, "visible");
    updateUrl();
    doSearch(0);
    return;
  }
  if (e.key === "Enter") {
    clearTimeout(state.debounceTimer);
    const raw = searchInput.value;
    if (!raw.trim()) {
      state.search.query = "";
      state.search.folderPath = null;
      updateUrl();
      doSearch(0);
      return;
    }
    applyParsedSearch(parseSearchBox(raw));
    return;
  }
  if (e.key === "ArrowDown") {
    e.preventDefault();
    const first = q("tr[data-name], .thumb-card, .item", mainEl);
    if (first) first.focus();
  }
});

elementEvt(searchClear, "click", () => {
  debug("[ui] search clear click");
  searchInput.value = "";
  state.search.query = "";
  state.search.folderPath = null;
  removeClass(searchClear, "visible");
  clearPreview();
  updateUrl();
  doSearch(0);
  searchInput.focus();
});

// ─── Home — back to the drives / welcome screen (header logo, breadcrumb ⌂)
export function goHome() {
  debug("[ui] go home");
  searchInput.value = "";
  state.search.query = "";
  state.search.folderPath = null;
  removeClass(searchClear, "visible");
  clearPreview();
  updateUrl();
  doSearch(0);
}

elementEvt(id("home-btn"), "click", (e) => {
  e.preventDefault();
  goHome();
});
