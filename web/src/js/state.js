import { load, persist } from "./utils/utils.js";

// Served by fsd (or any web server), the page talks to where it came from. Opened as a file, or
// from Vite's dev server, it starts at Everything's usual local address until Settings says.
function _defaultServerUrl() {
  const { protocol, origin } = window.location;
  if (protocol === "file:" || import.meta.env?.DEV) return "http://localhost:88";
  return origin;
}

const _s = load("search", {});

export const state = {
  serverUrl: load("serverUrl", _defaultServerUrl()),
  // "auto" (found by asking the address), "fsd" or "everything".
  serverType: load("serverType", "auto"),
  detectedType: load("detectedType", null),
  // fsd's bearer token, for what changes files (and everything, when fsd asks it for all).
  token: load("token", ""),
  showHidden: load("showHidden", false),
  // Whether fsd moves to the Trash (`/health`'s `trash`), found with the server.
  fsdTrash: false,
  // Whether it puts back what it moved there (`/health`'s `restore`).
  fsdRestore: false,
  view: load("view", "list"),
  debounceTimer: null,
  ctxTarget: null,
  stackCollapsed: load("stackCollapsed", {}),
  listCols: load("listCols", { path: true, size: true, date: true }),
  finder: { cols: [], _lastQuery: null, colWidths: [] },
  selected: null,
  drives: null, // null = not yet probed; array once probeDrives() resolves (see fetch.js)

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
};

export function persistSearch() {
  const { sort, asc, filter, size, date, regex, caseSensitive, wholeWord } = state.search;
  persist("search", { sort, asc, filter, size, date, regex, caseSensitive, wholeWord });
}
