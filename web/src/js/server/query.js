// What the servers are asked, and what's done with their answers here: no state, no page, so
// the tests can load it.
import { EXT_TYPES } from "../utils/filetype.js";

// Build an Everything query suffix for the active file-type filter (fsd reads it alike).
// Everything syntax:  folder:   file:   ext:jpg;png;gif
export function filterQuerySuffix(filter) {
  if (!filter || filter === "all") return "";
  if (filter === "folder") return " folder:";
  const exts = EXT_TYPES[filter];
  return exts?.length ? ` ext:${exts.join(";")}` : "";
}

// fsd's sort: names for the page's sort keys (`sort:` in its query language).
const FSD_SORT = { name: "name", size: "size", date_modified: "dm", date_created: "dc" };

/**
 * What fsd is asked for `q`: the words with the regex, case and whole-word choices on each
 * (its modifiers apply to the term after them), in `path` when given, of the kind chosen, sorted.
 */
export function fsdQuery(q, { path, filter, size, date, sort, asc, regex, caseSensitive, wholeWord } = {}) {
  const mods = (caseSensitive ? "case:" : "") + (wholeWord && !regex ? "ww:" : "");
  let words;
  if (!q) {
    words = "";
  } else if (regex) {
    words = `${mods}regex:"${q.replaceAll('"', '\\"')}"`;
  } else {
    // A word with a function in it (`ext:`, `size:>1mb`) is left as it is.
    words = q
      .split(/\s+/)
      .filter(Boolean)
      .map((w) => (mods && !/^[a-z]+:/i.test(w) ? mods + w : w))
      .join(" ");
  }
  const scope = path ? ` path:"${path}"` : "";
  // Files inside archives fsd indexes can't be read by path (`/fs/read`): left out unless asked.
  const inner = /\b(no)?archive(of)?:/i.test(q) ? "" : " noarchive:";
  const by = FSD_SORT[sort] ?? "name";
  return `${words}${scope}${inner}${narrowSuffix({ filter, size, date })} sort:${by}-${asc ? "asc" : "desc"}`.trim();
}

/** Whether `item` is of the kind chosen (a folder listing is narrowed here; a search by fsd). */
export function ofKind(item, filter) {
  if (!filter || filter === "all") return true;
  if (filter === "folder") return item.type === "folder";
  if (item.type === "folder") return false;
  const ext = (item.name.split(".").pop() || "").toLowerCase();
  return EXT_TYPES[filter]?.includes(ext) ?? true;
}

/** `items` in the order chosen: folders first, then by the sort key. */
export function sortedItems(items, sort = "name", asc = true) {
  const dir = asc ? 1 : -1;
  const key = {
    size: (i) => Number(i.size) || 0,
    date_modified: (i) => Number(i.date_modified) || 0,
    date_created: (i) => Number(i.date_modified) || 0,
  }[sort];
  return [...items].sort((a, b) => {
    const fa = a.type === "folder",
      fb = b.type === "folder";
    if (fa !== fb) return fa ? -1 : 1;
    const c = key
      ? key(a) - key(b)
      : a.name.localeCompare(b.name, undefined, { numeric: true, sensitivity: "base" });
    return c * dir;
  });
}


// ── Size and date ─────────────────────────────────────────────────────────────
// The words both servers know (`size:large`, `dm:today`), with the same bounds as fsd's (Everything's).

const KB = 1024,
  MB = 1024 * KB;
export const SIZE_RANGES = {
  empty: [0, 0],
  tiny: [1, 10 * KB],
  small: [10 * KB + 1, 100 * KB],
  medium: [100 * KB + 1, MB],
  large: [MB + 1, 16 * MB],
  huge: [16 * MB + 1, 128 * MB],
  gigantic: [128 * MB + 1, Infinity],
};

export const DATE_WORDS = ["today", "yesterday", "thisweek", "lastweek", "thismonth", "lastmonth", "thisyear", "lastyear"];

/** The [start, end) of a date word in milliseconds, in local time; weeks start on Monday, as fsd's do. */
export function dateRange(word, now = new Date()) {
  const day = new Date(now.getFullYear(), now.getMonth(), now.getDate());
  const plusDays = (d, n) => new Date(d.getFullYear(), d.getMonth(), d.getDate() + n);
  const monday = plusDays(day, -((day.getDay() + 6) % 7));
  const month = new Date(now.getFullYear(), now.getMonth(), 1);
  const year = new Date(now.getFullYear(), 0, 1);
  const r = {
    today: [day, plusDays(day, 1)],
    yesterday: [plusDays(day, -1), day],
    thisweek: [monday, plusDays(monday, 7)],
    lastweek: [plusDays(monday, -7), monday],
    thismonth: [month, new Date(now.getFullYear(), now.getMonth() + 1, 1)],
    lastmonth: [new Date(now.getFullYear(), now.getMonth() - 1, 1), month],
    thisyear: [year, new Date(now.getFullYear() + 1, 0, 1)],
    lastyear: [new Date(now.getFullYear() - 1, 0, 1), year],
  }[word];
  return r ? [r[0].getTime(), r[1].getTime()] : null;
}

/** Whether a choice of kind, size or date is made. */
export const narrowed = ({ filter, size, date } = {}) =>
  (filter && filter !== "all") || (size && size !== "any") || (date && date !== "any");

/** The query terms for the kind, size and date chosen. */
export function narrowSuffix({ filter, size, date } = {}) {
  let s = filterQuerySuffix(filter);
  if (size && size !== "any" && SIZE_RANGES[size]) s += ` size:${size}`;
  if (date && date !== "any" && DATE_WORDS.includes(date)) s += ` dm:${date}`;
  return s;
}

/**
 * Whether `item` is of the size and date chosen, for a folder listed whole. A folder has no size,
 * so a size choice leaves folders out, as a search does.
 */
export function ofSizeAndDate(item, { size, date } = {}, now = new Date()) {
  if (size && size !== "any") {
    const r = SIZE_RANGES[size];
    if (r && (item.type === "folder" || !(item.size >= r[0] && item.size <= r[1]))) return false;
  }
  if (date && date !== "any") {
    const r = dateRange(date, now);
    const ms = item.date_modified ? item.date_modified / 100000 : null;
    if (r && !(ms !== null && ms >= r[0] && ms < r[1])) return false;
  }
  return true;
}
