import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import mdxRuntimeScript from "../src/documents/mdx/mdxRuntimeScript.js";

describe("mdxRuntimeScript", () => {
  it("is equal to mdxRuntimeScript.txt", () => {
    expect(mdxRuntimeScript).toBe(readFileSync(new URL("../src/documents/mdx/mdxRuntimeScript.txt", import.meta.url), "utf8"));
  });
});
