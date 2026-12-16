import { expect, test } from "vitest";
import { Trail, placeOf, readPlace } from "./trail.js";

test("a place is read back as it was written", () => {
  for (const place of ["", "path=%2Fa%2Fb+c", "query=x&path=%2Fa&by=size&asc=0&type=image&size=large&dm=today&view=col&re=1&cs=1&ww=1"])
    expect(placeOf(readPlace(place))).toBe(place);
  // What a place doesn't say is as usual, not as the pane had it.
  expect(readPlace("").search).toMatchObject({ query: "", folderPath: null, sort: "name", asc: true });
});

test("each pane goes back and forward through its own places", () => {
  const [a, b] = [new Trail(), new Trail()];
  a.go("1");
  b.go("x");
  a.go("2");
  b.go("y");
  expect(a.step(-1)).toBe("1");
  expect([a.now, b.now]).toEqual(["1", "y"]);
  expect(a.can(-1)).toBe(false);
  expect(a.step(-1)).toBeUndefined();
  expect(a.step(1)).toBe("2");
  a.step(-1);
  expect(a.go("3")).toBe(true);
  expect(a.go("3")).toBe(false);
  expect(a.can(1)).toBe(false);
});

test("the browser's Back is a step back here too", () => {
  const t = new Trail();
  for (const p of ["1", "2", "3"]) t.go(p);
  t.arrive("2");
  expect([t.now, t.can(1)]).toEqual(["2", true]);
  t.arrive("3");
  expect([t.now, t.can(1)]).toEqual(["3", false]);
  t.arrive("elsewhere");
  expect(t.step(-1)).toBe("3");
});
