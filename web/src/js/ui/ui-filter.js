// The kind/size/date filter dropdown and the regex/case/whole-word mod buttons: shared chrome in
// the header, next to the search box — they always edit whichever pane is active.
import { debug, id, q, qa, elementEvt, idEvt, FILTER_LABELS, toggleClass, idAddClass, idRemoveClass, idToggleClass } from "../utils/utils.js";
import { persistSearch, activePane } from "../state.js";
import { doSearch, updateUrl } from "../search.js";

// ─── Kind, size and date (one dropdown; the three combine)
const SIZE_LABELS = { empty: "Empty", tiny: "Tiny", small: "Small", medium: "Medium", large: "Large", huge: "Huge", gigantic: "Gigantic" };
const DATE_LABELS = {
  today: "Today", yesterday: "Yesterday", thisweek: "This week", lastweek: "Last week",
  thismonth: "This month", lastmonth: "Last month", thisyear: "This year", lastyear: "Last year",
};

export function initFilterUI() {
  const { filter, size, date } = activePane().search;
  const parts = [
    filter !== "all" && (FILTER_LABELS[filter] ?? q(`.stype-opt[data-filter="${filter}"]`)?.textContent.trim()),
    size !== "any" && SIZE_LABELS[size],
    date !== "any" && DATE_LABELS[date],
  ].filter(Boolean);
  const label = id("search-type-label");
  if (label) label.textContent = parts.length ? parts.join(" · ") : "All";
  toggleClass(id("search-type-btn"), "active", parts.length > 0);
  qa(".stype-opt").forEach((o) => {
    const on =
      (o.dataset.filter !== undefined && o.dataset.filter === filter) ||
      (o.dataset.size !== undefined && o.dataset.size === size) ||
      (o.dataset.date !== undefined && o.dataset.date === date);
    toggleClass(o, "active", on);
  });
}

export function closeSearchTypeDrop() {
  idRemoveClass("search-type-drop", "open");
}

/** Sets any of kind (`filter`), `size` and `date`, keeping the others, and searches again. */
export function setNarrow(change) {
  const pane = activePane();
  Object.assign(pane.search, change);
  persistSearch(pane);
  initFilterUI();
  updateUrl(pane.search.folderPath ? { path: pane.search.folderPath } : undefined);
  doSearch();
}

export function setFilter(filter) {
  setNarrow({ filter });
  closeSearchTypeDrop();
}

// ─── Search modifier buttons
export function updateModButtons() {
  const { regex: re, caseSensitive: cs, wholeWord: ww } = activePane().search;
  idToggleClass("mod-regex", "active", re);
  idToggleClass("mod-case", "active", cs);
  idToggleClass("mod-ww", "active", ww);
}

qa(".search-mod-btn").forEach((btn) => {
  elementEvt(btn, "click", () => {
    const pane = activePane();
    const mod = btn.dataset.mod;
    switch (mod) {
      case "regex":
        pane.search.regex = !pane.search.regex;
        break;
      case "case":
        pane.search.caseSensitive = !pane.search.caseSensitive;
        break;
      case "ww":
        pane.search.wholeWord = !pane.search.wholeWord;
        break;
    }
    persistSearch(pane);
    updateModButtons();
    updateUrl();
    if (pane.search.query || pane.view === "col") doSearch();
  });
});

// ─── Filter dropdown events
idEvt("search-type-btn", "click", (e) => {
  e.stopPropagation();
  idToggleClass("search-type-drop", "open");
});

idEvt("search-type-btn", "keydown", (e) => {
  if (e.key === "ArrowDown" || e.key === "Enter" || e.key === " ") {
    e.preventDefault();
    idAddClass("search-type-drop", "open");
    q(".stype-opt").focus();
  }
});

idEvt("search-type-drop", "keydown", (e) => {
  const opts = [...qa(".stype-opt")];
  const idx = opts.indexOf(document.activeElement);
  if (e.key === "ArrowDown") {
    e.preventDefault();
    opts[Math.min(idx + 1, opts.length - 1)]?.focus();
  } else if (e.key === "ArrowUp") {
    e.preventDefault();
    if (idx <= 0) id("search-type-btn")?.focus();
    else opts[idx - 1]?.focus();
  } else if (e.key === "Escape" || e.key === "Tab") {
    closeSearchTypeDrop();
    if (e.key === "Escape") id("search-type-btn")?.focus();
  }
});

// The dropdown stays open, so a kind, a size and a date can be picked one after another.
qa(".stype-opt").forEach((opt) => {
  elementEvt(opt, "click", (e) => {
    e.stopPropagation();
    const { filter, size, date } = opt.dataset;
    debug("[ui] narrow", { filter, size, date });
    if (filter !== undefined) setNarrow({ filter });
    else if (size !== undefined) setNarrow({ size });
    else if (date !== undefined) setNarrow({ date });
  });
});

idEvt("stype-clear", "click", (e) => {
  e.stopPropagation();
  setNarrow({ filter: "all", size: "any", date: "any" });
  closeSearchTypeDrop();
});

// A click between the choices (a column's heading) keeps the dropdown open too.
idEvt("search-type-drop", "click", (e) => e.stopPropagation());
