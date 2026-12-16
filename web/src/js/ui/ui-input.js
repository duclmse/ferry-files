// The header's search box: shared chrome, always editing whichever pane is active.
import { persist, debug, id, q, elementEvt, addClass, removeClass, toggleClass } from "../utils/utils.js";
import { persistSearch, activePane } from "../state.js";
import { doSearch, parseUrlParams, updateUrl } from "../search.js";
import { readPlace } from "../trail.js";
import { parseSearchBox, parseBool } from "./ui-search.js";
import { initFilterUI, updateModButtons } from "./ui-filter.js";
import { VIEWS } from "./ui-view.js";
import { createEmptyCol } from "../view/finder.js";
import { serverPath, typedPath } from "../utils/path.js";

const searchInput = id("search-input");
const searchClear = id("search-clear");

// What was typed and isn't searched for yet: run by its timer, or before another pane is active.
let _typed = null;
let _typedTimer = null;

function forgetTyped() {
  clearTimeout(_typedTimer);
  _typed = null;
}

/** Searches now for what was just typed, in the pane it was typed for. */
export function flushSearchBox() {
  const run = _typed;
  forgetTyped();
  run?.();
}

/** The search box's value and controls reflect the pane that's now active. */
export function syncSearchBox() {
  const pane = activePane();
  const { query, folderPath } = pane.search;
  searchInput.value = [query, folderPath && `path:${typedPath(folderPath)}`].filter(Boolean).join(" ");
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
  updateUrl();
  syncSearchBox();
  await showPlace(pane);
}

/** Lists or searches what `pane` is at, in its view. */
export async function showPlace(pane) {
  const { query, folderPath } = pane.search;
  if (pane.view !== "col" || query || !folderPath) return pane.controller.search.doSearch(0);
  const { finder, preview } = pane.controller;
  if (!pane.finder.cols.length) pane.finder.cols = [createEmptyCol()];
  preview.clearPreview();
  finder.renderColView();
  await finder.navigateColToPath(folderPath);
}

/** Puts `pane` at `place` (trail.js) and shows it, without a step in any history. */
export function goToPlace(pane, place) {
  const { search, view } = readPlace(place);
  Object.assign(pane.search, search);
  if (VIEWS.includes(view) && pane.view !== view) {
    pane.controller.preview.clearPreview();
    pane.view = view;
  }
  pane.controller.view.setViewButtons(pane.view);
  pane.controller.address.syncNav();
  if (pane === activePane()) syncSearchBox();
  return showPlace(pane);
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
  updateUrl();
  doSearch(0);
}

// ─── Search input events
elementEvt(searchInput, "input", () => {
  const pane = activePane();
  const raw = searchInput.value;
  toggleClass(searchClear, "visible", !!raw);
  forgetTyped();
  _typed = () => {
    if (!raw.trim()) {
      pane.search.query = "";
      pane.search.folderPath = null;
      updateUrl();
      doSearch(0);
      return;
    }
    applyParsedSearch(parseSearchBox(raw));
  };
  _typedTimer = setTimeout(flushSearchBox, 400);
});

elementEvt(searchInput, "keydown", (e) => {
  const pane = activePane();
  if (e.key === "Escape") {
    forgetTyped();
    searchInput.value = "";
    pane.search.query = "";
    pane.search.folderPath = null;
    removeClass(searchClear, "visible");
    updateUrl();
    doSearch(0);
    return;
  }
  if (e.key === "Enter") {
    forgetTyped();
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
  forgetTyped();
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
  forgetTyped();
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
