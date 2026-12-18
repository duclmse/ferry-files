import { debug, id, elementEvt, idEvt, showToast, idRemoveClass, idToggleClass, removeClass } from "../utils/utils.js";
import { activePane, shownPanes, state } from "../state.js";
import { addBookmark, closeSidebar } from "../sidebar.js";
import { closeSearchTypeDrop } from "./ui-filter.js";
import { fullPath, joinPath } from "../utils/path.js";
import { closeSettings } from "./ui-settings.js";
import { setActivePane, setSplit } from "../panes.js";

// ─── Context menu actions — always the active pane's pending target
idEvt("ctx-open", "click", () => {
  const t = activePane().ctxTarget;
  debug("[ui] ctx open", { url: t?.url });
  if (t?.url) window.open(t.url, "_blank");
});

idEvt("ctx-copy-name", "click", () => {
  const t = activePane().ctxTarget;
  debug("[ui] ctx copy name", { name: t?.name });
  navigator.clipboard.writeText(t?.name || "").then(() => showToast("Name copied"));
});

idEvt("ctx-copy-path", "click", () => {
  const full = fullPath(activePane().ctxTarget);
  debug("[ui] ctx copy path", { full });
  navigator.clipboard.writeText(full).then(() => showToast("Path copied"));
});

idEvt("ctx-copy-url", "click", () => {
  const t = activePane().ctxTarget;
  debug("[ui] ctx copy url", { url: t?.url });
  navigator.clipboard.writeText(t?.url || "").then(() => showToast("URL copied"));
});

idEvt("ctx-open-as-text", "click", () => {
  const pane = activePane();
  const t = pane.ctxTarget;
  if (!t || t.type === "folder") return;
  debug("[ui] ctx open as text", { name: t.name });
  pane.controller.preview.updatePreview({ name: t.name, path: t.path, url: t.url }, { forceView: "text" });
});

idEvt("ctx-open-as-hex", "click", () => {
  const pane = activePane();
  const t = pane.ctxTarget;
  if (!t || t.type === "folder") return;
  debug("[ui] ctx open as hex", { name: t.name });
  pane.controller.preview.updatePreview({ name: t.name, path: t.path, url: t.url }, { forceView: "hex" });
});

idEvt("ctx-bookmark-folder", "click", () => {
  const { name, path } = activePane().ctxTarget || {};
  const folder = joinPath(path, name);
  if (!folder) return;
  debug("[ui] ctx bookmark folder", { folder });
  addBookmark({ label: name, path: folder });
  showToast(`"${name}" added to bookmarks`);
});

idEvt("ctx-set-root", "click", () => {
  const pane = activePane();
  const { name, path } = pane.ctxTarget || {};
  const folder = joinPath(path, name);
  if (!folder) return;
  debug("[ui] ctx set root", { folder });
  pane.controller.finder.setFinderRoot(folder);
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

/** A dropdown or overlay with its own Tab/Escape handling is open: the window-wide shortcuts
    below leave it alone. */
function dropOpen() {
  return !!document.querySelector(
    "#ctx-menu.open, #search-type-drop.open, .sort-menu-drop.open, .settings-overlay.open, .shortcuts-overlay.open"
  );
}

elementEvt(document, "keydown", (e) => {
  if (e.key === "Escape") {
    debug("[ui] keydown Escape");
    idRemoveClass("ctx-menu", "open");
    closeSearchTypeDrop();
    idRemoveClass("shortcuts-overlay", "open");
    closeSettings();
    closeSidebar();
    const pane = activePane();
    if (pane.selected) pane.controller.preview.clearPreview({ restoreFocus: true });
  }

  if ((e.key === "/" || (e.ctrlKey && e.key === "k")) && document.activeElement !== searchInput) {
    debug("[ui] keydown focus search", { key: e.key });
    e.preventDefault();
    searchInput.focus();
    searchInput.select();
  }

  const inInput = document.activeElement?.matches("input, textarea");

  if (e.key === "?" && !inInput) {
    idToggleClass("shortcuts-overlay", "open");
  }

  if (!e.ctrlKey && !e.metaKey && !e.altKey && document.activeElement !== searchInput) {
    const viewMap = { 1: "list", 2: "thumb", 3: "stack", 4: "col" };
    if (viewMap[e.key]) {
      const v = viewMap[e.key];
      const pane = activePane();
      debug("[ui] keydown view switch", { key: e.key, view: v });
      pane.controller.view.changeView(v);
    }
  }

  const mod = e.ctrlKey || e.metaKey;

  if (mod && e.key === "\\" && !inInput) {
    debug("[ui] keydown toggle split");
    e.preventDefault();
    setSplit(!state.splitOpen);
  }

  if (mod && e.key.toLowerCase() === "m" && !inInput) {
    debug("[ui] keydown toggle preview maximize");
    e.preventDefault();
    activePane().controller.preview.toggleMaximize();
  }

  if (e.key === "Tab" && e.shiftKey && !inInput && !dropOpen()) {
    const pane = activePane();
    if (pane.selected) {
      debug("[ui] keydown switch file/preview focus");
      e.preventDefault();
      const inPreview = !!document.activeElement?.closest?.(".preview-pane");
      if (inPreview) pane.controller.preview.focusFileList();
      else pane.controller.preview.focusPreview();
    }
  }

  if (e.key === "Tab" && !e.shiftKey && !inInput && !dropOpen()) {
    const panes = shownPanes();
    if (panes.length > 1) {
      debug("[ui] keydown switch pane");
      e.preventDefault();
      const other = panes.find((p) => p.id !== state.activePaneId) ?? panes[0];
      setActivePane(other.id);
    }
  }
});
