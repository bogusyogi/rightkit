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

test("a call that never answers fails at the limit and the next one runs", async () => {
  const session = orderedQueue(20);
  const hung = session(() => new Promise(() => {}));
  const next = session(() => Promise.resolve("close"));
  await assert.rejects(hung, /no answer after 20 ms/);
  assert.equal(await next, "close");
});

test("a call that answers after its limit is handed to the late hook", async () => {
  const session = orderedQueue(10);
  let answer;
  let late = 0;
  const slow = session(() => new Promise((done) => (answer = done)), () => (late += 1));
  await assert.rejects(slow, /no answer/);
  assert.equal(late, 0);
  answer("opened");
  await new Promise((done) => setTimeout(done, 0));
  assert.equal(late, 1);
});
