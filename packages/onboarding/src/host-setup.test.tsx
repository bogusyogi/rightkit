import { describe, expect, it } from "vitest";
import { rosterStatusLine } from "./host-setup.js";

describe("rosterStatusLine", () => {
  it("puts a roster that failed to load ahead of the connection status", () => {
    expect(rosterStatusLine("no roster", "Ready")).toBe("no roster");
    expect(rosterStatusLine(null, "Ready")).toBe("Ready");
    expect(rosterStatusLine(null, null)).toBe("");
  });
});
