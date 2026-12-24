import { test } from "node:test";
import assert from "node:assert/strict";
import { createRevisionedSettings } from "../dist/settings-controller.js";

function page(save) {
  const seen = { shown: null, errors: [], saves: [], loads: 0 };
  let stored = { settings: { a: 1, b: 1 }, revision: "r1" };
  const settings = createRevisionedSettings({
    async load() {
      seen.loads += 1;
      return stored;
    },
    async save(next, expectedRevision) {
      seen.saves.push([next, expectedRevision]);
      return save(next, expectedRevision);
    },
    show: (update) => { seen.shown = update(seen.shown); },
    saveError: (message) => seen.errors.push(message),
    conflictCode: "conflict",
    conflictMessage: "reloaded",
  });
  return { seen, settings, write: (next) => { stored = next; } };
}

test("a save before the first load does nothing", async () => {
  const { seen, settings } = page(() => "r2");
  settings.save({ a: 2 });
  await settings.settled();
  assert.deepEqual(seen.saves, []);
});

test("saves run in order, each on the revision the one before it committed", async () => {
  let n = 1;
  const { seen, settings } = page(() => `r${++n}`);
  await settings.load();
  settings.save({ a: 2 });
  settings.save({ b: 2 });
  assert.deepEqual(seen.shown, { a: 2, b: 2 });
  await settings.settled();
  assert.deepEqual(seen.saves, [[{ a: 2, b: 1 }, "r1"], [{ a: 2, b: 2 }, "r2"]]);
});

test("a conflict drops the queued edits, reloads and says so", async () => {
  const p = page(() => {
    p.write({ settings: { a: 9, b: 9 }, revision: "r7" });
    throw new Error("conflict");
  });
  await p.settings.load();
  p.settings.save({ a: 2 });
  p.settings.save({ b: 2 });
  await p.settings.settled();
  assert.equal(p.seen.saves.length, 1);
  assert.equal(p.seen.loads, 2);
  assert.deepEqual(p.seen.shown, { a: 9, b: 9 });
  assert.equal(p.seen.errors.at(-1), "reloaded");
});

test("another failure reports its text and keeps the committed base", async () => {
  let fail = true;
  const { seen, settings } = page(() => {
    if (fail) { fail = false; throw new Error("disk full"); }
    return "r2";
  });
  await settings.load();
  settings.save({ a: 2 });
  await settings.settled();
  assert.equal(seen.errors.at(-1), "Error: disk full");
  settings.save({ b: 3 });
  await settings.settled();
  assert.deepEqual(seen.saves[1], [{ a: 1, b: 3 }, "r1"]);
});

test("a refused edit leaves the page, a later edit of the same key stays", async () => {
  let refuse = 1;
  const { seen, settings } = page(() => {
    if (refuse-- > 0) throw new Error("folder not allowed");
    return "r2";
  });
  await settings.load();
  settings.save({ a: 2 });
  await settings.settled();
  assert.deepEqual(seen.shown, { a: 1, b: 1 });
  assert.equal(seen.errors.at(-1), "Error: folder not allowed");

  refuse = 1;
  settings.save({ a: 3, b: 3 });
  settings.save({ a: 4 });
  await settings.settled();
  assert.deepEqual(seen.shown, { a: 4, b: 1 });
  assert.deepEqual(seen.saves.at(-1), [{ a: 4, b: 1 }, "r1"]);
});

test("an edit made while a conflict is being read again stays on the page once saved", async () => {
  let release;
  let conflict = true;
  const p = page(() => {
    if (!conflict) return "r8";
    conflict = false;
    p.write(new Promise((resolve) => (release = resolve)));
    throw new Error("conflict");
  });
  await p.settings.load();
  p.settings.save({ a: 2 });
  await new Promise((resolve) => setImmediate(resolve));
  p.settings.save({ b: 3 });
  release({ settings: { a: 9, b: 9 }, revision: "r7" });
  await p.settings.settled();
  assert.deepEqual(p.seen.saves.at(-1), [{ a: 9, b: 3 }, "r7"]);
  assert.deepEqual(p.seen.shown, { a: 9, b: 3 });
});
