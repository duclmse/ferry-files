import { describe, expect, it } from "vitest";
import { baseName, crumbs, fullPath, joinPath, parentOf, sepOf } from "./path.js";

describe("paths", () => {
  it("tell Unix paths from Windows ones", () => {
    expect(sepOf("/Users/me")).toBe("/");
    expect(sepOf("C:\\Users")).toBe("\\");
    expect(sepOf("C:")).toBe("\\");
  });

  it("join a name to its folder", () => {
    expect(joinPath("/Users", "me")).toBe("/Users/me");
    expect(joinPath("/", "Users")).toBe("/Users");
    expect(joinPath("C:", "Users")).toBe("C:\\Users");
    expect(joinPath("C:\\", "Users")).toBe("C:\\Users");
    expect(joinPath("", "C:")).toBe("C:");
    expect(fullPath({ path: "/a", name: "b.txt" })).toBe("/a/b.txt");
    expect(fullPath({ path: "", name: "/" })).toBe("/");
  });

  it("find the folder a path is in", () => {
    expect(parentOf("/Users/me")).toBe("/Users");
    expect(parentOf("/Users")).toBe("/");
    expect(parentOf("/")).toBe("");
    expect(parentOf("C:\\Users\\me")).toBe("C:\\Users");
    expect(parentOf("C:\\Users")).toBe("C:");
    expect(parentOf("C:")).toBe("");
    expect(parentOf("/a/b/")).toBe("/a");
  });

  it("name the last part", () => {
    expect(baseName("/Users/me")).toBe("me");
    expect(baseName("C:\\Users\\")).toBe("Users");
    expect(baseName("/")).toBe("/");
  });

  it("give the folders on the way", () => {
    expect(crumbs("/a/b")).toEqual([
      { name: "/", path: "/" },
      { name: "a", path: "/a" },
      { name: "b", path: "/a/b" },
    ]);
    expect(crumbs("C:\\a")).toEqual([
      { name: "C:", path: "C:" },
      { name: "a", path: "C:\\a" },
    ]);
  });
});

describe("typed paths", () => {
  it("keep Unix paths and turn Windows ones round", async () => {
    const { serverPath, typedPath } = await import("./path.js");
    expect(typedPath("C:\\Users\\me")).toBe("C:/Users/me");
    expect(typedPath("/Users/me")).toBe("/Users/me");
    expect(serverPath("C:/Users/me/")).toBe("C:\\Users\\me");
    expect(serverPath("/Users/me/")).toBe("/Users/me");
    expect(serverPath("/")).toBe("/");
  });
});
