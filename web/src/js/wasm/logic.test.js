import { describe, expect, it } from "vitest";
import { complete } from "./logic.js";

describe("ferry-logic in the page", () => {
  it("completes a parameter's name, then its values", () => {
    expect(complete("report si").hints.map((h) => h.word)).toEqual(["size:"]);
    const c = complete("photos dm:la");
    expect(c.start).toBe(7);
    expect(c.hints[0]).toEqual({ word: "dm:lastweek", about: "last week" });
  });

  it("counts where the word starts as JavaScript does", () => {
    expect(complete("été si").start).toBe(4);
    expect(complete("x")).toBeNull();
  });
});
