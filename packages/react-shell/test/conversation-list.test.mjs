import { test } from "node:test";
import assert from "node:assert/strict";
import { DEFAULT_LIST_VIEW, arrangeList, needsYouCount } from "../dist/headless.js";

const row = (id, activity, ageMin, more = {}) => ({ id, name: id, activity, ageMin, ...more });
const label = (state) => state;

test("pinned rows come first, then a rule, then the rest by age", () => {
  const rows = [row("old", "idle", 9), row("new", "idle", 1), row("pin", "idle", 20)];
  const items = arrangeList(rows, { pin: { pinned: true } }, DEFAULT_LIST_VIEW, label);
  assert.deepEqual(items.map((i) => (i.kind === "row" ? i.row.id : i.kind)), ["pin", "rule", "new", "old"]);
});

test("a folded row hides its kids and shows that one needs the user", () => {
  const rows = [row("head", "idle", 1), row("kid", "needs", 1, { parent: "head" })];
  const [open] = arrangeList(rows, {}, DEFAULT_LIST_VIEW, label);
  assert.deepEqual([open.state, open.kids.length, open.kidCount], ["idle", 1, 1]);
  const [folded] = arrangeList(rows, { head: { folded: true } }, DEFAULT_LIST_VIEW, label);
  assert.deepEqual([folded.state, folded.kids.length, folded.kidCount], ["needs", 0, 1]);
});

test("a row whose parent was removed is still listed", () => {
  const items = arrangeList([row("kid", "needs", 1, { parent: "gone" })], {}, DEFAULT_LIST_VIEW, label);
  assert.deepEqual(items.map((i) => i.row.id), ["kid"]);
});

test("finished work that was seen reads as idle, and an archived row is left out", () => {
  const rows = [row("a", "done", 1), row("b", "needs", 2)];
  const items = arrangeList(rows, { a: { seen: true }, b: { archived: true } }, { ...DEFAULT_LIST_VIEW, sort: "status" }, label);
  assert.deepEqual(items.map((i) => (i.kind === "group" ? i.label : i.row.id)), ["idle", "a"]);
  assert.equal(needsYouCount(rows, { b: { archived: true } }), 0);
  assert.equal(needsYouCount(rows, {}), 1);
});
