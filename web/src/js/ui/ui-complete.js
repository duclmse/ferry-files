// The search box's suggestions: fsd's and Everything's parameters from their first letters
// (`size:` from "si"), then a parameter's values (`dm:lastweek`), worked out by ferry-logic in
// Rust (../wasm/logic.js), as Ferry's palette does. Tab or a click takes one; ↑ ↓ pick; Enter
// takes the one picked, else searches as before; Escape closes the list first.
import { id, debug } from "../utils/utils.js";
import { complete } from "../wasm/logic.js";

const input = id("search-input");
const list = id("search-hints");
let shown = null;
let picked = 0;
let moved = false;

function close() {
  shown = null;
  list.classList.remove("open");
  list.replaceChildren();
}

function draw() {
  list.replaceChildren(
    ...shown.hints.map((h, i) => {
      const row = document.createElement("button");
      row.type = "button";
      row.className = "search-hint" + (i === picked ? " picked" : "");
      const word = document.createElement("span");
      word.className = "search-hint-word";
      word.textContent = h.word;
      const about = document.createElement("span");
      about.className = "search-hint-about";
      about.textContent = h.about;
      row.append(word, about);
      // Before the box loses the focus, so the click lands.
      row.addEventListener("mousedown", (e) => {
        e.preventDefault();
        take(i);
      });
      return row;
    }),
  );
  list.classList.add("open");
}

/** The suggestions for what's typed, when the caret is at its end. */
function update() {
  const text = input.value;
  if (input.selectionStart !== text.length || input.selectionEnd !== text.length) return close();
  let c = null;
  try {
    c = complete(text);
  } catch (e) {
    debug("[complete] failed", e);
  }
  if (!c) return close();
  shown = c;
  picked = 0;
  moved = false;
  draw();
}

function take(i) {
  const h = shown?.hints[i];
  if (!h) return;
  input.value = input.value.slice(0, shown.start) + h.word;
  input.setSelectionRange(input.value.length, input.value.length);
  update();
  // A parameter whose values are offered now waits for one: `size:` alone is an error to fsd.
  // Anything else is searched for, as typing it would be.
  if (!shown) input.dispatchEvent(new Event("input", { bubbles: true }));
}

input.addEventListener("input", update);
input.addEventListener("blur", close);
// Capturing, so these keys are the list's while it's open, before the box's own handling.
input.addEventListener(
  "keydown",
  (e) => {
    if (!shown) return;
    const n = shown.hints.length;
    const own = (f) => {
      e.preventDefault();
      e.stopImmediatePropagation();
      f();
    };
    if (e.key === "Tab" && !e.shiftKey) own(() => take(picked));
    else if (e.key === "ArrowDown") own(() => ((picked = (picked + 1) % n), (moved = true), draw()));
    else if (e.key === "ArrowUp") own(() => ((picked = (picked + n - 1) % n), (moved = true), draw()));
    else if (e.key === "Enter" && moved) own(() => take(picked));
    else if (e.key === "Escape") own(close);
  },
  true,
);
