import { afterEach, describe, expect, it, vi } from "vitest";
import { extractEntry, fsdZipUrl, openZip } from "./zip.js";

afterEach(() => vi.unstubAllGlobals());

const text = (b) => new TextDecoder().decode(b);

/** fsd's /fs/zip for one zip whose listing is `versions[v]`; `version()` says which is on disk. */
function fsd(versions, version) {
  const asked = [];
  vi.stubGlobal("fetch", async (url, init = {}) => {
    const u = new URL(url);
    const ifMatch = init.headers?.["If-Match"];
    asked.push(`${u.pathname}?${u.searchParams}${ifMatch ? ` If-Match ${ifMatch}` : ""}`);
    const v = version();
    const etag = `"v${v}"`;
    const entry = u.searchParams.get("entry");
    if (entry === null) {
      return Response.json({ entries: versions[v] }, { headers: { ETag: etag } });
    }
    if (ifMatch && ifMatch !== etag) return new Response(null, { status: 412, headers: { ETag: etag } });
    const e = versions[v].find((x) => x.index === Number(entry));
    if (!e) return Response.json({ error: `the zip has no entry ${entry}` }, { status: 404 });
    if (e.locked) return Response.json({ error: "This file in the zip is locked with a password." }, { status: 400 });
    return new Response(`${e.filename} v${v}`);
  });
  return asked;
}

const entry = (index, filename, more = {}) => ({ index, filename, compression: "Deflated", compressedSize: 1, uncompressedSize: 1, ...more });

describe("zips on fsd", () => {
  it("knows fsd's files by their /fs/read address", () => {
    expect(String(fsdZipUrl("http://h:7700/fs/read?path=%2Fa%2Fb.zip"))).toBe("http://h:7700/fs/zip?path=%2Fa%2Fb.zip");
    expect(fsdZipUrl("blob:http://h/0b7e")).toBeNull();
    expect(fsdZipUrl("http://h:7700/fs/read")).toBeNull();
  });

  it("lists a zip once and asks fsd for each entry as that listing's version", async () => {
    const url = "http://fsd/fs/read?path=%2Fone.zip";
    const asked = fsd({ 1: [entry(1, "a.txt"), entry(3, "b.txt")] }, () => 1);
    const { entries } = await openZip(url);
    expect(entries.map((e) => e.filename)).toEqual(["a.txt", "b.txt"]);
    expect(text(await extractEntry(url, entries[1]))).toBe("b.txt v1");
    expect(text(await extractEntry(url, entries[0]))).toBe("a.txt v1");
    expect(asked).toEqual([
      "/fs/zip?path=%2Fone.zip",
      '/fs/zip?path=%2Fone.zip&entry=3 If-Match "v1"',
      '/fs/zip?path=%2Fone.zip&entry=1 If-Match "v1"',
    ]);
  });

  it("lists a changed zip again and finds the entry by its name", async () => {
    const url = "http://fsd/fs/read?path=%2Ftwo.zip";
    let v = 1;
    const asked = fsd({ 1: [entry(1, "a.txt")], 2: [entry(0, "new.txt"), entry(5, "a.txt")] }, () => v);
    const { entries } = await openZip(url);
    v = 2;
    expect(text(await extractEntry(url, entries[0]))).toBe("a.txt v2");
    expect(asked.slice(1)).toEqual([
      '/fs/zip?path=%2Ftwo.zip&entry=1 If-Match "v1"',
      "/fs/zip?path=%2Ftwo.zip",
      '/fs/zip?path=%2Ftwo.zip&entry=5 If-Match "v2"',
    ]);
  });

  it("passes on what fsd says when it can't unpack an entry, without listing again", async () => {
    const url = "http://fsd/fs/read?path=%2Fthree.zip";
    const asked = fsd({ 1: [entry(2, "secret.txt", { locked: true })] }, () => 1);
    const { entries } = await openZip(url);
    await expect(extractEntry(url, entries[0])).rejects.toThrow("locked with a password");
    expect(asked.length).toBe(2);
  });
});
