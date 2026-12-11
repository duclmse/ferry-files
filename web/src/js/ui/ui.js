import { id, elementEvt, idRemoveClass } from "../utils/utils.js";
import { state } from "../state.js";
import { doSearch } from "../search.js";
import { initSidebar } from "../sidebar.js";
import { closeSearchTypeDrop } from "./ui-filter.js";
import { openFolderInApp } from "./ui-input.js";
import "./ui-complete.js";
import "./ui-main.js";
import "./ui-overlays.js";
import "./ui-settings.js";

export { updateSortMenu, setViewButtons } from "./ui-view.js";
export { initFilterUI, closeSearchTypeDrop, setFilter } from "./ui-filter.js";
export { readUrlParams, openFolderInApp, goHome } from "./ui-input.js";

const ctxMenu = id("ctx-menu");
const searchInput = id("search-input");
const searchClear = id("search-clear");

// Close all dropdowns and ctx menu on any document click
elementEvt(document, "click", () => {
  closeSearchTypeDrop();
  idRemoveClass("sort-menu-drop", "open");
  idRemoveClass("col-chooser-drop", "open");
  idRemoveClass("view-composite-drop", "open");
  idRemoveClass("view-composite-btn", "drop-open");
  ctxMenu.classList.remove("open");
});

initSidebar({ doSearch, openFolderInApp, searchInput, searchClear, state });
