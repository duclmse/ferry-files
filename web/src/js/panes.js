// The two pane units (#pane-a / #pane-b): which is "active" (receives keyboard shortcuts, is the
// drag-drop upload target, drives the browser's URL), and the split toggle between one and two.
import { id, q, qa, elementEvt, idEvt, persist, toggleClass } from "./utils/utils.js";
import { state, paneById, activePane } from "./state.js";
import { createSearchController } from "./search.js";
import { createAddressController } from "./view/address.js";
import { createFinderController } from "./view/finder.js";
import { createMainController } from "./ui/ui-main.js";
import { createViewController } from "./ui/ui-view.js";
import { createTerminalController } from "./terminal.js";
import { createPreviewController } from "./preview/preview.js";
import { createZipViewerController } from "./archive/zip-viewer.js";
import { createTarViewerController } from "./archive/tar-viewer.js";
import { wireDragDrop } from "./files/actions.js";
import { renderSelBar } from "./files/selection.js";
import { syncSearchBox } from "./ui/ui-input.js";
import { syncTerminalButton } from "./terminal.js";

function createPaneController(pane) {
  return {
    address: createAddressController(pane),
    search: createSearchController(pane),
    finder: createFinderController(pane),
    main: createMainController(pane),
    view: createViewController(pane),
    preview: createPreviewController(pane),
    terminal: createTerminalController(pane),
    archive: { ...createZipViewerController(pane), ...createTarViewerController(pane) },
  };
}

/** Switches which pane keyboard shortcuts, drag-drop and the URL act on. `force` re-applies the
 *  side effects even when `id` is already current — initPanes()'s first call needs this, since
 *  "a" is activePaneId's default. */
export function setActivePane(id, force = false) {
  if ((state.activePaneId === id && !force) || !paneById(id)) return;
  state.activePaneId = id;
  for (const pane of state.panes) toggleClass(pane.rootEl, "active-pane", pane.id === id);
  renderSelBar(activePane());
  syncSearchBox();
  syncTerminalButton();
}

function wirePaneSplitHandle() {
  const handle = id("pane-split-handle");
  const outer = id("panes-split");
  if (!handle || !outer) return;
  let resizing = null;

  elementEvt(handle, "mousedown", (e) => {
    e.preventDefault();
    const paneA = id("pane-a");
    resizing = { startX: e.clientX, startW: paneA?.offsetWidth ?? 0 };
    document.body.classList.add("col-resizing");
  });

  elementEvt(document, "mousemove", (e) => {
    if (!resizing) return;
    const paneA = id("pane-a");
    if (!paneA) return;
    const min = 240;
    const max = outer.clientWidth - min - handle.offsetWidth;
    const newW = Math.max(min, Math.min(max, resizing.startW + (e.clientX - resizing.startX)));
    paneA.style.flex = `0 0 ${newW}px`;
  });

  elementEvt(document, "mouseup", () => {
    if (!resizing) return;
    resizing = null;
    document.body.classList.remove("col-resizing");
  });
}

function applySplit(open) {
  const paneB = id("pane-b");
  const handle = id("pane-split-handle");
  if (paneB) paneB.hidden = !open;
  if (handle) handle.hidden = !open;
  if (!open) {
    const paneA = id("pane-a");
    if (paneA) paneA.style.flex = "";
    setActivePane("a");
  }
}

function toggleSplit() {
  state.splitOpen = !state.splitOpen;
  persist("splitOpen", state.splitOpen);
  idToggleSplitButton();
  applySplit(state.splitOpen);
}

function idToggleSplitButton() {
  toggleClass(id("split-btn"), "active", state.splitOpen);
}

export function initPanes() {
  state.panes[0].rootEl = id("pane-a");
  state.panes[1].rootEl = id("pane-b");
  for (const pane of state.panes) {
    pane.previewEl = q(".preview-pane", pane.rootEl);
    pane.controller = createPaneController(pane);
    // Capture phase: any click inside a pane (row, breadcrumb, toolbar, empty space) makes it
    // active, with no per-widget wiring.
    elementEvt(pane.rootEl, "mousedown", () => setActivePane(pane.id), { capture: true });
    wireDragDrop(pane);
  }
  setActivePane("a", true);
  applySplit(state.splitOpen);
  idToggleSplitButton();
  idEvt("split-btn", "click", toggleSplit);
  wirePaneSplitHandle();
}
