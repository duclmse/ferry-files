// The eye button at the end of each password or token field: shows what's typed, or hides it again.
// Every one starts as dots, and is dots again once it's emptied or sent.
import { elementEvt } from "../utils/utils.js";

const fields = [];

function reveal(field, on) {
  const { input, button } = field;
  // Changing the type moves the caret to the start in some browsers.
  const { selectionStart: from, selectionEnd: to } = input;
  input.type = on ? "text" : "password";
  try {
    input.setSelectionRange(from, to);
  } catch {}
  button.classList.toggle("on", on);
  button.title = on ? "Hide it" : "Show it";
  button.setAttribute("aria-label", button.title);
  button.setAttribute("aria-pressed", String(on));
}

/** Every password and token as dots again. */
export function hideSecrets() {
  for (const field of fields) reveal(field, false);
}

for (const input of globalThis.document?.querySelectorAll(".secret > input") ?? []) {
  const field = { input, button: input.nextElementSibling };
  fields.push(field);
  reveal(field, false);
  // A press on it leaves the caret in the field.
  elementEvt(field.button, "mousedown", (e) => e.preventDefault());
  elementEvt(field.button, "click", () => {
    if (input.value) reveal(field, input.type === "password");
  });
  elementEvt(input, "input", () => {
    if (!input.value) reveal(field, false);
  });
  // Dots before it's sent, so a browser offers to keep it as a password.
  if (input.form) elementEvt(input.form, "submit", () => reveal(field, false));
}
