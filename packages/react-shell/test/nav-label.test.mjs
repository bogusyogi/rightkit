import { test } from "node:test";
import assert from "node:assert/strict";
import { navLabel } from "../dist/nav.js";

test("the title is the destination's label, else the fallback", () => {
  const groups = [{ items: [{ id: "all", label: "All" }] }, { title: "Tools", items: [{ id: "trash", label: "Trash", hidden: true }] }];
  assert.equal(navLabel(groups, "all", "App"), "All");
  assert.equal(navLabel(groups, "trash", "App"), "Trash");
  assert.equal(navLabel(groups, "gone", "App"), "App");
});
