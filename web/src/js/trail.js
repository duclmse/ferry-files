// Where each pane has been: its place (folder, search, order, view) written as the page's URL
// writes it, and its own Back and Forward through them, which the other pane's don't touch.

const PLAIN = { query: "", folderPath: null, sort: "name", asc: true, filter: "all", size: "any", date: "any", regex: false, caseSensitive: false, wholeWord: false };

/** `pane`'s place as a URL's query string, "" for the start page: only what isn't as usual. */
export function placeOf({ search, view }) {
  const p = new URLSearchParams();
  if (search.query) p.set("query", search.query);
  if (search.folderPath) p.set("path", search.folderPath);
  if (search.sort !== PLAIN.sort) p.set("by", search.sort);
  if (!search.asc) p.set("asc", "0");
  if (search.filter !== PLAIN.filter) p.set("type", search.filter);
  if (search.size !== PLAIN.size) p.set("size", search.size);
  if (search.date !== PLAIN.date) p.set("dm", search.date);
  if (view !== "list") p.set("view", view);
  if (search.regex) p.set("re", "1");
  if (search.caseSensitive) p.set("cs", "1");
  if (search.wholeWord) p.set("ww", "1");
  return p.toString();
}

/** `placeOf` read back: the whole of it, what isn't written as usual. */
export function readPlace(place) {
  const p = new URLSearchParams(place);
  return {
    search: {
      ...PLAIN,
      query: p.get("query") ?? "",
      folderPath: p.get("path") || null,
      sort: p.get("by") || PLAIN.sort,
      asc: p.get("asc") !== "0",
      filter: p.get("type") || PLAIN.filter,
      size: p.get("size") || PLAIN.size,
      date: p.get("dm") || PLAIN.date,
      regex: p.get("re") === "1",
      caseSensitive: p.get("cs") === "1",
      wholeWord: p.get("ww") === "1",
    },
    view: p.get("view") || "list",
  };
}

/** The places one pane was at, oldest first, and which it's at now. */
export class Trail {
  #places = [];
  #at = -1;

  /** The place now; undefined before the first. */
  get now() {
    return this.#places[this.#at];
  }

  /** Went to `place`: what was ahead is gone. False when it was there already. */
  go(place) {
    if (place === this.now) return false;
    this.#places.splice(this.#at + 1, Infinity, place);
    this.#at++;
    return true;
  }

  /** The browser's Back or Forward led to `place`: a step here too when it's the one beside. */
  arrive(place) {
    if (place === this.#places[this.#at - 1]) this.#at--;
    else if (place === this.#places[this.#at + 1]) this.#at++;
    else this.go(place);
  }

  /** Whether there's a place `by` steps away (-1 back, 1 forward). */
  can(by) {
    return this.#at + by >= 0 && this.#at + by < this.#places.length;
  }

  /** Takes that step, for the place there; undefined when there's none. */
  step(by) {
    if (!this.can(by)) return undefined;
    this.#at += by;
    return this.now;
  }
}
