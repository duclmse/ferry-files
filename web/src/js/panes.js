// The two pane units (#pane-a / #pane-b): which is "active" (receives keyboard shortcuts, is the
// drag-drop upload target, drives the browser's URL), and the split toggle between one and two.
import { id, q, elementEvt, idEvt, load, persist, toggleClass } from "./utils/utils.js";
import { state, paneById, activePane, shownPanes } from "./state.js";
import { placeOf } from "./trail.js";
import { createSearchController, entryShown, noteHistory } from "./search.js";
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
import { flushSearchBox, goToPlace, readUrlParams, showPlace, syncSearchBox } from "./ui/ui-input.js";
import { updateSidebarActive } from "./sidebar.js";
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
  // What was being typed is the pane's it was typed for.
  if (!force) flushSearchBox();
  state.activePaneId = id;
  for (const pane of state.panes) toggleClass(pane.rootEl, "active-pane", pane.id === id);
  const pane = activePane();
  renderSelBar(pane);
  syncSearchBox();
  syncTerminalButton();
  updateSidebarActive(pane.search.query || null, pane.search.folderPath);
  noteHistory();
}

const MIN_PANE = 240;

function wirePaneSplitHandle() {
  const handle = id("pane-split-handle");
  const outer = id("panes-split");
  let resizing = null;

  elementEvt(handle, "pointerdown", (e) => {
    e.preventDefault();
    handle.setPointerCapture(e.pointerId);
    resizing = { startX: e.clientX, startW: id("pane-a").offsetWidth };
    document.body.classList.add("col-resizing");
  });

  elementEvt(handle, "pointermove", (e) => {
    if (!resizing) return;
    const room = outer.clientWidth - handle.offsetWidth;
    const w = Math.max(MIN_PANE, Math.min(room - MIN_PANE, resizing.startW + e.clientX - resizing.startX));
    // A share rather than a width, so both panes follow the window's size.
    setShare(w / room);
  });

  elementEvt(handle, "lostpointercapture", () => {
    resizing = null;
    document.body.classList.remove("col-resizing");
  });

  elementEvt(handle, "dblclick", () => setShare(0.5));
}

/** Gives the left pane `share` (0 to 1) of the room. */
function setShare(share) {
  id("pane-a").style.flexGrow = share;
  id("pane-b").style.flexGrow = 1 - share;
}

// A phone has no room for two.
const small = matchMedia("(max-width: 768px)");

/** Shows or hides the right pane, as `state.splitOpen` and the window's width say. */
function applySplit() {
  const [a, b] = state.panes;
  const open = state.splitOpen && !small.matches;
  const was = !b.rootEl.hidden;
  if (!open && was) {
    // Out of sight, nothing in it goes on: no sound, no shell.
    b.controller.preview.clearPreview();
    b.controller.terminal.close();
    setActivePane("a");
  }
  b.rootEl.hidden = !open;
  id("pane-split-handle").hidden = !open;
  if (!open) setShare(1);
  else if (!was) setShare(0.5);
  id("split-btn").title = state.splitOpen ? "Close the right pane" : "Split into two panes";
  toggleClass(id("split-btn"), "active", state.splitOpen);
  for (const pane of [a, b]) pane.controller.address.syncNav();
  return open && !was;
}

/** Shows the right pane where it was, or the first time where the left one is. */
function showSecond() {
  const [a, b] = state.panes;
  const place = b.trail.now ?? load("placeB", null) ?? a.trail.now ?? "";
  b.trail.go(place);
  goToPlace(b, place);
}

export function setSplit(open) {
  state.splitOpen = open;
  persist("splitOpen", open);
  if (applySplit()) {
    showSecond();
    setActivePane("b");
  } else noteHistory();
}

/** The history entry the browser went to: each pane whose place it changes goes there. */
export function goToEntry({ panes = {}, active, n } = {}) {
  const by = Math.sign((n ?? entryShown()) - entryShown());
  let moved = false;
  for (const pane of shownPanes()) {
    const place = panes[pane.id];
    if (place === undefined || place === pane.trail.now) continue;
    moved = true;
    pane.trail.arrive(place);
    goToPlace(pane, place);
  }
  const pane = shownPanes().find((p) => p.id === active);
  if (pane) setActivePane(pane.id);
  // The URL is of a pane shown, whichever was active then.
  noteHistory();
  // A step of the right pane's, now closed, shows nothing: on to the next, but not off the page.
  if (!moved && by && n + by >= 0) history.go(by);
}

/** Builds both panes. `entry`: the history entry a reload found, to put them back as they were. */
export function initPanes(entry) {
  state.panes[0].rootEl = id("pane-a");
  state.panes[1].rootEl = id("pane-b");
  for (const pane of state.panes) {
    pane.previewEl = q(".preview-pane", pane.rootEl);
    pane.controller = createPaneController(pane);
    // Capture phase: any click inside a pane (row, breadcrumb, toolbar, empty space) makes it
    // active, with no per-widget wiring. So does the keyboard moving into it.
    for (const type of ["mousedown", "focusin"])
      elementEvt(pane.rootEl, type, () => setActivePane(pane.id), { capture: true });
    wireDragDrop(pane);
  }
  // A click in a frame (a book's page) isn't heard here, only that the frame took the keyboard.
  elementEvt(globalThis, "blur", () => {
    const pane = shownPanes().find((p) => p.rootEl.contains(document.activeElement));
    if (document.activeElement?.tagName === "IFRAME" && pane) setActivePane(pane.id);
  });
  setActivePane("a", true);
  const split = applySplit();

  const [a, b] = state.panes;
  if (entry?.panes?.a !== undefined) {
    a.trail.go(entry.panes.a);
    goToPlace(a, entry.panes.a);
  } else {
    readUrlParams();
    a.trail.go(placeOf(a));
    showPlace(a);
  }
  if (split) {
    if (entry?.panes?.b !== undefined) b.trail.go(entry.panes.b);
    showSecond();
    if (entry?.active === "b") setActivePane("b");
  }
  noteHistory();

  idEvt("split-btn", "click", () => setSplit(!state.splitOpen));
  idEvt("pane-close", "click", () => setSplit(false));
  // Not elementEvt: it takes elements, not a media query.
  small.addEventListener("change", () => {
    if (applySplit()) showSecond();
    noteHistory();
  });
  wirePaneSplitHandle();
}
