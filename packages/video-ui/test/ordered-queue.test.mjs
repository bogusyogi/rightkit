import { test } from "node:test";
import assert from "node:assert/strict";
import { orderedQueue } from "../dist/lib/ordered.js";

test("a later call waits for the earlier one, even a failed one", async () => {
  const session = orderedQueue();
  const seen = [];
  const slow = (name, ms, fail) => () =>
    new Promise((done, failed) => setTimeout(() => (seen.push(name), fail ? failed(new Error(name)) : done(name)), ms));
  const open = session(slow("open", 20, true));
  const play = session(slow("play", 10));
  const close = session(slow("close", 0));
  await assert.rejects(open);
  assert.equal(await play, "play");
  await close;
  assert.deepEqual(seen, ["open", "play", "close"]);
});
