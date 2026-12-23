import { test } from "node:test";
import assert from "node:assert/strict";
import { collapseList } from "../dist/collapse-list.js";
import { filterNames } from "../dist/catalog-view.js";

test("a list collapses past its limit", () => {
  const items = [1, 2, 3, 4, 5, 6, 7];
  assert.deepEqual(collapseList(items, false), { shown: [1, 2, 3, 4, 5], hidden: 2, canToggle: true });
  assert.deepEqual(collapseList(items, true).shown, items);
  assert.deepEqual(collapseList([1, 2], false), { shown: [1, 2], hidden: 0, canToggle: false });
  assert.deepEqual(collapseList(items, false, 6).hidden, 1);
});

test("names filter by a lower-case query", () => {
  assert.deepEqual(filterNames(["Open Mail", "Note"], "mail"), ["Open Mail"]);
  assert.deepEqual(filterNames(["Open Mail"], ""), ["Open Mail"]);
});
