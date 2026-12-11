import { id, addClass, removeClass, toggleClass } from "./dom.js";

let _toastTimer;
export function showToast(msg) {
  const el = id("toast");
  if (!el) return;
  el.textContent = msg;
  addClass(el, "show");
  clearTimeout(_toastTimer);
  _toastTimer = setTimeout(() => removeClass(el, "show"), 3000);
}

// state is passed by the caller so this module stays free of state.js imports.
// isZip is passed by the caller to avoid importing filetype detection here.
export function openCtx(e, el, state, isZip = false) {
  e.preventDefault();
  const isFolder = el.dataset.type === "folder";
  if (state)
    state.ctxTarget = {
      name: el.dataset.name,
      path: el.dataset.path,
      url:  el.dataset.url,
      type: el.dataset.type,
    };
  const menu = id("ctx-menu");
  if (!menu) return;
  toggleClass(menu, "for-folder", isFolder);
  toggleClass(menu, "for-zip", !isFolder && isZip);
  toggleClass(menu, "for-root", isFolder && state?.view === "col");
  addClass(menu, "open");
  // Placed once open, by its height then: which items it shows depends on what was clicked.
  menu.style.left = Math.max(0, Math.min(e.clientX, window.innerWidth - menu.offsetWidth - 4)) + "px";
  menu.style.top = Math.max(0, Math.min(e.clientY, window.innerHeight - menu.offsetHeight - 4)) + "px";
}
