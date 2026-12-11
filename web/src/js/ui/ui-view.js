import { persist, load, debug, id, q, qa, elementEvt, idEvt, PAGE_SIZE, toggleClass, addClass, idAddClass, idRemoveClass, idToggleClass } from "../utils/utils.js";
import { state, persistSearch } from "../state.js";
import { doSearch, updateUrl } from "../search.js";
import { clearPreview } from "../preview/preview.js";

const SORT_LABELS = {
  name: "Name",
  size: "Size",
  date_modified: "Modified",
  date_created: "Created",
};

export const VIEWS = ["list", "thumb", "stack", "col"];

// ─── Sort menu
export function updateSortMenu() {
  const label = id("sort-menu-label");
  if (label)
    label.textContent = `${SORT_LABELS[state.search.sort] ?? state.search.sort} ${state.search.asc ? "↑" : "↓"}`;
  qa(".sort-opt").forEach((o) => {
    toggleClass(o, "active", o.dataset.sort === state.search.sort);
  });
  const wrap = id("sort-menu-wrap");
  if (wrap) wrap.style.display = state.view === "list" ? "none" : "";
}

// ─── View toggle buttons
export function setViewButtons(view) {
  VIEWS.forEach((v) => {
    idToggleClass("btn-" + v, "active", v === view);
  });
  updateSortMenu();
  const chooserWrap = id("col-chooser-wrap");
  if (chooserWrap) chooserWrap.style.display = view === "list" ? "" : "none";
  _syncCompositeViewBtn(view);
}

function _syncCompositeViewBtn(view) {
  const icon = id("view-composite-icon");
  const src = id("btn-" + view);
  if (icon && src) icon.innerHTML = src.innerHTML;
  qa(".view-composite-opt").forEach((o) => {
    toggleClass(o, "active", o.dataset.view === view);
  });
}

function changeView(view) {
  debug("[ui] view switch", { from: state.view, to: view });
  if (state.view !== view) clearPreview();
  state.view = view;
  persist("view", view);
  setViewButtons(view);
  updateUrl();
  if (view === "col" || state.search.query || state.search.folderPath) doSearch(0);
}

// ─── Theme
function applyTheme(theme) {
  if (theme === "light" || theme === "dark") {
    document.documentElement.dataset.theme = theme;
  } else {
    delete document.documentElement.dataset.theme;
  }
  qa(".theme-btn").forEach((b) => {
    toggleClass(b, "active", b.dataset.theme === theme);
  });
}

applyTheme(load("theme", "auto"));

qa(".theme-btn").forEach((b) => {
  elementEvt(b, "click", () => {
    const theme = b.dataset.theme;
    debug("[ui] theme change", { theme });
    persist("theme", theme);
    applyTheme(theme);
  });
});

// ─── Column chooser
function applyListCols() {
  toggleClass(document.body, "hide-path", !state.listCols.path);
  toggleClass(document.body, "hide-size", !state.listCols.size);
  toggleClass(document.body, "hide-date", !state.listCols.date);
  qa(".col-chooser-drop input[data-col]").forEach((cb) => {
    cb.checked = state.listCols[cb.dataset.col] !== false;
  });
}

applyListCols();

idEvt("col-chooser-btn", "click", (e) => {
  e.stopPropagation();
  idToggleClass("col-chooser-drop", "open");
});

idEvt("col-chooser-drop", "change", (e) => {
  const cb = e.target.closest("input[data-col]");
  if (!cb) return;
  state.listCols[cb.dataset.col] = cb.checked;
  debug("[ui] col-chooser change", { col: cb.dataset.col, checked: cb.checked });
  persist("listCols", state.listCols);
  applyListCols();
});

// ─── Sort menu events
idEvt("sort-menu-btn", "click", (e) => {
  e.stopPropagation();
  idToggleClass("sort-menu-drop", "open");
});

idEvt("sort-menu-btn", "keydown", (e) => {
  if (e.key === "ArrowDown" || e.key === "Enter" || e.key === " ") {
    e.preventDefault();
    idAddClass("sort-menu-drop", "open");
    q(".sort-opt").focus();
  }
});

idEvt("sort-menu-drop", "keydown", (e) => {
  const opts = qa(".sort-opt");
  const idx = opts.indexOf(document.activeElement);
  if (e.key === "ArrowDown") {
    e.preventDefault();
    opts[Math.min(idx + 1, opts.length - 1)]?.focus();
  } else if (e.key === "ArrowUp") {
    e.preventDefault();
    if (idx <= 0) id("sort-menu-btn")?.focus();
    else opts[idx - 1]?.focus();
  } else if (e.key === "Escape" || e.key === "Tab") {
    idRemoveClass("sort-menu-drop", "open");
    if (e.key === "Escape") id("sort-menu-btn")?.focus();
  }
});

qa(".sort-opt").forEach((opt) => {
  elementEvt(opt, "click", () => {
    const col = opt.dataset.sort;
    if (state.search.sort === col) {
      state.search.asc = !state.search.asc;
    } else {
      state.search.sort = col;
      state.search.asc = true;
    }
    debug("[ui] sort option", { sort: state.search.sort, asc: state.search.asc });
    persistSearch();
    updateSortMenu();
    idRemoveClass("sort-menu-drop", "open");
    updateUrl();
    if (state.search.query || state.view === "col") doSearch(0);
  });
});

// ─── View toggle button events
VIEWS.forEach((view) => {
  idEvt("btn-" + view, "click", () => changeView(view));
});

// ─── Composite view picker (mobile)
idEvt("view-composite-btn", "click", (e) => {
  e.stopPropagation();
  const drop = id("view-composite-drop");
  const btn = id("view-composite-btn");
  const open = toggleClass(drop, "open");
  toggleClass(btn, "drop-open", !!open);
});

qa(".view-composite-opt").forEach((opt) => {
  elementEvt(opt, "click", () => {
    const view = opt.dataset.view;
    idRemoveClass("view-composite-drop", "open");
    idRemoveClass("view-composite-btn", "drop-open");
    debug("[ui] composite view switch", { from: state.view, to: view });
    changeView(view);
  });
});

// ─── Pagination
idEvt("pagination-slot", "click", (e) => {
  const pageBtn = e.target.closest(".page-btn[data-page]");
  if (pageBtn && !pageBtn.disabled) {
    const p = Number.parseInt(pageBtn.dataset.page, 10);
    if (p >= 0 && p <= Math.ceil(state.results.total / PAGE_SIZE) - 1) {
      debug("[ui] pagination", { page: p, offset: p * PAGE_SIZE });
      doSearch(p * PAGE_SIZE);
      window.scrollTo({ top: 0, behavior: "smooth" });
    }
  }
});
