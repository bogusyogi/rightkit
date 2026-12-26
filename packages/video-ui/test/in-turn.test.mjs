import { test } from "node:test";
import assert from "node:assert/strict";
import { inTurn } from "../dist/lib/inTurn.js";

test("a second batch for a project waits for the first and is not dropped", async () => {
  const seen = [];
  let release;
  const first = inTurn("dir", () => new Promise((done) => { release = () => { seen.push("first"); done(); }; }));
  const second = inTurn("dir", async () => seen.push("second"));
  const other = inTurn("other", async () => seen.push("other"));
  await other;
  release();
  await Promise.all([first, second]);
  assert.deepEqual(seen, ["other", "first", "second"]);
});

test("a failed batch does not hold the next", async () => {
  const failed = inTurn("broken", () => Promise.reject(new Error("no")));
  const next = inTurn("broken", async () => "added");
  await assert.rejects(failed);
  assert.equal(await next, "added");
});
