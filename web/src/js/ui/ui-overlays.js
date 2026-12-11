import { persist, debug, id, elementEvt, idEvt, is, showToast, idRemoveClass, idToggleClass, removeClass } from "../utils/utils.js";
import { state } from "../state.js";
import { doSearch } from "../search.js";
import { updatePreview } from "../preview/preview.js";
import { addBookmark, closeSidebar } from "../sidebar.js";
import { setFinderRoot } from "../view/finder.js";
import { closeSearchTypeDrop } from "./ui-filter.js";
import { setViewButtons } from "./ui-view.js";
import { fullPath, joinPath } from "../utils/path.js";
import { closeSettings } from "./ui-settings.js";

// ─── Context menu actions
idEvt("ctx-open", "click", () => {
  debug("[ui] ctx open", { url: state.ctxTarget?.url });
  if (state.ctxTarget?.url) window.open(state.ctxTarget.url, "_blank");
});

idEvt("ctx-copy-name", "click", () => {
  debug("[ui] ctx copy name", { name: state.ctxTarget?.name });
  navigator.clipboard.writeText(state.ctxTarget?.name || "").then(() => showToast("Name copied"));
});

idEvt("ctx-copy-path", "click", () => {
  const full = fullPath(state.ctxTarget);
  debug("[ui] ctx copy path", { full });
  navigator.clipboard.writeText(full).then(() => showToast("Path copied"));
});

idEvt("ctx-copy-url", "click", () => {
  debug("[ui] ctx copy url", { url: state.ctxTarget?.url });
  navigator.clipboard.writeText(state.ctxTarget?.url || "").then(() => showToast("URL copied"));
});

idEvt("ctx-open-as-text", "click", () => {
  const t = state.ctxTarget;
  if (!t || t.type === "folder") return;
  debug("[ui] ctx open as text", { name: t.name });
  updatePreview({ name: t.name, path: t.path, url: t.url }, { forceView: "text" });
});

idEvt("ctx-open-as-hex", "click", () => {
  const t = state.ctxTarget;
  if (!t || t.type === "folder") return;
  debug("[ui] ctx open as hex", { name: t.name });
  updatePreview({ name: t.name, path: t.path, url: t.url }, { forceView: "hex" });
});

idEvt("ctx-bookmark-folder", "click", () => {
  const { name, path } = state.ctxTarget || {};
  const folder = joinPath(path, name);
  if (!folder) return;
  debug("[ui] ctx bookmark folder", { folder });
  addBookmark({ label: name, path: folder });
  showToast(`"${name}" added to bookmarks`);
});

idEvt("ctx-set-root", "click", () => {
  const { name, path } = state.ctxTarget || {};
  const folder = joinPath(path, name);
  if (!folder) return;
  debug("[ui] ctx set root", { folder });
  setFinderRoot(folder);
});

// ─── Shortcuts overlay
idEvt("shortcuts-close", "click", () => {
  idRemoveClass("shortcuts-overlay", "open");
});

idEvt("shortcuts-overlay", "click", (e) => {
  if (e.target === e.currentTarget) removeClass(e.currentTarget, "open");
});

// ─── Keyboard shortcuts
const searchInput = id("search-input");

elementEvt(document, "keydown", (e) => {
  if (e.key === "Escape") {
    debug("[ui] keydown Escape");
    idRemoveClass("ctx-menu", "open");
    closeSearchTypeDrop();
    idRemoveClass("sort-menu-drop", "open");
    idRemoveClass("col-chooser-drop", "open");
    closeSettings();
    closeSidebar();
    idRemoveClass("shortcuts-overlay", "open");
  }

  if ((e.key === "/" || (e.ctrlKey && e.key === "k")) && document.activeElement !== searchInput) {
    debug("[ui] keydown focus search", { key: e.key });
    e.preventDefault();
    searchInput.focus();
    searchInput.select();
  }

  const inInput = document.activeElement?.matches("input, textarea");
  // if (!inInput && state.selected && is(state.selected.name || "", "image")) {
  //   e.preventDefault();
  //   switch (e.key) {
  //     case "ArrowLeft":
  //     case "ArrowUp":
  //       navigateImage(-1);
  //       break;
  //     case "ArrowRight":
  //     case "ArrowDown":
  //       navigateImage(1);
  //       break;
  //   }
  // }

  if (e.key === "?" && !inInput) {
    idToggleClass("shortcuts-overlay", "open");
  }

  if (!e.ctrlKey && !e.metaKey && !e.altKey && document.activeElement !== searchInput) {
    const viewMap = { 1: "list", 2: "thumb", 3: "stack", 4: "col" };
    if (viewMap[e.key]) {
      const v = viewMap[e.key];
      debug("[ui] keydown view switch", { key: e.key, view: v });
      state.view = v;
      persist("view", v);
      setViewButtons(v);
      if (v === "col" || state.search.query) doSearch(0);
    }
  }
});
