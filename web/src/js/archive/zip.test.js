import { afterEach, describe, expect, it, vi } from "vitest";
import { zipWrite } from "../test/zip-write.js";
import { extractEntry, fsdZipUrl, openZip } from "./zip.js";

afterEach(() => vi.unstubAllGlobals());

const enc = (s) => new TextEncoder().encode(s);
const text = (b) => new TextDecoder().decode(b);

/** What fsd's /fs/zip lists for `zip`: its directory, read here as fsd reads it. */
function listing(zip) {
  const v = new DataView(zip.buffer, zip.byteOffset, zip.byteLength);
  const end = zip.length - 22;
  let at = v.getUint32(end + 16, true);
  const entries = [];
  for (let i = 0; i < v.getUint16(end + 10, true); i++) {
    const method = v.getUint16(at + 10, true);
    const nameLen = v.getUint16(at + 28, true);
    const filename = text(zip.subarray(at + 46, at + 46 + nameLen));
    entries.push({
      index: i,
      filename,
      compression: method === 8 ? "Deflated" : "Stored",
      method,
      encrypted: (v.getUint16(at + 8, true) & 1) === 1,
      crc: v.getUint32(at + 16, true),
      compressedSize: v.getUint32(at + 20, true),
      uncompressedSize: v.getUint32(at + 24, true),
      offset: v.getUint32(at + 42, true),
    });
    at += 46 + nameLen + v.getUint16(at + 30, true) + v.getUint16(at + 32, true);
  }
  return entries;
}

/** fsd with one zip, whose bytes are `versions[version()]`. What was asked, in order. */
function fsd(versions, version, change = (e) => e) {
  const asked = [];
  vi.stubGlobal("fetch", async (url, init = {}) => {
    const u = new URL(url);
    const h = init.headers ?? {};
    const v = version();
    const zip = versions[v];
    const etag = `"v${v}"`;
    asked.push(`${u.pathname}${h.Range ? ` ${h.Range}` : ""}${h["If-Match"] ? ` If-Match ${h["If-Match"]}` : ""}`);
    if (u.pathname === "/fs/zip") {
      return Response.json({ entries: listing(zip).map(change) }, { headers: { ETag: etag } });
    }
    if (h["If-Match"] && h["If-Match"] !== etag) return new Response(null, { status: 412, headers: { ETag: etag } });
    const [, a, b] = /bytes=(\d+)-(\d+)/.exec(h.Range);
    const start = Number(a);
    const last = Math.min(Number(b), zip.length - 1);
    return new Response(zip.slice(start, last + 1), {
      status: 206,
      headers: { "Content-Range": `bytes ${start}-${last}/${zip.length}`, ETag: etag },
    });
  });
  return asked;
}

const long = "words ".repeat(500);
const zipOf = (files) => zipWrite(files.map(([name, s]) => ({ name, data: enc(s) })));

describe("zips on fsd", () => {
  it("knows fsd's files by their /fs/read address", () => {
    expect(String(fsdZipUrl("http://h:7700/fs/read?path=%2Fa%2Fb.zip"))).toBe("http://h:7700/fs/zip?path=%2Fa%2Fb.zip");
    expect(fsdZipUrl("blob:http://h/0b7e")).toBeNull();
    expect(fsdZipUrl("http://h:7700/fs/read")).toBeNull();
  });

  it("is listed by fsd, and each file is one range unpacked here, as the listing's version", async () => {
    const url = "http://fsd/fs/read?path=%2Fone.zip";
    const zip = zipOf([
      ["a.txt", "small"],
      ["b.txt", long],
    ]);
    const asked = fsd({ 1: zip }, () => 1);
    const { entries } = await openZip(url);
    expect(entries.map((e) => e.filename)).toEqual(["a.txt", "b.txt"]);
    expect(entries[1].compressedSize).toBeLessThan(long.length);
    expect(text(await extractEntry(url, entries[1]))).toBe(long);
    expect(text(await extractEntry(url, entries[0]))).toBe("small");
    expect(asked.length).toBe(3);
    expect(asked[0]).toBe("/fs/zip");
    expect(asked[1]).toMatch(new RegExp(`^/fs/read bytes=${entries[1].offset}-\\d+ If-Match "v1"$`));
  });

  it("lists a changed zip again and finds the file by its name", async () => {
    const url = "http://fsd/fs/read?path=%2Ftwo.zip";
    let v = 1;
    const versions = {
      1: zipOf([["a.txt", "old"]]),
      2: zipOf([
        ["new.txt", "x"],
        ["a.txt", "new"],
      ]),
    };
    const asked = fsd(versions, () => v);
    const { entries } = await openZip(url);
    v = 2;
    expect(text(await extractEntry(url, entries[0]))).toBe("new");
    expect(asked.slice(1).map((a) => a.replace(/bytes=\S+/, "bytes"))).toEqual([
      '/fs/read bytes If-Match "v1"',
      "/fs/zip",
      '/fs/read bytes If-Match "v2"',
    ]);
  });

  it("says what it can't unpack without fetching it, and what doesn't match its checksum", async () => {
    const url = "http://fsd/fs/read?path=%2Fthree.zip";
    const asked = fsd({ 1: zipOf([["secret.txt", long], ["odd.txt", long], ["bad.txt", long]]) }, () => 1, (e) =>
      e.index === 0 ? { ...e, encrypted: true } : e.index === 1 ? { ...e, method: null, compression: "Bzip2" } : { ...e, crc: e.crc ^ 1 },
    );
    const { entries } = await openZip(url);
    await expect(extractEntry(url, entries[0])).rejects.toThrow("locked with a password");
    await expect(extractEntry(url, entries[1])).rejects.toThrow("can't unpack (Bzip2)");
    expect(asked.length).toBe(1);
    await expect(extractEntry(url, entries[2])).rejects.toThrow("checksum");
  });
});
