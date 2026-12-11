import { escHtml } from "../utils/xml.js";
import { id, idRemoveClass, removeClass } from "../utils/dom.js";
import { html } from "../utils/html.js";
import { state } from "../state.js";
import { crumbs as pathCrumbs } from "../utils/path.js";

const _editBtn = id("addr-edit");
const _pathInput = id("path-input");
const _bc = id("address-bc");

// The folder the address shows, which Up leaves: "" for a search or home.
let _shown = "";

/** The folder the address bar shows ("" for a search or home). */
export function addressPath() {
  return _shown;
}

function _showing(path) {
  _shown = path || "";
  const up = id("addr-up");
  if (up) up.disabled = !_shown;
}

// ─── HTML builder ─────────────────────────────────────────────────────────────

function _buildFolderBreadcrumb(currentPath) {
  if (!currentPath) {
    return html`<span class="crumb active"> 🔍 ${escHtml(state.search.query || "Browse")} </span>`;
  }
  const crumbs = [{ label: "⌂", path: "" }, ...pathCrumbs(currentPath).map((c) => ({ label: c.name, path: c.path }))];
  return crumbs
    .map((c, i) => {
      const isLast = i === crumbs.length - 1;
      return html`<button
        class="crumb${isLast ? " active" : ""}"
        data-nav-path="${escHtml(c.path)}"
      >
        ${escHtml(c.label)}
      </button>`;
    })
    .join(html`<span class="crumb-sep">&gt;</span>`);
}

// ─── Public render functions ──────────────────────────────────────────────────

export function renderAddress(query) {
  if (!_bc) return;
  _bc.style.display = "";
  _bc.innerHTML = query ? html`<span class="crumb active">🔍 ${escHtml(query)}</span>` : "";
  _showing("");
  id("address-bar")?.classList.remove("in-folder");
  idRemoveClass("path-input", "visible");
  if (_editBtn) _editBtn.style.display = "none";
}

export function renderFolderAddress(folderPath) {
  if (!_bc) return;
  _bc.style.display = "";
  _bc.innerHTML = _buildFolderBreadcrumb(folderPath);
  _showing(folderPath);
  id("address-bar")?.classList.toggle("in-folder", !!folderPath);
  if (_pathInput) {
    _pathInput.value = folderPath;
    removeClass(_pathInput, "visible");
  }
  if (_editBtn) _editBtn.style.display = "";
}

// Called from renderColView in finder.js — updates address bar inline with the col view
export function updateColViewAddress(currentPath) {
  if (_bc) {
    _bc.style.display = "";
    _bc.innerHTML = _buildFolderBreadcrumb(currentPath);
  }
  _showing(currentPath);
  id("address-bar")?.classList.toggle("in-folder", !!currentPath);
  if (_pathInput) _pathInput.value = currentPath || "";
  if (_editBtn) _editBtn.style.display = "";
}
