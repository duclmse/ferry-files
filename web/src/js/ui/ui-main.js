import { persist, debug, id, q, qa, elementEvt, openCtx, addClass, removeClass } from "../utils/utils.js";
import { persistSearch } from "../state.js";
import { toggleSelection, isSelected } from "../files/selection.js";
import { openFolderInApp } from "./ui-input.js";
import { joinPath } from "../utils/path.js";

/** One pane's list/thumb/column keyboard navigation, context menu and row/card clicks. */
export function createMainController(pane) {
  const mainEl = pane.rootEl;

  // ─── List / thumb / column keyboard navigation
  elementEvt(mainEl, "keydown", (e) => {
    const active = document.activeElement;
    if (!active?.matches("tr[data-name], .thumb-card, .item")) return;

    const items = [...qa("tr[data-name], .thumb-card, .item", mainEl)];
    const idx = items.indexOf(active);

    if (e.key === "ArrowDown") {
      e.preventDefault();
      items[idx + 1]?.focus();
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      if (idx === 0) id("search-input")?.focus();
      else items[idx - 1]?.focus();
    } else if (e.key === "Enter") {
      e.preventDefault();
      active.click();
    } else if (e.key === " ") {
      e.preventDefault();
      const { name, path, url, size, type } = active.dataset;
      if (type !== "folder" && name) {
        const item = { name, path, url, size };
        if (name.toLowerCase().endsWith(".zip")) {
          pane.controller.archive.openZipInMain(item, pane.controller.preview.updatePreview);
        } else {
          pane.controller.preview.updatePreview(item);
        }
      }
    }
  });

  elementEvt(mainEl, "contextmenu", (e) => {
    const el = e.target.closest("tr[data-name], .thumb-card, .item");
    if (el) {
      debug("[ui] contextmenu", { pane: pane.id, props: el.dataset });
      openCtx(e, el, pane);
    }
  });

  elementEvt(mainEl, "click", (e) => {
    // Drive tile on the empty/welcome state — browse into that drive's root
    const driveBtn = e.target.closest(".welcome-drive");
    if (driveBtn) {
      debug("[ui] welcome drive → open folder", { pane: pane.id, path: driveBtn.dataset.path });
      openFolderInApp(driveBtn.dataset.path);
      return;
    }

    // Checkbox in list row — toggle selection without opening
    const selCb = e.target.closest(".sel-cb");
    if (selCb) {
      e.stopPropagation();
      const row = selCb.closest("tr[data-name]");
      if (row) {
        const { name, path, url, size, type } = row.dataset;
        toggleSelection(pane, { name, path, url, size, type });
        const sel = isSelected(pane, { name, path });
        row.classList.toggle("sel-active", sel);
        selCb.checked = sel;
      }
      return;
    }

    // Checkbox label overlay in thumb card — toggle selection without opening
    const selCheck = e.target.closest(".sel-check");
    if (selCheck) {
      e.preventDefault();
      const card = selCheck.closest(".thumb-card");
      if (card) {
        const { name, path, url, size, type } = card.dataset;
        toggleSelection(pane, { name, path, url, size, type });
        const sel = isSelected(pane, { name, path });
        card.classList.toggle("sel-active", sel);
        const cb = q(".sel-check-input", selCheck);
        if (cb) cb.checked = sel;
      }
      return;
    }

    // List row link: Ctrl/Meta+click → select; plain click → open
    const row = e.target.closest("tr[data-name]");
    if (row) {
      const { name, path, url, size, type } = row.dataset;
      if (e.ctrlKey || e.metaKey) {
        e.preventDefault();
        toggleSelection(pane, { name, path, url, size, type });
        const sel = isSelected(pane, { name, path });
        row.classList.toggle("sel-active", sel);
        const cb = q(".sel-cb", row);
        if (cb) cb.checked = sel;
        return;
      }
      if (type === "folder") {
        e.preventDefault();
        debug("[ui] list row → open folder", { pane: pane.id, name, path });
        openFolderInApp(joinPath(path, name));
        return;
      }
      e.preventDefault();
      debug("[ui] list row → preview file", { pane: pane.id, name, path });
      if (name.toLowerCase().endsWith(".zip")) {
        pane.controller.archive.openZipInMain({ name, path, url, size }, pane.controller.preview.updatePreview);
      } else {
        pane.controller.preview.updatePreview({ name, path, url, size });
      }
      return;
    }

    // Thumb card: Ctrl/Meta+click → select; plain click → open
    const card = e.target.closest(".thumb-card");
    if (card) {
      const { name, path, url, size } = card.dataset;
      if (e.ctrlKey || e.metaKey) {
        toggleSelection(pane, { name, path, url, size, type: card.dataset.type });
        const sel = isSelected(pane, { name, path });
        card.classList.toggle("sel-active", sel);
        const cb = q(".sel-check-input", card);
        if (cb) cb.checked = sel;
        return;
      }
      if (card.dataset.type === "folder") {
        debug("[ui] thumb card → open folder", { pane: pane.id, name, path });
        openFolderInApp(joinPath(path, name));
        return;
      }
      debug("[ui] thumb card → preview file", { pane: pane.id, name, path });
      if (name.toLowerCase().endsWith(".zip")) {
        pane.controller.archive.openZipInMain({ name, path, url, size }, pane.controller.preview.updatePreview);
      } else {
        pane.controller.preview.updatePreview({ name, path, url, size });
      }
      return;
    }

    // Stack header collapse/expand
    const stackHdr = e.target.closest(".stack-header[data-group]");
    if (stackHdr) {
      const key = stackHdr.dataset.group;
      const body = stackHdr.nextElementSibling;
      pane.stackCollapsed[key] = !pane.stackCollapsed[key];
      debug("[ui] stack header toggle", { pane: pane.id, group: key, collapsed: pane.stackCollapsed[key] });
      persist("stackCollapsed", pane.stackCollapsed);
      if (pane.stackCollapsed[key]) {
        addClass(stackHdr, "collapsed");
        addClass(body, "collapsed");
        body.style.maxHeight = "0px";
      } else {
        removeClass(stackHdr, "collapsed");
        removeClass(body, "collapsed");
        body.style.maxHeight = `${Math.ceil(qa(".thumb-card", body).length / 3) * 220 + 60}px`;
      }
      return;
    }

    // Table header sort
    const th = e.target.closest("th[data-col]");
    if (th) {
      const col = th.dataset.col;
      if (pane.search.sort === col) {
        pane.search.asc = !pane.search.asc;
      } else {
        pane.search.asc = true;
        pane.search.sort = col;
      }
      debug("[ui] list header sort", { pane: pane.id, col, asc: pane.search.asc });
      persistSearch(pane);
      pane.controller.search.updateUrl();
      pane.controller.search.doSearch();
    }
  });

  return {};
}
