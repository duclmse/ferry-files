import { afterEach, describe, expect, it, vi } from "vitest";
import { byteranges, fetchRanges, fetchTail } from "./range.js";

afterEach(() => vi.unstubAllGlobals());

const enc = (s) => new TextEncoder().encode(s);
const text = (b) => new TextDecoder().decode(b);

describe("parts of files from fsd", () => {
  it("reads a multipart answer by each part's length, even where the bytes look like the boundary", () => {
    const body = enc(
      "--b1\r\nContent-Type: text/plain\r\nContent-Range: bytes 10-21/100\r\n\r\n\r\n--b1\r\nfake" +
        "\r\n--b1\r\nContent-Range: bytes 50-52/100\r\n\r\nxyz\r\n--b1--\r\n",
    );
    const parts = byteranges(body, "b1");
    expect(parts.map((p) => [p.start, text(p.bytes)])).toEqual([
      [10, "\r\n--b1\r\nfake"],
      [50, "xyz"],
    ]);
  });

  it("gives each range asked for, from one request, in the order asked", async () => {
    const calls = [];
    vi.stubGlobal("fetch", async (_url, init) => {
      calls.push(init.headers.Range);
      const body = "--q\r\nContent-Range: bytes 0-1/9\r\n\r\nab\r\n--q\r\nContent-Range: bytes 6-8/9\r\n\r\nghi\r\n--q--\r\n";
      return new Response(body, { status: 206, headers: { "Content-Type": "multipart/byteranges; boundary=q" } });
    });
    const got = await fetchRanges("/f", [
      [6, 8],
      [0, 1],
    ]);
    expect(calls).toEqual(["bytes=6-8,0-1"]);
    expect(got.map(text)).toEqual(["ghi", "ab"]);
  });

  it("takes the end and the size from one answer, and an empty file's 416", async () => {
    vi.stubGlobal("fetch", async (url) =>
      url === "/empty"
        ? new Response("", { status: 416, headers: { "Content-Range": "bytes */0" } })
        : new Response("tail", { status: 206, headers: { "Content-Range": "bytes 96-99/100" } }),
    );
    const end = await fetchTail("/f", 4);
    expect([text(end.buf), end.totalSize]).toEqual(["tail", 100]);
    expect((await fetchTail("/empty", 4)).totalSize).toBe(0);
  });

  it("reads the rest of a file as the version its end was, and says when it changed", async () => {
    const sent = [];
    let version = '"v1"';
    vi.stubGlobal("fetch", async (_url, init) => {
      sent.push(init.headers["If-Match"]);
      const ok = !init.headers["If-Match"] || init.headers["If-Match"] === version;
      return ok
        ? new Response("ab", { status: 206, headers: { "Content-Range": "bytes 98-99/100", ETag: version } })
        : new Response("", { status: 412, headers: { ETag: version } });
    });
    const { etag } = await fetchTail("/f", 2);
    expect(text((await fetchRanges("/f", [[98, 99]], etag))[0])).toBe("ab");
    version = '"v2"';
    await expect(fetchRanges("/f", [[98, 99]], etag)).rejects.toThrow("changed");
    expect(sent).toEqual([undefined, '"v1"', '"v1"']);
  });

  it("refuses a whole file sent for a part", async () => {
    vi.stubGlobal("fetch", async () => new Response("everything", { status: 200 }));
    await expect(fetchTail("/f", 4)).rejects.toThrow("whole file");
  });
});
