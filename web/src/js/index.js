import { activePane } from "./state.js";
import { debug, elementEvt, id } from "./utils/utils.js";
import "./files/download.js";
import "./files/actions.js";
import { createEmptyCol } from "./view/finder.js";
import { readUrlParams, openFolderInApp } from "./ui/ui.js";
import { doSearch } from "./search.js";
import { signIn } from "./server/sign-in.js";
import { followChanges } from "./server/live.js";
import { initTerminal } from "./terminal.js";
import { initPanes } from "./panes.js";

// Nothing is shown or asked of fsd until it takes this browser's sign-in.
await signIn();

// Builds both panes' controllers (search/address/finder/view/main/preview/terminal), mounts pane
// A onto the existing single-pane DOM, and leaves pane B unmounted until the split is opened.
initPanes();
initTerminal();

elementEvt(id("activity-search"), "click", () => {
  const input = id("search-input");
  input.focus();
  input.select();
});

// Show initial address bar state for non-col views
if (activePane().view !== "col") activePane().controller.address.renderAddress(activePane().search.query);

// ─── Browser back/forward — only the active pane's history
elementEvt(globalThis, "popstate", () => {
  const path = readUrlParams();
  debug("[index] popstate", { path, query: activePane().search.query });
  if (path) {
    openFolderInApp(path);
  } else {
    doSearch();
  }
});

// ─── Initialize from URL parameters (or trigger search if query was in URL)
const initPath = readUrlParams();
debug("[index] init", { view: activePane().view, query: activePane().search.query, initPath });
if (initPath) {
  activePane().finder.cols = [createEmptyCol()];
  await openFolderInApp(initPath);
} else {
  // Always run doSearch(), even with no query — its empty-state branches render the
  // dynamic welcome view (which replaces the static placeholder baked into index.html,
  // and is what shows the probed drives list) and correctly handle a persisted col view.
  doSearch();
}

// Folders shown follow their changes.
followChanges();
