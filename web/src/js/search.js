import { escHtml, PAGE_SIZE, debug, q, persist } from "./utils/utils.js";
import { state, activePane, shownPanes } from "./state.js";
import { placeOf } from "./trail.js";
import { fetchResults, ensureDrivesProbed, forgetListings } from "./server/fetch.js";
import { narrowed } from "./server/query.js";
import { renderList, renderThumbs, renderStacks, renderPagination } from "./view/index.js";
import { createEmptyCol } from "./view/finder.js";
import { html } from "./utils/html.js";
import { magnifier, errorSvg } from "./icon.js";
import { addRecentSearch, updateSidebarActive } from "./sidebar.js";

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

let _entry = 0;
/** The number of the history entry the page was last at. */
export const entryShown = () => _entry;

/** Writes where the panes are into the browser's history: the URL is the active pane's place, and
 *  the entry holds both panes', for Back and a reload. `push` makes an entry of its own. */
export function noteHistory(push = false) {
  const panes = Object.fromEntries(shownPanes().map((p) => [p.id, p.trail.now]));
  const place = activePane().trail.now;
  if (place === undefined) return;
  // `n`: how many entries of the page's are before it, for `goToEntry` to tell Back from Forward.
  _entry = (globalThis.history.state?.n ?? 0) + (push ? 1 : 0);
  const entry = { panes, active: state.activePaneId, n: _entry };
  const url = place ? "?" + place : globalThis.location.pathname;
  if (push) globalThis.history.pushState(entry, "", url);
  else globalThis.history.replaceState(entry, "", url);
  // For the next time the right pane is opened, in another tab or after this one is closed.
  if (panes.b !== undefined) persist("placeB", panes.b);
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

function renderView(pane, view, filtered, query) {
  switch (view) {
    case "list":
      return renderList(pane, filtered, query);
    case "stack":
      return renderStacks(pane, filtered, query);
    default:
      return renderThumbs(pane, filtered, query);
  }
}

/** One pane's search: fetching results (or a folder listing), and showing them. */
export function createSearchController(pane) {
  const mainContent = () => q(".main-content", pane.rootEl);
  const resultCount = () => q(".result-count", pane.rootEl);

  // Counts the searches started: an answer to one that a newer one has replaced is dropped, so a
  // slow answer for "photo" isn't shown once "photos" has been typed.
  let _asked = 0;
  // The page shown, for `refreshShown`.
  let _offset = 0;

  /** The pane went somewhere: a step in its trail, and in the browser's history. */
  function updateUrl() {
    const moved = pane.trail.go(placeOf(pane));
    noteHistory(moved);
    pane.controller.address.syncNav();
  }

  // Drives are probed lazily and cached on state.drives (see fetch.js). If this is the
  // first time an empty view is shown, kick off the probe and re-render once it resolves —
  // but only if this pane hasn't since gotten a query or navigated away.
  function _refreshEmptyStateWhenDrivesReady() {
    if (state.drives !== null) return;
    ensureDrivesProbed().then(() => {
      if (!pane.search.query.trim() && !pane.search.folderPath) doSearch();
    });
  }

  /**
   * Shows what's shown again as it now is, after a change to the files: the page of results or the
   * folder (with `changed(folder)`, a folder only if it holds), keeping the preview, the place
   * scrolled to and the item focused; in columns, each folder's column.
   */
  function refreshShown(changed = null) {
    if (pane.view === "col") return pane.controller.finder.refreshCols(changed ?? (() => true));
    const { folderPath, query } = pane.search;
    if (changed) {
      // A change somewhere: a folder shown again when it's in it. Search results aren't, as a
      // change anywhere could change them and they'd jump about while read.
      if (!folderPath || query.trim() || !changed(folderPath)) return;
    }
    forgetListings(pane);
    return doSearch(_offset, { quiet: true });
  }

  /**
   * Searches, or lists the folder, and shows it. `quiet` shows it again in place: no "Searching…"
   * meanwhile, and the preview, scroll and focus stay.
   */
  async function doSearch(offset = 0, { quiet = false } = {}) {
    const asked = ++_asked;
    _offset = offset;
    pane.controller.archive.destroyZipViewer();
    pane.controller.archive.destroyTarViewer();

    if (!state.serverUrl) {
      mainContent().innerHTML = html`<div class="state-box">
        ${errorSvg}
        <strong>Server not configured</strong>
        <p>Open Settings and enter fsd's address.</p>
      </div>`;
      resultCount().textContent = "Server not configured";
      return;
    }

    const query = pane.search.query.trim();
    const folderPath = pane.search.folderPath || null;

    debug("[search] doSearch", { pane: pane.id, query, folderPath, offset, view: pane.view });

    // A kind, size or date chosen is a search by itself, with nothing typed.
    const narrow = narrowed(pane.search);

    if (!query && !folderPath && !narrow && pane.view === "col") {
      debug("[search] empty col view — showing browse state");
      const emptyCol = createEmptyCol();
      if (state.drives?.length) emptyCol.items = state.drives;
      pane.finder.cols = [emptyCol];
      pane.finder._lastQuery = "";
      pane.controller.preview.clearPreview();
      resultCount().textContent = state.drives?.length
        ? "Type to search, or click a drive to browse"
        : "Type to search, or navigate by clicking folders";
      pane.controller.finder.renderColView();
      _refreshEmptyStateWhenDrivesReady();
      return;
    }

    if (!query && !folderPath && !narrow) {
      debug("[search] empty query — showing welcome state");
      if (pane.id === state.activePaneId) updateSidebarActive(null, null);
      pane.controller.address.renderAddress("");
      mainContent().innerHTML = html`<div class="state-box">
        ${magnifier}
        <strong>Search your files</strong>
        <p>
          Search everything fsd has indexed, or open one of these folders.
        </p>
        ${_drivesHtml()}
      </div>`;
      resultCount().textContent = "Enter a search query to begin";
      _refreshEmptyStateWhenDrivesReady();
      return;
    }

    pane.results.loading = true;
    if (!quiet) {
      mainContent().innerHTML = html`<div class="state-box">
        <div class="spinner"></div>
        <p>${folderPath && !query ? "Loading folder…" : "Searching…"}</p>
      </div>`;
      const paginationSlot = q(".pagination-slot", pane.rootEl);
      if (paginationSlot) paginationSlot.innerHTML = "";
      resultCount().textContent = folderPath && !query ? "Loading…" : "Searching…";
    }

    const data = await fetchResults(query, offset, folderPath, PAGE_SIZE, pane);
    if (asked !== _asked) return;

    if (data.error) {
      console.error("[search] fetch error", data.error);
      mainContent().innerHTML = html`<div class="state-box">
        ${errorSvg}
        <strong>Could not connect</strong>
        <p>
          ${escHtml(data.error)}<br />
          <br />fsd is at <code>${escHtml(state.serverUrl)}</code>: check that it's running, or change the
          address in Settings.
        </p>
      </div>`;
      resultCount().textContent = "Connection error";
      pane.results.loading = false;
      return;
    }

    const total = data.totalResults;
    const filtered = data.results;
    debug("[search] fetched results", { pane: pane.id, total, count: filtered.length, data });
    pane.results.items = filtered;
    pane.results.total = total;

    debug("[search] results", { pane: pane.id, total, count: filtered.length, filter: pane.search.filter });

    if (pane.id === state.activePaneId) updateSidebarActive(query || null, folderPath || null);

    if (!filtered.length) {
      debug("[search] no results");
      mainContent().innerHTML = html`<div class="state-box">
        ${magnifier}
        <strong>${folderPath ? "Folder is empty" : "No results"}</strong>
        <p>
          ${folderPath
            ? escHtml(folderPath)
            : `Nothing matched <strong>"${escHtml(query)}"</strong>. Try a different search.`}
        </p>
      </div>`;
      resultCount().innerHTML = `<strong>0</strong> items`;
      pane.results.loading = false;
      return;
    }

    // Column view — update first column with search results
    if (pane.view === "col") {
      const queryChanged = pane.finder._lastQuery !== query;
      debug("[search] col view render", { pane: pane.id, queryChanged, colCount: pane.finder.cols.length });
      pane.finder._lastQuery = query;
      const firstCol = {
        path: null,
        label: query,
        items: filtered,
        total,
        loading: false,
        loadingMore: false,
        error: null,
        // Preserve selection when only results refresh (e.g. filter change), reset on new query
        selectedName: queryChanged ? null : (pane.finder.cols[0]?.selectedName ?? null),
      };
      if (queryChanged || pane.finder.cols.length === 0) {
        pane.finder.cols = [firstCol];
        pane.controller.preview.clearPreview();
      } else {
        pane.finder.cols[0] = firstCol;
      }
      const shown = Math.min(filtered.length, PAGE_SIZE);
      resultCount().innerHTML = `Showing <strong>${shown}</strong> of <strong>${total.toLocaleString()}</strong> results`;
      const slot = q(".pagination-slot", pane.rootEl);
      if (slot) slot.innerHTML = "";
      pane.controller.finder.renderColView();
      return;
    }

    if (folderPath) {
      pane.controller.address.renderFolderAddress(folderPath);
    } else {
      pane.controller.address.renderAddress(query);
      if (offset === 0 && !quiet) addRecentSearch(query);
    }

    // Clear preview when showing new search results (for non-column views)
    if (pane.view !== "col" && offset === 0 && !quiet) {
      pane.controller.preview.clearPreview();
    }
    // Where it was scrolled to, and the item focused, to find again once drawn.
    const scroller = mainContent().parentElement;
    const keep = quiet && { top: mainContent().scrollTop, outer: scroller?.scrollTop ?? 0, focused: mainContent().contains(document.activeElement) && document.activeElement.closest("[data-name]")?.dataset };

    debug("[search] rendering view", { pane: pane.id, view: pane.view, items: filtered.length, offset });
    const content = renderView(pane, pane.view, filtered, query);

    const shown = Math.min(filtered.length, PAGE_SIZE);
    const label = folderPath ? "items" : "results";
    resultCount().innerHTML = `<span class="rc-full">Showing <strong>${offset + 1}-${offset + shown} / ${total.toLocaleString()}</strong> ${label}</span><span class="rc-compact">${offset + 1}-${offset + shown}/${total.toLocaleString()}</span>`;
    mainContent().innerHTML = content;
    renderPagination(pane, total, offset);
    if (keep) {
      mainContent().scrollTop = keep.top;
      if (scroller) scroller.scrollTop = keep.outer;
      const f = keep.focused;
      if (f)
        mainContent().querySelector(`[data-name="${CSS.escape(f.name)}"][data-path="${CSS.escape(f.path ?? "")}"]`)?.focus({ preventScroll: true });
    }

    pane.results.loading = false;
  }

  return { doSearch, refreshShown, updateUrl };
}

/** The active pane's search, for the shared chrome (search box, filter dropdown, settings). */
export const doSearch = (...args) => activePane().controller.search.doSearch(...args);
export const updateUrl = (...args) => activePane().controller.search.updateUrl(...args);
