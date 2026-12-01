import { expect, it } from "vitest";
import { add } from "./add";

// AC: ED-1.2
it("adds", () => {
  expect(add(1, 2)).toBe(3);
});
