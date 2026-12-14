// A shell on fsd's computer (fsd's api/terminal.rs), in a panel under the files. Hiding the panel
// keeps the shell; closing it ends it.
import { FitAddon } from "@xterm/addon-fit";
import { Terminal } from "@xterm/xterm";
import { base, fsdJson } from "./server/server.js";
import { debug, elementEvt, id, idEvt, load, persist } from "./utils/utils.js";
import { addressPath } from "./view/address.js";

const MIN_HEIGHT = 100;
// Under fsd's limit on a message, which a large paste can pass.
const CHUNK = 64 * 1024;

const _panel = id("terminal");
const _screen = id("terminal-screen");
const _encoder = new TextEncoder();
const _mac = /Mac|iPhone|iPad/.test(navigator.platform);

let _term = null;
let _fit = null;
let _socket = null;
// Counts the shells started: what comes for an earlier one is dropped.
let _run = 0;

const shown = () => !_panel.hidden;

function theme() {
  const css = getComputedStyle(document.documentElement);
  const v = (name) => css.getPropertyValue(name).trim();
  return {
    background: v("--bg"),
    foreground: v("--text"),
    cursor: v("--text"),
    cursorAccent: v("--bg"),
    selectionBackground: `${v("--accent")}59`,
  };
}

const isToggle = (e) => e.code === "Backquote" && e.ctrlKey && !e.altKey && !e.metaKey && !e.shiftKey;

function onKey(e) {
  if (isToggle(e)) {
    if (e.type === "keydown") {
      e.preventDefault();
      toggle();
    }
    return false;
  }
  // Left to the browser, which copies and pastes; on a Mac that is ⌘'s. Ctrl+C with nothing
  // selected interrupts, as in any terminal.
  if (_mac || !e.ctrlKey || e.altKey || e.metaKey) return true;
  if (e.code === "KeyV") return false;
  if (e.code === "KeyC" && _term.hasSelection()) {
    if (e.type === "keydown") setTimeout(() => _term.clearSelection());
    return false;
  }
  return true;
}

function send(bytes) {
  if (_socket?.readyState !== WebSocket.OPEN) return;
  for (let i = 0; i < bytes.length; i += CHUNK) _socket.send(bytes.subarray(i, i + CHUNK));
}

function create() {
  _term = new Terminal({
    fontFamily: getComputedStyle(document.documentElement).getPropertyValue("--font"),
    fontSize: 13,
    cursorBlink: true,
    scrollback: 5000,
    // The programs' own colours stay readable on the light page too.
    minimumContrastRatio: 4.5,
    theme: theme(),
  });
  _fit = new FitAddon();
  _term.loadAddon(_fit);
  _term.attachCustomKeyEventHandler(onKey);
  _term.open(_screen);
  _term.onData((text) => {
    if (_socket) send(_encoder.encode(text));
    else if (text === "\r") start();
  });
  _term.onBinary((text) => send(Uint8Array.from(text, (c) => c.charCodeAt(0))));
  _term.onResize(({ rows, cols }) => {
    if (_socket?.readyState === WebSocket.OPEN) _socket.send(JSON.stringify({ rows, cols }));
  });
  new ResizeObserver(() => shown() && _fit.fit()).observe(_screen);
  const recolour = () => {
    _term.options.theme = theme();
  };
  new MutationObserver(recolour).observe(document.documentElement, { attributeFilter: ["data-theme"] });
  matchMedia("(prefers-color-scheme: light)").addEventListener("change", recolour);
}

/** A line of the page's own in the terminal, under what the shell left. */
function say(text) {
  _term.write(`\x1b[0m\x1b[?25h\r\n${text}\r\n`);
}

function hangUp() {
  _run++;
  _socket?.close();
  _socket = null;
}

async function start() {
  hangUp();
  const run = _run;
  _term.reset();
  _fit.fit();
  const size = { rows: _term.rows, cols: _term.cols };
  const dir = addressPath() || null;
  let ticket;
  try {
    ({ ticket } = await fsdJson("/terminal", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ dir, ...size }),
    }));
  } catch (e) {
    if (run === _run) say(`Can't open a terminal: ${e.message}\r\n\r\nPress Enter to try again.`);
    return;
  }
  if (run !== _run) return;

  const url = new URL(`${base()}/terminal/ws`, location.href);
  url.protocol = url.protocol === "https:" ? "wss:" : "ws:";
  url.searchParams.set("ticket", ticket);
  const socket = new WebSocket(url);
  socket.binaryType = "arraybuffer";
  _socket = socket;
  let why = "The connection to fsd ended.";
  socket.addEventListener("open", () => {
    debug("[terminal] open", { dir });
    // It may have been resized since it was asked for.
    if (run === _run) socket.send(JSON.stringify({ rows: _term.rows, cols: _term.cols }));
  });
  socket.addEventListener("message", (e) => {
    if (run !== _run) return;
    if (typeof e.data !== "string") {
      _term.write(new Uint8Array(e.data));
      return;
    }
    const said = JSON.parse(e.data);
    if (said.error) why = `fsd ${said.error}.`;
    else if ("exit" in said) why = said.exit ? `The shell ended with code ${said.exit}.` : "The shell ended.";
  });
  socket.addEventListener("close", () => {
    if (run !== _run) return;
    _socket = null;
    say(`${why} Press Enter for a new one.`);
  });
}

function setHeight(px) {
  const most = Math.max(MIN_HEIGHT, id("main").clientHeight * 0.8);
  const height = Math.round(Math.min(Math.max(px, MIN_HEIGHT), most));
  _panel.style.height = `${height}px`;
  return height;
}

function setShown(on) {
  _panel.hidden = !on;
  id("terminal-btn").classList.toggle("active", on);
  if (!on) {
    _term?.blur();
    return;
  }
  setHeight(load("terminalHeight", 280));
  if (_term) _fit.fit();
  else create();
  _term.focus();
}

function toggle() {
  const on = !shown();
  setShown(on);
  if (on && !_socket) start();
}

function close() {
  hangUp();
  setShown(false);
}

function initResizing() {
  const grip = id("terminal-grip");
  elementEvt(grip, "pointerdown", (e) => {
    e.preventDefault();
    grip.setPointerCapture(e.pointerId);
    const bottom = _panel.getBoundingClientRect().bottom;
    const move = (m) => persist("terminalHeight", setHeight(bottom - m.clientY));
    grip.addEventListener("pointermove", move);
    grip.addEventListener("lostpointercapture", () => grip.removeEventListener("pointermove", move), { once: true });
  });
}

export function initTerminal() {
  idEvt("terminal-btn", "click", toggle);
  idEvt("terminal-restart", "click", () => {
    start();
    _term.focus();
  });
  idEvt("terminal-close", "click", close);
  // What is typed or pasted here is the shell's: the page's keys (1 to 4, /, Esc) stay out of it.
  for (const event of ["keydown", "copy", "cut", "paste"]) elementEvt(_panel, event, (e) => e.stopPropagation());
  elementEvt(document, "keydown", (e) => {
    if (!isToggle(e)) return;
    e.preventDefault();
    toggle();
  });
  elementEvt(globalThis, "fsd-signed-out", close);
  initResizing();
}
