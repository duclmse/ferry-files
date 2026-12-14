import { state } from "./state.js";
import { debug, elementEvt, id, idEvt, toggleClass, removeClass } from "./utils/utils.js";
import "./files/download.js";
import "./files/actions.js";
import { createEmptyCol, initColResizing, navigateColToPath } from "./view/finder.js";
import { addressPath, renderAddress } from "./view/address.js";
import { parentOf } from "./utils/path.js";
import { updateSortMenu, setViewButtons, initFilterUI, readUrlParams, openFolderInApp, goHome } from "./ui/ui.js";
import { initPreviewResizing } from "./preview/preview.js";
import { doSearch } from "./search.js";
import { signIn } from "./server/sign-in.js";
import { followChanges } from "./server/live.js";
import { initTerminal } from "./terminal.js";

// Nothing is shown or asked of fsd until it takes this browser's sign-in.
await signIn();

// Apply persisted UI state to controls
initAddressBar();
initColResizing();
initPreviewResizing();
updateSortMenu();
setViewButtons(state.view);
initFilterUI();
initTerminal();

// Show initial address bar state for non-col views
if (state.view !== "col") renderAddress(state.search.query);

// ─── Browser back/forward
elementEvt(globalThis, "popstate", () => {
  const path = readUrlParams();
  debug('[index] popstate', { path, query: state.search.query });
  if (path) {
    openFolderInApp(path);
  } else {
    doSearch();
  }
});

// ─── Initialize from URL parameters (or trigger search if query was in URL)
const initPath = readUrlParams();
debug('[index] init', { view: state.view, query: state.search.query, initPath });
if (initPath) {
  state.finder.cols = [createEmptyCol()];
  await openFolderInApp(initPath);
} else {
  // Always run doSearch(), even with no query — its empty-state branches render the
  // dynamic welcome view (which replaces the static placeholder baked into index.html,
  // and is what shows the probed drives list) and correctly handle a persisted col view.
  doSearch();
}

function initAddressBar() {
  const editBtn   = id('addr-edit');
  const pathInput = id('path-input');
  const bc        = id('address-bc');

  // Back and forward are the browser's: each folder and search is in its history (updateUrl).
  idEvt('addr-back', 'click', () => history.back());
  idEvt('addr-forward', 'click', () => history.forward());
  idEvt('addr-up', 'click', () => {
    const from = addressPath();
    if (!from) return;
    const up = parentOf(from);
    debug('[column] up', { from, up });
    if (!up) goHome();
    else if (state.view === 'col') navigateColToPath(up);
    else openFolderInApp(up);
  });
  idEvt('activity-search', 'click', () => {
    const input = id('search-input');
    input.focus();
    input.select();
  });

  // Delegated breadcrumb clicks — open path in current view (folder navigation, not search)
  idEvt('address-bc', 'click', (e) => {
    const btn = e.target.closest('.crumb[data-nav-path]');
    if (!btn) return;
    const target = btn.dataset.navPath; // "" = root

    debug('[column] breadcrumb click', { target: target || '(root)', view: state.view });

    if (!target) {
      goHome();
      return;
    }

    if (state.view === 'col') navigateColToPath(target);
    else openFolderInApp(target); // list/thumb/stack: navigate to folder (switches to col view)
  });

  elementEvt(editBtn, 'click', () => {
    const open = toggleClass(pathInput, 'visible');
    debug('[column] addr-edit click', { open, currentValue: pathInput.value });
    bc.style.display = open ? 'none' : '';
    if (open) { pathInput.focus(); pathInput.select(); }
  });

  elementEvt(pathInput, 'keydown', (e) => {
    if (e.key === 'Enter') {
      const typed = pathInput.value.trim();
      debug('[column] path-input Enter', { typed, view: state.view });
      removeClass(pathInput, 'visible');
      bc.style.display = '';
      if (!typed) return;
      if (state.view === 'col') navigateColToPath(typed);
      else openFolderInApp(typed);
    }
    if (e.key === 'Escape') {
      debug('[column] path-input Escape');
      removeClass(pathInput, 'visible');
      bc.style.display = '';
    }
  });
}

// Folders shown follow their changes.
followChanges();
