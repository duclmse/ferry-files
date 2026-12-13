import { escHtml, PAGE_SIZE, debug, id } from "./utils/utils.js";
import { state } from "./state.js";
import { fetchResults, ensureDrivesProbed, forgetListings } from "./server/fetch.js";
import { narrowed } from "./server/query.js";
import { renderList, renderThumbs, renderStacks, renderPagination, renderAddress, renderFolderAddress } from "./view/index.js";
import { renderColView, createEmptyCol, refreshCols } from "./view/finder.js";
import { clearPreview } from "./preview/preview.js";
import { destroyZipViewer } from "./archive/zip-viewer.js";
import { destroyTarViewer } from "./archive/tar-viewer.js";
import { html } from "./utils/html.js";
import { magnifier, errorSvg } from "./icon.js";
import { addRecentSearch, updateSidebarActive } from "./sidebar.js";

const mainContent = id("main-content");
const resultCount = id("result-count");

// ── URL helpers (merged from url.js) ─────────────────────────────────────────

export function parseUrlParams() {
  const p = new URLSearchParams(globalThis.location.search);
  return {
    q: p.get("query"),
    sort: p.get("by"),
    asc: p.has("asc") ? p.get("asc") !== "0" : null,
    filter: p.get("type"),
    size: p.get("size"),
    date: p.get("dm"),
    view: p.get("view"),
    path: p.get("path"),
    regex: p.has("re") ? p.get("re") === "1" : null,
    case: p.has("cs") ? p.get("cs") === "1" : null,
    ww: p.has("ww") ? p.get("ww") === "1" : null,
  };
}

export function updateUrl({ path = null } = {}) {
  const p = new URLSearchParams();
  let { sort, asc, filter, size, date, regex, caseSensitive, wholeWord, query } = state.search;
  if (query) p.set("query", query);
  if (path) p.set("path", path);
  if (sort !== "name") p.set("by", sort);
  if (!asc) p.set("asc", "0");
  if (filter !== "all") p.set("type", filter);
  if (size !== "any") p.set("size", size);
  if (date !== "any") p.set("dm", date);
  if (state.view !== "list") p.set("view", state.view);
  if (regex) p.set("re", "1");
  if (caseSensitive) p.set("cs", "1");
  if (wholeWord) p.set("ww", "1");
  const search = p.toString();
  globalThis.history.pushState(
    { path, query },
    "",
    search ? "?" + search : globalThis.location.pathname
  );
}

// ── Drives (default-view fallback — see fetch.js's probeDrives for the caveats) ──

function _drivesHtml() {
  if (!state.drives?.length) return "";
  return html`<div class="welcome-drives">
    ${state.drives
      .map((d) => html`<button class="welcome-drive" data-path="${escHtml(d.name)}">💽<span>${escHtml(d.name)}</span></button>`)
      .join("")}
  </div>`;
}

// Drives are probed lazily and cached on state.drives (see fetch.js). If this is the
// first time an empty view is shown, kick off the probe and re-render once it resolves —
// but only if the user hasn't since typed a query or navigated away.
function _refreshEmptyStateWhenDrivesReady() {
  if (state.drives !== null) return;
  ensureDrivesProbed().then(() => {
    if (!state.search.query.trim() && !state.search.folderPath) doSearch();
  });
}

// ── Search ────────────────────────────────────────────────────────────────────

// Counts the searches started: an answer to one that a newer one has replaced is dropped, so a
// slow answer for "photo" isn't shown once "photos" has been typed.
let _asked = 0;
// The page shown, for `refreshShown`.
let _offset = 0;

/**
 * Shows what's shown again as it now is, after a change to the files: the page of results or the
 * folder (with `changed(folder)`, a folder only if it holds), keeping the preview, the place scrolled to and the item focused; in columns, each
 * folder's column.
 */
export function refreshShown(changed = null) {
  if (state.view === "col") return refreshCols(changed ?? (() => true));
  const { folderPath, query } = state.search;
  if (changed) {
    // A change somewhere: a folder shown again when it's in it. Search results aren't, as a
    // change anywhere could change them and they'd jump about while read.
    if (!folderPath || query.trim() || !changed(folderPath)) return;
  }
  forgetListings();
  return doSearch(_offset, { quiet: true });
}

/**
 * Searches, or lists the folder, and shows it. `quiet` shows it again in place: no "Searching…"
 * meanwhile, and the preview, scroll and focus stay.
 */
export async function doSearch(offset = 0, { quiet = false } = {}) {
  const asked = ++_asked;
  _offset = offset;
  destroyZipViewer();
  destroyTarViewer();

  if (!state.serverUrl) {
    mainContent.innerHTML = html`<div class="state-box">
      ${errorSvg}
      <strong>Server not configured</strong>
      <p>Open Settings and enter fsd's address.</p>
    </div>`;
    resultCount.textContent = "Server not configured";
    return;
  }

  const query = state.search.query.trim();
  const folderPath = state.search.folderPath || null;

  debug("[search] doSearch", { query, folderPath, offset, view: state.view });

  // A kind, size or date chosen is a search by itself, with nothing typed.
  const narrow = narrowed(state.search);

  if (!query && !folderPath && !narrow && state.view === "col") {
    debug("[search] empty col view — showing browse state");
    const emptyCol = createEmptyCol();
    if (state.drives?.length) emptyCol.items = state.drives;
    state.finder.cols = [emptyCol];
    state.finder._lastQuery = "";
    clearPreview();
    resultCount.textContent = state.drives?.length
      ? "Type to search, or click a drive to browse"
      : "Type to search, or navigate by clicking folders";
    renderColView();
    _refreshEmptyStateWhenDrivesReady();
    return;
  }

  if (!query && !folderPath && !narrow) {
    debug("[search] empty query — showing welcome state");
    updateSidebarActive(null, null);
    renderAddress("");
    mainContent.innerHTML = html`<div class="state-box" id="welcome-state">
      ${magnifier}
      <strong>Search your files</strong>
      <p>
        Search everything fsd has indexed, or open one of these folders.
      </p>
      ${_drivesHtml()}
    </div>`;
    resultCount.textContent = "Enter a search query to begin";
    _refreshEmptyStateWhenDrivesReady();
    return;
  }

  state.results.loading = true;
  if (!quiet) {
    mainContent.innerHTML = html`<div class="state-box">
      <div class="spinner"></div>
      <p>${folderPath && !query ? "Loading folder…" : "Searching…"}</p>
    </div>`;
    const paginationSlot = id("pagination-slot");
    if (paginationSlot) paginationSlot.innerHTML = "";
    resultCount.textContent = folderPath && !query ? "Loading…" : "Searching…";
  }

  const data = await fetchResults(query, offset, folderPath);
  if (asked !== _asked) return;

  if (data.error) {
    console.error("[search] fetch error", data.error);
    mainContent.innerHTML = html`<div class="state-box">
      ${errorSvg}
      <strong>Could not connect</strong>
      <p>
        ${escHtml(data.error)}<br />
        <br />fsd is at <code>${escHtml(state.serverUrl)}</code>: check that it's running, or change the
        address in Settings.
      </p>
    </div>`;
    resultCount.textContent = "Connection error";
    state.results.loading = false;
    return;
  }

  const total = data.totalResults;
  const filtered = data.results;
  debug("[search] fetched results", { total, count: filtered.length, data });
  state.results.items = filtered;
  state.results.total = total;

  debug("[search] results", { total, count: filtered.length, filter: state.search.filter });

  updateSidebarActive(query || null, folderPath || null);

  if (!filtered.length) {
    debug("[search] no results");
    mainContent.innerHTML = html`<div class="state-box">
      ${magnifier}
      <strong>${folderPath ? "Folder is empty" : "No results"}</strong>
      <p>
        ${folderPath
          ? escHtml(folderPath)
          : `Nothing matched <strong>"${escHtml(query)}"</strong>. Try a different search.`}
      </p>
    </div>`;
    resultCount.innerHTML = `<strong>0</strong> items`;
    state.results.loading = false;
    return;
  }

  // Column view — update first column with search results
  if (state.view === "col") {
    const queryChanged = state.finder._lastQuery !== query;
    debug("[search] col view render", { queryChanged, colCount: state.finder.cols.length });
    state.finder._lastQuery = query;
    const firstCol = {
      path: null,
      label: query,
      items: filtered,
      total,
      loading: false,
      loadingMore: false,
      error: null,
      // Preserve selection when only results refresh (e.g. filter change), reset on new query
      selectedName: queryChanged ? null : (state.finder.cols[0]?.selectedName ?? null),
    };
    if (queryChanged || state.finder.cols.length === 0) {
      state.finder.cols = [firstCol];
      clearPreview();
    } else {
      state.finder.cols[0] = firstCol;
    }
    const shown = Math.min(filtered.length, PAGE_SIZE);
    resultCount.innerHTML = `Showing <strong>${shown}</strong> of <strong>${total.toLocaleString()}</strong> results`;
    const slot = id("pagination-slot");
    if (slot) slot.innerHTML = "";
    renderColView();
    return;
  }

  if (folderPath) {
    renderFolderAddress(folderPath);
  } else {
    renderAddress(query);
    if (offset === 0 && !quiet) addRecentSearch(query);
  }

  // Clear preview when showing new search results (for non-column views)
  if (state.view !== "col" && offset === 0 && !quiet) {
    clearPreview();
  }
  // Where it was scrolled to, and the item focused, to find again once drawn.
  const scroller = mainContent.parentElement;
  const keep = quiet && { top: mainContent.scrollTop, outer: scroller?.scrollTop ?? 0, focused: document.activeElement?.closest?.("#main-content [data-name]")?.dataset };

  debug("[search] rendering view", { view: state.view, items: filtered.length, offset });
  const content = renderView(state.view, filtered, query);

  const shown = Math.min(filtered.length, PAGE_SIZE);
  const label = folderPath ? "items" : "results";
  resultCount.innerHTML = `<span class="rc-full">Showing <strong>${offset + 1}-${offset + shown} / ${total.toLocaleString()}</strong> ${label}</span><span class="rc-compact">${offset + 1}-${offset + shown}/${total.toLocaleString()}</span>`;
  mainContent.innerHTML = content;
  renderPagination(total, offset);
  if (keep) {
    mainContent.scrollTop = keep.top;
    if (scroller) scroller.scrollTop = keep.outer;
    const f = keep.focused;
    if (f)
      mainContent.querySelector(`[data-name="${CSS.escape(f.name)}"][data-path="${CSS.escape(f.path ?? "")}"]`)?.focus({ preventScroll: true });
  }

  state.results.loading = false;
}

function renderView(view, filtered, query) {
  switch (view) {
    case "list":
      return renderList(filtered, query);
    case "stack":
      return renderStacks(filtered, query);
    default:
      return renderThumbs(filtered, query);
  }
}

export function scheduleSearch() {
  clearTimeout(state.debounceTimer);
  state.debounceTimer = setTimeout(() => {
    updateUrl();
    doSearch();
  }, 500);
}
