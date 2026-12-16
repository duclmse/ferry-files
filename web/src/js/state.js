import { load, persist } from "./utils/utils.js";
import { Trail } from "./trail.js";

// Served by fsd, the page talks to where it came from. Opened as a file, or from Vite's dev
// server, it starts at fsd's usual local address (its `rest_port`) until Settings says.
function _defaultServerUrl() {
  const { protocol, origin } = window.location;
  if (protocol === "file:" || import.meta.env?.DEV) return "http://localhost:7700";
  return origin;
}

const _s = load("search", {});

/** A pane's own folder, search, view and selection — everything that's independent per pane. */
function makePane(id) {
  return {
    id, // "a" | "b"
    rootEl: null, // this pane's DOM root, set by panes.js once it's mounted
    previewEl: null, // this pane's own preview-pane root, set by panes.js
    trail: new Trail(), // where it has been, for its own Back and Forward
    ctxTarget: null,
    search: {
      query: "",
      sort: _s.sort ?? "name",
      asc: _s.asc ?? true,
      filter: _s.filter ?? "all",
      // "any", or a word both servers know: size:tiny…gigantic, dm:today…lastyear (query.js).
      size: _s.size ?? "any",
      date: _s.date ?? "any",
      regex: _s.regex ?? false,
      caseSensitive: _s.caseSensitive ?? false,
      wholeWord: _s.wholeWord ?? false,
      folderPath: null,
    },
    results: {
      items: [],
      total: 0,
      loading: false,
    },
    view: load("view", "list"),
    finder: { cols: [], _lastQuery: null, colWidths: [] },
    stackCollapsed: load("stackCollapsed", {}),
    listCols: load("listCols", { path: true, size: true, date: true }),
    selection: new Map(), // itemKey → item
    addressShown: "", // the folder the address bar shows ("" for a search or home)
    listingCache: null, // fetch.js's last-listed folder, kept per pane so two panes don't thrash it
    selected: null, // the item shown in this pane's own preview pane
    _previewLoading: false,
    _previewError: null,
    epubBook: null, // the one open epub, if any (preview-epub.js)
    textEditorView: null, // the one open CodeMirror editor, if any (preview.js)
    controller: null, // filled in by panes.js: { search, address, finder, preview, terminal }
  };
}

export const state = {
  serverUrl: load("serverUrl", _defaultServerUrl()),
  // fsd's bearer token, for what changes files (and for all of it, when fsd's auth_mode is "all").
  token: load("token", ""),
  showHidden: load("showHidden", false),
  // How fsd takes a sign-in, from its /health (`sign-in.js`), and whether it answered.
  fsdSignIn: null,
  fsdUp: false,
  drives: null, // null = not yet probed; array once probeDrives() resolves (see fetch.js)

  splitOpen: load("splitOpen", false),
  // Always a valid pane id — activePane() must never return undefined, since an event can reach
  // a handler before panes.js's initPanes() has finished (e.g. a browser-restored form value
  // firing a synthetic "input" event on reload).
  activePaneId: "a",
  panes: [makePane("a"), makePane("b")],
};

/** The pane that keyboard shortcuts, drag-drop uploads and the shared chrome (search box, kind/
 *  size/date filter, browser URL) act on. */
export function activePane() {
  return state.panes.find((p) => p.id === state.activePaneId);
}

export function paneById(id) {
  return state.panes.find((p) => p.id === id);
}

/** The panes on the page: both when it's split. */
export function shownPanes() {
  return state.panes.filter((p) => p.rootEl && !p.rootEl.hidden);
}

export function persistSearch(pane = activePane()) {
  const { sort, asc, filter, size, date, regex, caseSensitive, wholeWord } = pane.search;
  persist("search", { sort, asc, filter, size, date, regex, caseSensitive, wholeWord });
}
