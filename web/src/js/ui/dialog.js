// The page's own questions, in place of the browser's prompt and confirm: those stop the page
// (live updates, progress) while they're open, can't say which answer destroys something, and a
// browser may offer to silence a page that asks often.
import { elementEvt, id } from "../utils/utils.js";

const el = {
  overlay: id("ask-overlay"),
  title: id("ask-title"),
  text: id("ask-text"),
  input: id("ask-input"),
  error: id("ask-error"),
  ok: id("ask-ok"),
  cancel: id("ask-cancel"),
};

/** The question open now: what answers it and how its typing is checked. */
let open = null;

/** Whether one of these questions is open, so the list's keys leave it alone. */
export const dialogOpen = () => open !== null;

function ask({ title, text = "", value = null, ok = "OK", cancel = "Cancel", danger = false, check = null, selectTo }) {
  // Without its markup nothing is asked, and nothing done: the answer is no.
  if (!el.overlay) return Promise.resolve(null);
  open?.finish(null);
  el.title.textContent = title;
  el.text.textContent = text;
  el.text.hidden = !text;
  el.ok.textContent = ok;
  el.cancel.textContent = cancel;
  el.ok.classList.toggle("danger", danger);
  el.input.hidden = value === null;
  el.error.textContent = "";
  const before = document.activeElement;
  el.overlay.classList.add("open");
  if (value !== null) {
    el.input.value = value;
    el.input.focus();
    el.input.setSelectionRange(0, selectTo ?? value.length);
  } else {
    // A question that destroys something starts on Cancel, so Enter alone doesn't.
    (danger ? el.cancel : el.ok).focus();
  }
  return new Promise((resolve) => {
    open = {
      check,
      finish(answer) {
        open = null;
        el.overlay.classList.remove("open");
        if (before?.isConnected) before.focus?.();
        resolve(answer);
      },
    };
  });
}

function accept() {
  if (!open) return;
  if (el.input.hidden) return open.finish(true);
  const value = el.input.value.trim();
  const wrong = open.check?.(value);
  if (wrong) {
    el.error.textContent = wrong;
    el.input.focus();
    return;
  }
  open.finish(value);
}

/**
 * Asks for a line of text; what was typed (trimmed), or null when cancelled. `check` names what's
 * wrong with an answer, which is said under the field rather than taken; `selectTo` selects the
 * start only (a name without its extension).
 */
export function askText(title, { text = "", value = "", ok = "OK", check = null, selectTo } = {}) {
  return ask({ title, text, value, ok, check, selectTo });
}

/** Asks yes or no: true for `ok`. `danger` marks `ok` as one that destroys something. */
export async function askYes(title, { text = "", ok = "OK", cancel = "Cancel", danger = false } = {}) {
  return (await ask({ title, text, ok, cancel, danger })) === true;
}

if (el.overlay) {
  elementEvt(el.overlay, "click", (e) => {
    if (e.target === el.overlay) open?.finish(null);
  });
  elementEvt(el.overlay, "keydown", (e) => {
    // The page's own keys (/ to search, Escape closing other things) stay out while it's open.
    e.stopPropagation();
    if (e.key === "Escape") {
      e.preventDefault();
      open?.finish(null);
    } else if (e.key === "Enter") {
      // On Cancel, Enter cancels: a question that destroys something starts there.
      e.preventDefault();
      if (e.target === el.cancel) open?.finish(null);
      else accept();
    } else if (e.key === "Tab") {
      // Focus stays in the dialog.
      const stops = [el.input, el.cancel, el.ok].filter((x) => !x.hidden);
      const at = stops.indexOf(document.activeElement);
      e.preventDefault();
      stops[(at + (e.shiftKey ? stops.length - 1 : 1)) % stops.length].focus();
    }
  });
  elementEvt(el.input, "input", () => (el.error.textContent = ""));
  elementEvt(el.ok, "click", accept);
  elementEvt(el.cancel, "click", () => open?.finish(null));
}
