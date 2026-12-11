import { persist, load, debug, initSwipe, escHtml, escAttr, id, idEvt, q, qa, elementEvt, addClass, removeClass, toggleClass, idAddClass, idRemoveClass } from "./utils/utils.js";
import { html } from "./utils/html.js";
import { del, clock, folder, magnifier } from "./icon.js";
import { baseName } from "./utils/path.js";
import { ensureDrivesProbed } from "./server/fetch.js";

const MAX_RECENTS = 20;

// ── Persisted data (module-level so addRecentSearch works before initSidebar)
const _recents = load("recentSearches", []); // string[]
const _bookmarks = load("bookmarks", []); // { id, label, query, path }[]
let _sectionsCollapsed = load("sbSections", { places: false, recents: false, bookmarks: false });
let _persistOpenState = load("sidebarPersist", false);

// ── One-time migration: pinned folders used to live in a separate "pins" list —
// fold any leftovers into bookmarks so nothing gets lost.
const _legacyPins = load("pins", null);
if (_legacyPins?.length) {
  for (const p of _legacyPins) {
    if (!_bookmarks.some((b) => b.path === p.path)) {
      _bookmarks.push({ id: p.id, label: p.label, query: "", path: p.path });
    }
  }
  persist("bookmarks", _bookmarks);
  persist("pins", []);
}

// ── DOM refs (assigned in initSidebar)
let _recentsBody = null;
let _bookmarksBody = null;
let _placesBody = null;

// ── Open / close ─────────────────────────────────────────────────────────────

let _open = false;

export function openSidebar() {
  _open = true;
  idAddClass("sidebar", "open");
  idAddClass("sidebar-backdrop", "open");
  addClass(document.body, "sidebar-open");
  if (_persistOpenState) persist("sidebarOpen", true);
}

export function closeSidebar() {
  _open = false;
  idRemoveClass("sidebar", "open");
  idRemoveClass("sidebar-backdrop", "open");
  removeClass(document.body, "sidebar-open");
  if (_persistOpenState) persist("sidebarOpen", false);
}

export function toggleSidebar() {
  _open ? closeSidebar() : openSidebar();
}

// ── Shared render helpers ─────────────────────────────────────────────────────

function _renderSbList(container, items, emptyHtml, toHtml) {
  if (!container) return;
  container.innerHTML = items.length
    ? items.map(toHtml).join("")
    : `<div class="sb-empty">${emptyHtml}</div>`;
}

// ── Recent searches ───────────────────────────────────────────────────────────

export function addRecentSearch(query) {
  if (!query?.trim()) return;
  const q = query.trim();
  const i = _recents.indexOf(q);
  if (i !== -1) _recents.splice(i, 1);
  _recents.unshift(q);
  if (_recents.length > MAX_RECENTS) _recents.length = MAX_RECENTS;
  persist("recentSearches", _recents);
  _renderRecents();
}

function _renderRecents() {
  _renderSbList(
    _recentsBody,
    _recents,
    "No recent searches yet.",
    (q, i) =>
      html`<div class="sb-item" data-query="${escAttr(q)}">
        ${clock}
        <span class="sb-item-label" title="${escAttr(q)}">${escHtml(q)}</span>
        <button class="sb-item-del" data-recents-idx="${i}" title="Remove">${del}</button>
      </div>`
  );
}

// ── Bookmarks ─────────────────────────────────────────────────────────────────

export function addBookmark({ label, query = "", path = "" }) {
  if (!label && !query && !path) return;
  if (path && _bookmarks.some((b) => b.path === path)) return; // no duplicate folder bookmarks
  const id = Date.now().toString(36) + Math.random().toString(36).slice(2, 5);
  _bookmarks.unshift({ id, label: label || query || path, query, path });
  persist("bookmarks", _bookmarks);
  _renderBookmarks();
}

function _removeBookmark(id) {
  const i = _bookmarks.findIndex((b) => b.id === id);
  if (i !== -1) _bookmarks.splice(i, 1);
  persist("bookmarks", _bookmarks);
  _renderBookmarks();
}

function _renderBookmarks() {
  _renderSbList(
    _bookmarksBody,
    _bookmarks,
    "No bookmarks yet.<br>Click ★ to save a search, or right-click a folder to bookmark it.",
    (b) =>
      html`<div class="sb-item" data-query="${escAttr(b.query)}" data-path="${escAttr(b.path)}">
        ${b.path ? folder : magnifier}
        <span class="sb-item-label" title="${escAttr(b.label)}">${escHtml(b.label)}</span>
        <button class="sb-item-del" data-bookmark-id="${escAttr(b.id)}" title="Remove">
          ${del}
        </button>
      </div>`
  );
}

// ── Places: the drives, or fsd's watch paths and the root, as the welcome view offers them ──

/** Lists the server's places again, as after the server changed. */
export function renderPlaces() {
  if (!_placesBody) return;
  ensureDrivesProbed().then((drives) =>
    _renderSbList(_placesBody, drives || [], "No places found.", (d) =>
      html`<div class="sb-item" data-path="${escAttr(d.name)}">
        ${folder}
        <span class="sb-item-label" title="${escAttr(d.name)}">${escHtml(baseName(d.name) || d.name)}</span>
      </div>`
    )
  );
}

// ── Accordion ─────────────────────────────────────────────────────────────────

function _toggleSection(key) {
  _sectionsCollapsed[key] = !_sectionsCollapsed[key];
  persist("sbSections", _sectionsCollapsed);
  _applySectionState(key);
}

function _applySectionState(key) {
  const body = id(`sb-${key}-body`);
  const hdr = q(`.sidebar-section-hdr[data-section="${key}"]`);
  toggleClass(body, "collapsed", !!_sectionsCollapsed[key]);
  toggleClass(hdr, "collapsed", !!_sectionsCollapsed[key]);
}

// ── Active state ──────────────────────────────────────────────────────────────

export function updateSidebarActive(query, folderPath) {
  qa(".sb-item", _recentsBody).forEach((el) => {
    toggleClass(el, "active", !folderPath && !!query && el.dataset.query === query);
  });
  qa(".sb-item", _placesBody).forEach((el) => {
    toggleClass(el, "active", folderPath === el.dataset.path);
  });
  qa(".sb-item", _bookmarksBody).forEach((el) => {
    const matches = el.dataset.path
      ? folderPath === el.dataset.path
      : !folderPath && !!query && el.dataset.query === query;
    toggleClass(el, "active", matches);
  });
}

// ── Init ──────────────────────────────────────────────────────────────────────

export function initSidebar({ doSearch, openFolderInApp, searchInput, searchClear, state }) {
  _recentsBody = id("sb-recents-body");
  _bookmarksBody = id("sb-bookmarks-body");
  _placesBody = id("sb-places-body");

  _renderRecents();
  _renderBookmarks();
  renderPlaces();
  ["places", "recents", "bookmarks"].forEach((k) => _applySectionState(k));

  // ── Keep-open persistence
  const persistToggle = id("sidebar-persist-toggle");
  if (persistToggle) persistToggle.checked = _persistOpenState;
  // Open, as Ferry's is, where there's room beside the files; over them on a phone, only asked.
  const wide = globalThis.matchMedia?.("(min-width: 769px)").matches ?? true;
  if (_persistOpenState ? load("sidebarOpen", wide) : wide) openSidebar();
  idEvt("sidebar-persist-toggle", "change", (e) => {
    _persistOpenState = e.target.checked;
    persist("sidebarPersist", _persistOpenState);
    if (_persistOpenState) persist("sidebarOpen", _open);
  });

  // ── Touch swipe: right from left edge opens sidebar, left on sidebar closes it
  initSwipe(document.body, { onRight: openSidebar }, { edgeStart: 60 });
  const sidebarEl = id("sidebar");
  if (sidebarEl) initSwipe(sidebarEl, { onLeft: closeSidebar });

  // ── Toggle button
  idEvt("sidebar-toggle", "click", toggleSidebar);
  idEvt("sidebar-backdrop", "click", () => {
    if (!_persistOpenState) closeSidebar();
  });

  // ── Accordion headers
  qa(".sidebar-section-hdr").forEach((hdr) => {
    elementEvt(hdr, "click", () => _toggleSection(hdr.dataset.section));
  });

  // ── Recent item clicks
  elementEvt(_recentsBody, "click", (e) => {
    const del = e.target.closest("[data-recents-idx]");
    if (del) {
      _recents.splice(Number(del.dataset.recentsIdx), 1);
      persist("recentSearches", _recents);
      _renderRecents();
      return;
    }
    const item = e.target.closest(".sb-item[data-query]");
    if (item?.dataset.query) {
      state.search.query = item.dataset.query;
      state.search.folderPath = null;
      searchInput.value = item.dataset.query;
      addClass(searchClear, "visible");
      doSearch();
    }
  });

  elementEvt(_placesBody, "click", (e) => {
    const item = e.target.closest(".sb-item[data-path]");
    if (item) openFolderInApp(item.dataset.path);
  });

  // ── Bookmark item clicks
  elementEvt(_bookmarksBody, "click", (e) => {
    const del = e.target.closest("[data-bookmark-id]");
    if (del) {
      _removeBookmark(del.dataset.bookmarkId);
      return;
    }
    const item = e.target.closest(".sb-item");
    if (!item) return;
    if (item.dataset.path) {
      openFolderInApp(item.dataset.path);
    } else if (item.dataset.query) {
      state.search.query = item.dataset.query;
      state.search.folderPath = null;
      searchInput.value = item.dataset.query;
      addClass(searchClear, "visible");
      doSearch();
    }
  });

  // ── Bookmark-current-search button (★ in header)
  idEvt("bookmark-btn", "click", () => {
    const query = state.search.query.trim();
    const path = state.search.folderPath || "";
    debug("[bookmark] adding bookmark", { query, path });
    if (!query && !path) return;

    const label = path ? baseName(path) || path : query;

    addBookmark({ label, query: path ? "" : query, path });

    // Brief active flash on the button
    const btn = id("bookmark-btn");
    addClass(btn, "bookmarked");
    setTimeout(() => removeClass(btn, "bookmarked"), 800);
  });
}
