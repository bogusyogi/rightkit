import { test } from "node:test";
import assert from "node:assert/strict";
import { pagedIndex, scrollToRow, windowRange, windowTabStop } from "./list.js";

test("only the rows in view and the overscan are drawn", () => {
  assert.deepEqual(windowRange(0, 600, 60, 10_000, 8), { first: 0, last: 18 });
  assert.deepEqual(windowRange(6_000, 600, 60, 10_000, 8), { first: 92, last: 118 });
  assert.deepEqual(windowRange(0, 600, 60, 3, 8), { first: 0, last: 3 });
});

test("keys move the selection and stop at the ends", () => {
  assert.equal(pagedIndex("ArrowDown", 0, 5, 3), 1);
  assert.equal(pagedIndex("ArrowDown", 4, 5, 3), 4);
  assert.equal(pagedIndex("ArrowUp", 0, 5, 3), 0);
  assert.equal(pagedIndex("PageDown", 0, 5, 3), 3);
  assert.equal(pagedIndex("PageUp", 4, 5, 3), 1);
  assert.equal(pagedIndex("Home", 4, 5, 3), 0);
  assert.equal(pagedIndex("End", 0, 5, 3), 4);
  assert.equal(pagedIndex("a", 0, 5, 3), undefined);
  assert.equal(pagedIndex("ArrowDown", 0, 0, 3), undefined);
});

test("the tab stop is the selected row while drawn, else the first in view", () => {
  assert.equal(windowTabStop(10, 0, 18, 0, 60, 100), 10);
  assert.equal(windowTabStop(0, 92, 118, 6_000, 60, 10_000), 100);
});

test("a row outside the view is scrolled into it, and one inside is left", () => {
  assert.equal(scrollToRow(0, 600, 600, 60), 0);
  assert.equal(scrollToRow(20, 0, 600, 60), 660);
  assert.equal(scrollToRow(5, 0, 600, 60), 0);
});
