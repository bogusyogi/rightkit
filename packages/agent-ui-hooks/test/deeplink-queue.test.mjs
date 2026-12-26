import { test } from "node:test";
import assert from "node:assert/strict";
import { drainDeeplinkQueue, openIncomingDeeplinks, queueDeeplinks } from "../dist/hooks/app/useDeeplinkQueue.js";

function incoming() {
  const target = {
    recipePrefix: "app://recipes/",
    sessionProtocol: "app:",
    opened: [],
    signals: 0,
    queue: { current: [] },
    openSession: (id) => target.opened.push(id),
    setSignal: (next) => {
      target.signals = next(target.signals);
    },
  };
  return target;
}

test("links queue behind the ones already waiting, and only a non-empty batch wakes the reader", () => {
  const target = incoming();
  queueDeeplinks(target.queue, target.setSignal, ["a", "b"]);
  queueDeeplinks(target.queue, target.setSignal, []);
  queueDeeplinks(target.queue, target.setSignal, ["c"]);
  assert.deepEqual(target.queue.current, ["a", "b", "c"]);
  assert.equal(target.signals, 2);
});

test("a batch opens the last session it names once and queues every recipe link", () => {
  const target = incoming();
  openIncomingDeeplinks(["app://session/first", "app://recipes/one", "app://session/last", "app://recipes/two"], target);
  assert.deepEqual(target.opened, ["last"]);
  assert.deepEqual(target.queue.current, ["app://recipes/one", "app://recipes/two"]);
});

test("every queued link is opened once, in order, including one that arrives meanwhile", async () => {
  const queue = { current: ["a", "b"] };
  const opened = [];
  await drainDeeplinkQueue(
    queue,
    async (url) => {
      opened.push(url);
      if (url === "a") queue.current.push("c");
    },
    () => false,
  );
  assert.deepEqual(opened, ["a", "b", "c"]);
  assert.deepEqual(queue.current, []);
});

test("a stopped reader keeps what it has not opened", async () => {
  const queue = { current: ["a", "b", "c"] };
  const opened = [];
  let stopped = false;
  await drainDeeplinkQueue(
    queue,
    async (url) => {
      opened.push(url);
      stopped = true;
    },
    () => stopped,
  );
  assert.deepEqual(opened, ["a"]);
  assert.deepEqual(queue.current, ["b", "c"]);
});

test("two readers of one queue never open the same link", async () => {
  const queue = { current: ["a", "b", "c"] };
  const opened = [];
  const open = async (url) => {
    opened.push(url);
  };
  await Promise.all([drainDeeplinkQueue(queue, open, () => false), drainDeeplinkQueue(queue, open, () => false)]);
  assert.deepEqual([...opened].sort(), ["a", "b", "c"]);
});
