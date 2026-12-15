import { escHtml } from "../utils/xml.js";
import { q, elementEvt, removeClass, toggleClass } from "../utils/dom.js";
import { html } from "../utils/html.js";
import { crumbs as pathCrumbs, parentOf } from "../utils/path.js";
import { debug } from "../utils/utils.js";
import { goHome, openFolderInApp } from "../ui/ui-input.js";

function _buildFolderBreadcrumb(pane, currentPath) {
  if (!currentPath) {
    return html`<span class="crumb active"> 🔍 ${escHtml(pane.search.query || "Browse")} </span>`;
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

/** One pane's address bar: its breadcrumb, path-input, Up/Back/Forward and Up state. */
export function createAddressController(pane) {
  const _editBtn = q(".addr-edit-btn", pane.rootEl);
  const _pathInput = q(".path-input", pane.rootEl);
  const _bc = q(".breadcrumb", pane.rootEl);
  const _addrUp = q(".addr-up", pane.rootEl);
  const _addrBar = q(".address-bar", pane.rootEl);

  function addressPath() {
    return pane.addressShown;
  }

  function _showing(path) {
    pane.addressShown = path || "";
    if (_addrUp) _addrUp.disabled = !pane.addressShown;
  }

  function renderAddress(query) {
    if (!_bc) return;
    _bc.style.display = "";
    _bc.innerHTML = query ? html`<span class="crumb active">🔍 ${escHtml(query)}</span>` : "";
    _showing("");
    _addrBar?.classList.remove("in-folder");
    removeClass(_pathInput, "visible");
    if (_editBtn) _editBtn.style.display = "none";
  }

  function renderFolderAddress(folderPath) {
    if (!_bc) return;
    _bc.style.display = "";
    _bc.innerHTML = _buildFolderBreadcrumb(pane, folderPath);
    _showing(folderPath);
    _addrBar?.classList.toggle("in-folder", !!folderPath);
    if (_pathInput) {
      _pathInput.value = folderPath;
      removeClass(_pathInput, "visible");
    }
    if (_editBtn) _editBtn.style.display = "";
  }

  // Called from renderColView in finder.js — updates address bar inline with the col view
  function updateColViewAddress(currentPath) {
    if (_bc) {
      _bc.style.display = "";
      _bc.innerHTML = _buildFolderBreadcrumb(pane, currentPath);
    }
    _showing(currentPath);
    _addrBar?.classList.toggle("in-folder", !!currentPath);
    if (_pathInput) _pathInput.value = currentPath || "";
    if (_editBtn) _editBtn.style.display = "";
  }

  // ─── Navigation: Back/Forward/Up, breadcrumb clicks, path-input ──────────────
  // A click here fires this pane's capture-phase mousedown first (panes.js), so the shared
  // `openFolderInApp`/`goHome` (which act on whichever pane is active) already target this pane.

  elementEvt(q(".addr-back", pane.rootEl), "click", () => history.back());
  elementEvt(q(".addr-forward", pane.rootEl), "click", () => history.forward());

  elementEvt(_addrUp, "click", () => {
    const from = addressPath();
    if (!from) return;
    const up = parentOf(from);
    debug("[column] up", { pane: pane.id, from, up });
    if (!up) goHome();
    else if (pane.view === "col") pane.controller.finder.navigateColToPath(up);
    else openFolderInApp(up);
  });

  elementEvt(_bc, "click", (e) => {
    const btn = e.target.closest(".crumb[data-nav-path]");
    if (!btn) return;
    const target = btn.dataset.navPath; // "" = root
    debug("[column] breadcrumb click", { pane: pane.id, target: target || "(root)", view: pane.view });
    if (!target) {
      goHome();
      return;
    }
    if (pane.view === "col") pane.controller.finder.navigateColToPath(target);
    else openFolderInApp(target); // list/thumb/stack: navigate to folder (switches to col view)
  });

  elementEvt(_editBtn, "click", () => {
    const open = toggleClass(_pathInput, "visible");
    debug("[column] addr-edit click", { pane: pane.id, open, currentValue: _pathInput.value });
    _bc.style.display = open ? "none" : "";
    if (open) {
      _pathInput.focus();
      _pathInput.select();
    }
  });

  elementEvt(_pathInput, "keydown", (e) => {
    if (e.key === "Enter") {
      const typed = _pathInput.value.trim();
      debug("[column] path-input Enter", { pane: pane.id, typed, view: pane.view });
      removeClass(_pathInput, "visible");
      _bc.style.display = "";
      if (!typed) return;
      if (pane.view === "col") pane.controller.finder.navigateColToPath(typed);
      else openFolderInApp(typed);
    }
    if (e.key === "Escape") {
      debug("[column] path-input Escape", { pane: pane.id });
      removeClass(_pathInput, "visible");
      _bc.style.display = "";
    }
  });

  return { addressPath, renderAddress, renderFolderAddress, updateColViewAddress };
}
