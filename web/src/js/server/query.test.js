import { describe, expect, it } from "vitest";
import { fsdQuery, sortedItems } from "./query.js";

describe("fsd queries", () => {
  it("put the choices on each word, and scope, kind and order after", () => {
    expect(fsdQuery("notes", { sort: "name", asc: true })).toBe("notes noarchive: sort:name-asc");
    expect(fsdQuery("a b", { caseSensitive: true, wholeWord: true, sort: "size", asc: false })).toBe(
      "case: ww: a case: ww: b noarchive: sort:size-desc"
    );
    expect(fsdQuery("a ext:txt", { caseSensitive: true })).toBe("case: a ext:txt noarchive: sort:name-desc");
    // fsd's quotes can't hold a quote: \x22 is the same character to the regex.
    expect(fsdQuery('a"b', { regex: true, asc: true })).toBe('regex: "a\\x22b" noarchive: sort:name-asc');
    expect(fsdQuery('"my file" x', { caseSensitive: true, asc: true })).toBe(
      'case: "my file" case: x noarchive: sort:name-asc'
    );
    expect(fsdQuery("x", { path: "/a b", filter: "folder", sort: "date_modified", asc: true })).toBe(
      'x path:"/a b" noarchive: folder: sort:dm-asc'
    );
    expect(fsdQuery("archive: *.rs", { asc: true })).toBe("archive: *.rs sort:name-asc");
  });

  it("sort folders first, then by the key", () => {
    const items = [
      { type: "file", name: "b", size: 1 },
      { type: "folder", name: "z" },
      { type: "file", name: "a10", size: 5 },
      { type: "file", name: "a9", size: 3 },
    ];
    expect(sortedItems(items).map((i) => i.name)).toEqual(["z", "a9", "a10", "b"]);
    expect(sortedItems([{ name: "B" }, { name: "a" }, { name: "b" }], "name", false).map((i) => i.name)).toEqual(
      ["b", "B", "a"]
    );
    expect(sortedItems(items, "size", false).map((i) => i.name)).toEqual(["z", "a10", "a9", "b"]);
  });
});

describe("size and date", () => {
  it("add their words to the kind's", async () => {
    const { narrowSuffix, narrowed } = await import("./query.js");
    expect(narrowSuffix({ filter: "folder", size: "any", date: "today" })).toBe(" folder: dm:today");
    expect(narrowSuffix({ filter: "pdf", size: "large", date: "any" })).toBe(" ext:pdf size:large");
    expect(narrowed({ filter: "all", size: "any", date: "any" })).toBeFalsy();
    expect(narrowed({ filter: "all", size: "any", date: "thisweek" })).toBeTruthy();
  });

  it("narrow a listing as the servers do", async () => {
    const { ofSizeAndDate, dateRange } = await import("./query.js");
    const now = new Date(2026, 11, 11, 15); // a Friday
    const [mon, nextMon] = dateRange("thisweek", now);
    expect(new Date(mon).getDay()).toBe(1);
    expect(nextMon - mon).toBe(7 * 864e5);
    const at = (d) => d.getTime() * 100000;
    const file = { type: "file", size: 2 * 1024 * 1024, date_modified: at(new Date(2026, 11, 11, 9)) };
    expect(ofSizeAndDate(file, { size: "medium", date: "today" }, now)).toBe(true);
    expect(ofSizeAndDate(file, { size: "small" }, now)).toBe(false);
    expect(ofSizeAndDate(file, { date: "yesterday" }, now)).toBe(false);
    expect(ofSizeAndDate({ type: "folder", date_modified: file.date_modified }, { size: "tiny" }, now)).toBe(false);
  });
});
