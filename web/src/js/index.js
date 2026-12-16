import { debug, elementEvt, id } from "./utils/utils.js";
import "./files/download.js";
import "./files/actions.js";
import "./ui/ui.js";
import { signIn } from "./server/sign-in.js";
import { followChanges } from "./server/live.js";
import { initTerminal } from "./terminal.js";
import { goToEntry, initPanes } from "./panes.js";

// Nothing is shown or asked of fsd until it takes this browser's sign-in.
await signIn();

// Builds both panes and shows each where it was: after a reload as the history entry says, else by
// the URL (the left one) and where it was last (the right one).
initPanes(history.state);
initTerminal();

elementEvt(id("activity-search"), "click", () => {
  const input = id("search-input");
  input.focus();
  input.select();
});

// ─── Browser back/forward: an entry holds both panes' places
elementEvt(globalThis, "popstate", (e) => {
  debug("[index] popstate", e.state);
  goToEntry(e.state ?? undefined);
});

// Folders shown follow their changes.
followChanges();
