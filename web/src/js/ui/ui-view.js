import { persist, load, debug, q, qa, elementEvt, qEvt, PAGE_SIZE, toggleClass } from "../utils/utils.js";
import { persistSearch } from "../state.js";
import { showPlace } from "./ui-input.js";

const SORT_LABELS = {
  name: "Name",
  size: "Size",
  date_modified: "Modified",
  date_created: "Created",
};

export const VIEWS = ["list", "thumb", "stack", "col"];

// ─── Theme (shared across both panes, wired once) ────────────────────────────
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

/** One pane's sort menu, view-toggle buttons, column chooser and pagination clicks. */
export function createViewController(pane) {
  const root = pane.rootEl;

  // ─── Sort menu
  function updateSortMenu() {
    const label = q(".sort-menu-label", root);
    if (label)
      label.textContent = `${SORT_LABELS[pane.search.sort] ?? pane.search.sort} ${pane.search.asc ? "↑" : "↓"}`;
    qa(".sort-opt", root).forEach((o) => {
      toggleClass(o, "active", o.dataset.sort === pane.search.sort);
    });
    const wrap = q(".sort-menu-wrap", root);
    if (wrap) wrap.style.display = pane.view === "list" ? "none" : "";
  }

  // ─── View toggle buttons
  function setViewButtons(view) {
    VIEWS.forEach((v) => {
      toggleClass(q(`.btn-${v}`, root), "active", v === view);
    });
    updateSortMenu();
    const chooserWrap = q(".col-chooser-wrap", root);
    if (chooserWrap) chooserWrap.style.display = view === "list" ? "" : "none";
    _syncCompositeViewBtn(view);
  }

  function _syncCompositeViewBtn(view) {
    const icon = q(".view-composite-icon", root);
    const src = q(`.btn-${view}`, root);
    if (icon && src) icon.innerHTML = src.innerHTML;
    qa(".view-composite-opt", root).forEach((o) => {
      toggleClass(o, "active", o.dataset.view === view);
    });
  }

  function changeView(view) {
    debug("[ui] view switch", { pane: pane.id, from: pane.view, to: view });
    if (pane.view !== view) pane.controller.preview.clearPreview();
    pane.view = view;
    persist("view", view);
    setViewButtons(view);
    pane.controller.search.updateUrl();
    if (view === "col" || pane.search.query || pane.search.folderPath) showPlace(pane);
  }

  // ─── Column chooser
  function applyListCols() {
    toggleClass(root, "hide-path", !pane.listCols.path);
    toggleClass(root, "hide-size", !pane.listCols.size);
    toggleClass(root, "hide-date", !pane.listCols.date);
    qa(".col-chooser-drop input[data-col]", root).forEach((cb) => {
      cb.checked = pane.listCols[cb.dataset.col] !== false;
    });
  }

  applyListCols();

  qEvt(".col-chooser-btn", "click", (e) => {
    e.stopPropagation();
    toggleClass(q(".col-chooser-drop", root), "open");
  }, root);

  qEvt(".col-chooser-drop", "change", (e) => {
    const cb = e.target.closest("input[data-col]");
    if (!cb) return;
    pane.listCols[cb.dataset.col] = cb.checked;
    debug("[ui] col-chooser change", { pane: pane.id, col: cb.dataset.col, checked: cb.checked });
    persist("listCols", pane.listCols);
    applyListCols();
  }, root);

  // ─── Sort menu events
  qEvt(".sort-menu-btn", "click", (e) => {
    e.stopPropagation();
    toggleClass(q(".sort-menu-drop", root), "open");
  }, root);

  qEvt(".sort-menu-btn", "keydown", (e) => {
    if (e.key === "ArrowDown" || e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      q(".sort-menu-drop", root)?.classList.add("open");
      q(".sort-opt", root)?.focus();
    }
  }, root);

  qEvt(".sort-menu-drop", "keydown", (e) => {
    const opts = [...qa(".sort-opt", root)];
    const idx = opts.indexOf(document.activeElement);
    if (e.key === "ArrowDown") {
      e.preventDefault();
      opts[Math.min(idx + 1, opts.length - 1)]?.focus();
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      if (idx <= 0) q(".sort-menu-btn", root)?.focus();
      else opts[idx - 1]?.focus();
    } else if (e.key === "Escape" || e.key === "Tab") {
      q(".sort-menu-drop", root)?.classList.remove("open");
      if (e.key === "Escape") q(".sort-menu-btn", root)?.focus();
    }
  }, root);

  qa(".sort-opt", root).forEach((opt) => {
    elementEvt(opt, "click", () => {
      const col = opt.dataset.sort;
      if (pane.search.sort === col) {
        pane.search.asc = !pane.search.asc;
      } else {
        pane.search.sort = col;
        pane.search.asc = true;
      }
      debug("[ui] sort option", { pane: pane.id, sort: pane.search.sort, asc: pane.search.asc });
      persistSearch(pane);
      updateSortMenu();
      q(".sort-menu-drop", root)?.classList.remove("open");
      pane.controller.search.updateUrl();
      if (pane.search.query || pane.view === "col") pane.controller.search.doSearch(0);
    });
  });

  // ─── View toggle button events
  VIEWS.forEach((view) => {
    qEvt(`.btn-${view}`, "click", () => changeView(view), root);
  });

  // ─── Composite view picker (mobile)
  qEvt(".view-composite-btn", "click", (e) => {
    e.stopPropagation();
    const drop = q(".view-composite-drop", root);
    const btn = q(".view-composite-btn", root);
    const open = drop?.classList.toggle("open");
    toggleClass(btn, "drop-open", !!open);
  }, root);

  qa(".view-composite-opt", root).forEach((opt) => {
    elementEvt(opt, "click", () => {
      const view = opt.dataset.view;
      q(".view-composite-drop", root)?.classList.remove("open");
      q(".view-composite-btn", root)?.classList.remove("drop-open");
      debug("[ui] composite view switch", { pane: pane.id, from: pane.view, to: view });
      changeView(view);
    });
  });

  // ─── Pagination
  qEvt(".pagination-slot", "click", (e) => {
    const pageBtn = e.target.closest(".page-btn[data-page]");
    if (pageBtn && !pageBtn.disabled) {
      const p = Number.parseInt(pageBtn.dataset.page, 10);
      if (p >= 0 && p <= Math.ceil(pane.results.total / PAGE_SIZE) - 1) {
        debug("[ui] pagination", { pane: pane.id, page: p, offset: p * PAGE_SIZE });
        pane.controller.search.doSearch(p * PAGE_SIZE);
        window.scrollTo({ top: 0, behavior: "smooth" });
      }
    }
  }, root);

  return { updateSortMenu, setViewButtons, changeView };
}
