import { id, qa, elementEvt, removeClass } from "../utils/utils.js";
import { activePane } from "../state.js";
import { doSearch } from "../search.js";
import { openFolderInApp } from "./ui-input.js";
import { initSidebar } from "../sidebar.js";
import { closeSearchTypeDrop } from "./ui-filter.js";
import "./ui-complete.js";
import "./ui-overlays.js";
import "./ui-settings.js";

export { readUrlParams, openFolderInApp, showPlace, goToPlace, goHome, syncSearchBox } from "./ui-input.js";
export { initFilterUI, closeSearchTypeDrop, setFilter } from "./ui-filter.js";

const ctxMenu = id("ctx-menu");
const searchInput = id("search-input");
const searchClear = id("search-clear");

// Close all dropdowns and ctx menu on any document click
elementEvt(document, "click", () => {
  closeSearchTypeDrop();
  qa(".sort-menu-drop.open").forEach((el) => removeClass(el, "open"));
  qa(".col-chooser-drop.open").forEach((el) => removeClass(el, "open"));
  qa(".view-composite-drop.open").forEach((el) => removeClass(el, "open"));
  qa(".view-composite-btn.drop-open").forEach((el) => removeClass(el, "drop-open"));
  ctxMenu.classList.remove("open");
});

initSidebar({
  doSearch: (...args) => activePane().controller.search.doSearch(...args),
  updateUrl: () => activePane().controller.search.updateUrl(),
  openFolderInApp,
  searchInput,
  searchClear,
});
