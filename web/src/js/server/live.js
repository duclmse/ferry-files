// Following fsd's file changes (`/events`, its `applied` notices) to show a folder again when
// something changes in it, as Ferry's panes do (`fsd::follow`). Read with fetch rather than
// EventSource, which can't send the token.
import { debug } from "../utils/utils.js";
import { base, fsdHeaders } from "./server.js";
import { shownPanes } from "../state.js";

/** Refreshes whichever pane(s) are showing a folder `changed(path)` holds for — a file change
 *  could land in either pane's folder, not just the active one. */
function refreshShown(changed) {
  for (const pane of shownPanes()) pane.controller.search.refreshShown(changed);
}

// The most folders a notice names (fs-protocol's NOTICE_FOLDERS): one naming that many may have
// left some out.
const NOTICE_FOLDERS = 32;

/** A folder's path to compare with another: no trailing separator, and no case on Windows. */
function folderKey(path) {
  let p = String(path ?? "");
  if (p.length > 1) p = p.replace(/[\\/]+$/, "") || p.slice(0, 1);
  return p.includes("\\") || /^[a-z]:/i.test(p) ? p.toLowerCase() : p;
}

let _changed = new Set();
let _all = false;
let _timer = null;

function changed(folders, all) {
  if (all) _all = true;
  for (const f of folders) _changed.add(folderKey(f));
  // Changes come in bursts (a copy, a build): shown again once they settle a little.
  clearTimeout(_timer);
  _timer = setTimeout(() => {
    const set = _changed;
    const every = _all;
    _changed = new Set();
    _all = false;
    debug("[live] refresh", { every, folders: [...set] });
    refreshShown((path) => every || set.has(folderKey(path)));
  }, 400);
}

function onNotice(n) {
  if (n.kind === "lagged") changed([], true);
  else if (n.kind === "applied") changed(n.folders ?? [], (n.folders?.length ?? 0) >= NOTICE_FOLDERS);
}

/** Follows fsd's changes from now on, connecting again after it drops. */
export async function followChanges() {
  let wait = 2000;
  let again = false;
  for (;;) {
    try {
      const res = await fetch(`${base()}/events?kinds=applied`, { headers: fsdHeaders() });
      if (!res.ok || !res.body) throw new Error(`HTTP ${res.status}`);
      wait = 2000;
      // What was missed while not connected.
      if (again) changed([], true);
      again = true;
      const reader = res.body.pipeThrough(new TextDecoderStream()).getReader();
      let buf = "";
      for (;;) {
        const { value, done } = await reader.read();
        if (done) break;
        buf += value;
        let end;
        while ((end = buf.search(/\r?\n\r?\n/)) >= 0) {
          const block = buf.slice(0, end);
          buf = buf.slice(end).replace(/^\r?\n\r?\n/, "");
          const data = block
            .split(/\r?\n/)
            .filter((l) => l.startsWith("data:"))
            .map((l) => l.slice(5).replace(/^ /, ""))
            .join("\n");
          if (!data) continue;
          try {
            onNotice(JSON.parse(data));
          } catch {}
        }
      }
    } catch (e) {
      debug("[live] events stopped", { error: e.message });
    }
    await new Promise((r) => setTimeout(r, wait));
    wait = Math.min(wait * 2, 30000);
  }
}
