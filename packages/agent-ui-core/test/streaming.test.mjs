import { test, mock } from "node:test";
import assert from "node:assert/strict";
import {
  appendProtocolEvent,
  appendTranscriptMessage,
  computeHighWaterSeqFromTranscript,
  createStreamReconciler,
  isTerminalStreamEvent,
  shouldFlushBeforeEvent,
} from "../dist/lib/daemon/streamReconcile.js";
import { STREAM_DELTA_FLUSH_MS, StreamDeltaBatcher } from "../dist/lib/streamDeltaBatcher.js";
import { createGitIndexMutationQueue } from "../dist/lib/git/gitIndexMutationQueue.js";

const createdAt = "2026-08-29T00:00:00Z";
const event = ($kind, seq, sessionId = "s1") => ({ $kind, seq, sessionId, createdAt });
const user = (id) => ({ $kind: "user", id, createdAt, content: id, pinned: false });

test("transcript rows dedupe by message id, events by sequence; internal rows are dropped", () => {
  const first = user("message-7");
  const rows = appendTranscriptMessage([first], { ...first, content: "replayed" });
  assert.deepEqual(rows, [first]);
  assert.equal(appendTranscriptMessage([first], user("message-8")).length, 2);
  const internal = { $kind: "assistant", id: "blueprint-init-1", createdAt, content: "internal", toolCalls: [], pinned: false };
  assert.deepEqual(appendTranscriptMessage([], internal), []);
  const started = event("sessionStarted", 4);
  assert.deepEqual(appendProtocolEvent([started], { ...started, title: "changed" }), [started]);
  assert.equal(appendProtocolEvent([started], event("sessionTurnFinished", 5)).length, 2);
});

test("the transcript cursor and flush boundaries", () => {
  const ids = ["message-12", "assistant:18", "tool:call:21", "unparseable-id", "message-4"];
  assert.equal(computeHighWaterSeqFromTranscript(ids.map(user)), 21);
  ["sessionTurnFinished", "runInterrupted", "runFailed", "budgetExceeded"].forEach((kind) =>
    assert.equal(isTerminalStreamEvent(event(kind, 1)), true, kind),
  );
  assert.equal(shouldFlushBeforeEvent(event("assistantMessageCompleted", 1)), true);
  assert.equal(shouldFlushBeforeEvent(event("toolCallStarted", 2)), true);
  assert.equal(shouldFlushBeforeEvent(event("usageUpdated", 3)), false);
});

test("only new frames of the active session and generation are accepted", () => {
  const reconciler = createStreamReconciler();
  const scope = reconciler.openSession("s1", 4);
  assert.equal(reconciler.accept(event("sessionStarted", 4), scope), false);
  assert.equal(reconciler.accept(event("toolCallStarted", 5), scope), true);
  assert.equal(reconciler.accept(event("toolCallStarted", 5), scope), false);
  assert.equal(reconciler.accept(event("toolCallStarted", 6, "s2"), scope), false);
  assert.equal(reconciler.snapshot().lastSeq, 5);
  const reopened = reconciler.openSession("s1");
  assert.equal(reconciler.accept(event("toolCallStarted", 1), scope), false);
  assert.equal(reconciler.accept(event("toolCallStarted", 1), reopened), true);
});

test("a catch-up page is sorted and each event admitted once", () => {
  const reconciler = createStreamReconciler();
  const scope = reconciler.seedFromTranscript("s1", [user("message-3")]);
  const seen = [];
  const page = [event("toolCallStarted", 5), event("toolCallStarted", 4), event("toolCallStarted", 5)];
  assert.equal(reconciler.acceptHistory(page, (frame) => seen.push(frame.seq), scope).length, 2);
  assert.deepEqual(seen, [4, 5]);
});

test("live events that share a stored event's number are all accepted and move no cursor", () => {
  const reconciler = createStreamReconciler();
  const scope = reconciler.openSession("s1", 4);
  for (const kind of ["assistantDelta", "assistantDelta", "toolOutputDelta", "toolArgumentsPartial", "persistenceFailed"]) {
    assert.equal(reconciler.accept(event(kind, 4), scope), true, kind);
  }
  // A delta sent before event 5 is stored already carries 5.
  assert.equal(reconciler.accept(event("assistantDelta", 5), scope), true);
  assert.equal(reconciler.snapshot().lastSeq, 4);
  assert.equal(reconciler.accept(event("toolApprovalRequested", 5), scope), true);
  assert.deepEqual(appendProtocolEvent([], event("assistantDelta", 5)), []);
});

// The batcher only needs these four functions of a window; frames are parked until the test runs them.
async function withTimers(run) {
  const frames = [];
  mock.timers.enable({ apis: ["setTimeout"] });
  globalThis.window = {
    setTimeout: (...args) => setTimeout(...args),
    clearTimeout: (handle) => clearTimeout(handle),
    requestAnimationFrame: (callback) => frames.push(callback),
    cancelAnimationFrame: () => {},
  };
  try {
    await run(frames);
  } finally {
    delete globalThis.window;
    mock.timers.reset();
  }
}
function batcher(options = {}) {
  const batches = [];
  const made = new StreamDeltaBatcher({
    onFlush: (sessionId, deltas) => batches.push([sessionId, deltas.map((d) => `${d.type}:${d.text}`)]),
    ...options,
  });
  return [made, batches];
}

test("adjacent deltas coalesce per session in order, on a timer even with frames parked", () =>
  withTimers(() => {
    const [b, batches] = batcher({ now: () => 0 });
    b.enqueue("s1", "assistant", "one");
    b.enqueue("s1", "assistant", " two");
    b.enqueue("s1", "reasoning", "think");
    b.enqueue("s2", "assistant", "other");
    assert.deepEqual(batches, []);
    mock.timers.tick(STREAM_DELTA_FLUSH_MS);
    assert.deepEqual(batches, [
      ["s1", ["assistant:one two", "reasoning:think"]],
      ["s2", ["assistant:other"]],
    ]);
  }));

test("an explicit flush or dispose delivers once and cancels the timer", () =>
  withTimers(() => {
    for (const finish of [(b) => b.flush("s1"), (b) => (b.dispose(), b.dispose())]) {
      const [b, batches] = batcher();
      b.enqueue("s1", "assistant", "last");
      finish(b);
      mock.timers.tick(STREAM_DELTA_FLUSH_MS * 20);
      assert.deepEqual(batches, [["s1", ["assistant:last"]]]);
      assert.equal(b.pending, false);
    }
  }));

test("the next gap adapts to an expensive render frame", () =>
  withTimers((frames) => {
    let now = 1000;
    const [b, batches] = batcher({ now: () => now });
    b.enqueue("s1", "assistant", "first");
    mock.timers.tick(1);
    now = 1100;
    frames.shift()(1040);
    b.enqueue("s1", "assistant", "second");
    mock.timers.tick(79);
    assert.equal(batches.length, 1);
    mock.timers.tick(1);
    assert.equal(batches.length, 2);
  }));

const settle = () => new Promise((resolve) => setImmediate(resolve));
function queueWith(runMutation, onError = () => {}) {
  const completed = [];
  const queue = createGitIndexMutationQueue({
    runMutation,
    onMutationComplete: () => {},
    onMutationError: onError,
    onPathsComplete: (paths) => completed.push(paths),
    scheduleFlush: () => queue.flush(),
  });
  const add = (direction, paths, rollback) =>
    queue.enqueue({ directory: "/repo", direction, paths: new Set(paths), rollback });
  return { queue, add, completed };
}

test("consecutive git index changes in one direction coalesce", async () => {
  const calls = [];
  const { queue, add } = queueWith(async ({ direction, paths }) => calls.push([direction, paths]));
  add("stage", ["a.ts"]);
  add("stage", ["b.ts", "a.ts"]);
  queue.flush();
  await settle();
  assert.deepEqual(calls, [["stage", ["a.ts", "b.ts"]]]);
});

test("stage then unstage run one at a time, in order", async () => {
  const calls = [];
  let release;
  const { queue, add } = queueWith(({ direction }) => {
    calls.push(direction);
    return calls.length === 1 ? new Promise((resolve) => (release = resolve)) : Promise.resolve();
  });
  add("stage", ["a.ts"]);
  add("unstage", ["a.ts"]);
  queue.flush();
  queue.flush();
  await settle();
  assert.deepEqual(calls, ["stage"]);
  assert.equal(queue.isRunning(), true);
  release();
  await settle();
  assert.deepEqual(calls, ["stage", "unstage"]);
});

test("a failed git index change is reported with its rollback, and the queue continues", async () => {
  let count = 0;
  let rolledBack = false;
  const errors = [];
  const { queue, add, completed } = queueWith(
    async () => {
      if (++count === 1) throw new Error("stage failed");
    },
    (mutation, error) => (mutation.rollback?.(), errors.push(error)),
  );
  add("stage", ["a.ts"], () => (rolledBack = true));
  add("unstage", ["b.ts"]);
  queue.flush();
  await settle();
  await settle();
  assert.equal(errors.length, 1);
  assert.equal(rolledBack, true);
  assert.deepEqual(completed, [["a.ts"], ["b.ts"]]);
});
