import { afterEach, beforeEach, describe, it, mock } from "node:test";
import assert from "node:assert/strict";
import { createExitTransition, type ExitTransitionOptions } from "./exit.js";

beforeEach(() => mock.timers.enable({ apis: ["setTimeout"] }));
afterEach(() => mock.timers.reset());

const make = (over: ExitTransitionOptions = {}) => {
  const counts = { closed: 0, exitStart: 0 };
  const core = createExitTransition(() => ({ onClosed: () => void counts.closed++, onExitStart: () => void counts.exitStart++, ...over }));
  return { core, counts };
};

const held = () => {
  let resolve!: () => void;
  let reject!: (e: Error) => void;
  const promise = new Promise<void>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
};

describe("createExitTransition", () => {
  it("open, then closing, then closed after the default 80 ms", () => {
    const { core, counts } = make();
    assert.deepEqual(core.getState(), { phase: "open", pending: false });
    void core.close();
    assert.equal(core.getState().phase, "closing");
    assert.equal(counts.exitStart, 1);
    mock.timers.tick(79);
    assert.equal(counts.closed, 0);
    mock.timers.tick(1);
    assert.equal(core.getState().phase, "closed");
    assert.equal(counts.closed, 1);
  });

  it("exitMs 0 finishes at once; initialOpen false starts closed; a second close does nothing", () => {
    const instant = make({ exitMs: 0 });
    void instant.core.close();
    assert.equal(instant.core.getState().phase, "closed");
    assert.equal(instant.counts.closed, 1);
    assert.equal(make({ initialOpen: false }).core.getState().phase, "closed");
    const twice = make();
    void twice.core.close();
    void twice.core.close();
    assert.equal(twice.counts.exitStart, 1);
  });

  it("open() during the exit starts a fresh instance that the old timer cannot close", () => {
    const { core, counts } = make({ exitMs: 100 });
    void core.close();
    mock.timers.tick(60);
    core.open();
    mock.timers.tick(500);
    assert.equal(core.getState().phase, "open");
    assert.equal(counts.closed, 0);
    void core.close();
    mock.timers.tick(100);
    assert.equal(counts.closed, 1);
  });

  it("immediately: the exit starts, then the action runs synchronously; its rejection reaches the caller", async () => {
    const order: string[] = [];
    const { core } = make({ onExitStart: () => void order.push("exit") });
    void core.close(() => void order.push("action"));
    assert.deepEqual(order, ["exit", "action"]);
    const failing = make();
    await assert.rejects(failing.core.close(() => Promise.reject(new Error("boom"))), /boom/);
    assert.equal(failing.core.getState().phase, "closing");
  });

  it("settled: stays open and pending until the promise settles, then exits", async () => {
    const { core, counts } = make({ closeAfter: "settled" });
    const a = held();
    const done = core.close(() => a.promise);
    assert.deepEqual(core.getState(), { phase: "open", pending: true });
    assert.equal(counts.exitStart, 0);
    void core.close();
    a.resolve();
    await done;
    assert.deepEqual(core.getState(), { phase: "closing", pending: false });
    mock.timers.tick(80);
    assert.equal(core.getState().phase, "closed");
  });

  it("settled: a rejected, synchronous or missing action still closes", async () => {
    const rejected = make({ closeAfter: "settled" });
    await assert.rejects(rejected.core.close(() => Promise.reject(new Error("no"))), /no/);
    assert.equal(rejected.core.getState().phase, "closing");
    const sync = make({ closeAfter: "settled" });
    await sync.core.close(() => undefined);
    assert.equal(sync.core.getState().phase, "closing");
    const none = make({ closeAfter: "settled" });
    void none.core.close();
    assert.equal(none.core.getState().phase, "closing");
  });

  it("settled: a stale settle after open() does not close the new instance", async () => {
    const { core, counts } = make({ closeAfter: "settled" });
    const a = held();
    const done = core.close(() => a.promise);
    core.open();
    a.resolve();
    await done;
    assert.deepEqual(core.getState(), { phase: "open", pending: false });
    assert.equal(counts.exitStart, 0);
  });

  it("dispose clears the timer and orphans an in-flight settle", async () => {
    const a = make({ exitMs: 100 });
    void a.core.close();
    a.core.dispose();
    mock.timers.tick(1000);
    assert.equal(a.counts.closed, 0);
    const b = make({ closeAfter: "settled" });
    const h = held();
    const done = b.core.close(() => h.promise);
    b.core.dispose();
    h.resolve();
    await done;
    assert.equal(b.counts.exitStart, 0);
  });

  it("notifies subscribers on change only, and unsubscribes", () => {
    const { core } = make();
    const seen: string[] = [];
    const off = core.subscribe(() => void seen.push(core.getState().phase));
    core.open();
    void core.close();
    mock.timers.tick(80);
    off();
    core.open();
    assert.deepEqual(seen, ["closing", "closed"]);
  });

  it("reads options at call time, so exitMs can follow props", () => {
    let ms = 50;
    const core = createExitTransition(() => ({ exitMs: ms }));
    ms = 200;
    void core.close();
    mock.timers.tick(199);
    assert.equal(core.getState().phase, "closing");
    mock.timers.tick(1);
    assert.equal(core.getState().phase, "closed");
  });

  it("drop (default): an action passed while closing or pending is not run", async () => {
    let ran = 0;
    const action = () => void ran++;
    const a = make();
    void a.core.close();
    await a.core.close(action);
    const b = make({ closeAfter: "settled" });
    const h = held();
    const first = b.core.close(() => h.promise);
    await b.core.close(action);
    assert.equal(ran, 0);
    h.resolve();
    await first;
  });

  it("run: the action runs while closing or pending without repeating the close, but not once closed", async () => {
    let ran = 0;
    const action = () => void ran++;
    const a = make({ onActionWhileClosing: "run" });
    void a.core.close(() => undefined);
    await a.core.close(action);
    assert.equal(ran, 1);
    assert.equal(a.counts.exitStart, 1);
    const b = make({ closeAfter: "settled", onActionWhileClosing: "run" });
    const h = held();
    const first = b.core.close(() => h.promise);
    await b.core.close(action);
    assert.equal(ran, 2);
    h.resolve();
    await first;
    assert.equal(b.counts.exitStart, 1);
    const closed = make({ onActionWhileClosing: "run", exitMs: 0 });
    void closed.core.close();
    await closed.core.close(action);
    assert.equal(ran, 2);
  });
});

describe("onSyncThrow", () => {
  const boom = () => {
    throw new Error("sync");
  };
  for (const closeAfter of ["immediately", "settled"] as const) {
    it(`close (default), closeAfter ${closeAfter}: a synchronous throw becomes a rejection and the exit still starts`, async () => {
      const { core, counts } = make({ closeAfter });
      let p!: Promise<void>;
      assert.doesNotThrow(() => void (p = core.close(boom)));
      await assert.rejects(p, /sync/);
      assert.deepEqual(core.getState(), { phase: "closing", pending: false });
      assert.equal(counts.exitStart, 1);
    });

    it(`propagate, closeAfter ${closeAfter}: the throw reaches the caller and nothing starts`, () => {
      const { core, counts } = make({ closeAfter, onSyncThrow: "propagate" });
      let changes = 0;
      core.subscribe(() => void changes++);
      assert.throws(() => void core.close(boom), /sync/);
      assert.deepEqual(core.getState(), { phase: "open", pending: false });
      assert.equal(counts.exitStart, 0);
      assert.equal(changes, 0);
      void core.close(() => undefined);
      assert.ok(core.getState().phase === "closing" || core.getState().pending);
    });
  }

  it("propagate also reaches the caller with the run-while-closing option", () => {
    const { core } = make({ onSyncThrow: "propagate", onActionWhileClosing: "run" });
    void core.close();
    assert.throws(() => void core.close(boom), /sync/);
  });
});

describe("dismissWhilePending", () => {
  const exit = () => make({ closeAfter: "settled", dismissWhilePending: "exit" });

  it("ignore (default): a plain dismiss while an action is pending is dropped", async () => {
    const { core, counts } = make({ closeAfter: "settled" });
    const a = held();
    const first = core.close(() => a.promise);
    await core.close();
    assert.deepEqual(core.getState(), { phase: "open", pending: true });
    assert.equal(counts.exitStart, 0);
    a.resolve();
    await first;
    assert.equal(core.getState().phase, "closing");
  });

  it("exit: the exit starts at once and the action settling mid-exit starts no second one", async () => {
    const { core, counts } = exit();
    const a = held();
    const first = core.close(() => a.promise);
    await core.close();
    assert.deepEqual(core.getState(), { phase: "closing", pending: false });
    mock.timers.tick(40);
    a.resolve();
    await first;
    assert.equal(core.getState().phase, "closing");
    mock.timers.tick(40);
    assert.equal(core.getState().phase, "closed");
    assert.deepEqual(counts, { closed: 1, exitStart: 1 });
  });

  it("exit: a rejection after the exit completed rejects the original close, reopens nothing and notifies no one", async () => {
    const { core, counts } = exit();
    const a = held();
    const first = core.close(() => a.promise);
    void core.close();
    mock.timers.tick(80);
    let changes = 0;
    core.subscribe(() => void changes++);
    a.reject(new Error("late"));
    await assert.rejects(first, /late/);
    assert.deepEqual(core.getState(), { phase: "closed", pending: false });
    assert.equal(changes, 0);
    assert.equal(counts.closed, 1);
  });

  it("exit: a new open() orphans the old settle, and an action passed while pending is still dropped", async () => {
    const { core } = exit();
    const a = held();
    let ran = 0;
    const first = core.close(() => a.promise);
    await core.close(() => void ran++);
    assert.equal(ran, 0);
    assert.equal(core.getState().pending, true);
    core.open();
    a.resolve();
    await first;
    assert.deepEqual(core.getState(), { phase: "open", pending: false });
  });
});

describe("closeOn", () => {
  const opts = { closeAfter: "settled", onActionWhileClosing: "run" } as const;

  it("first-settled: the second action settling first starts the one exit; a rejection rejects only its own promise", async () => {
    const { core, counts } = make({ ...opts, closeOn: "first-settled" });
    const a = held();
    const first = core.close(() => a.promise);
    await assert.rejects(core.close(() => Promise.reject(new Error("x"))), /x/);
    assert.deepEqual(core.getState(), { phase: "closing", pending: false });
    a.resolve();
    await first;
    mock.timers.tick(80);
    assert.deepEqual(counts, { closed: 1, exitStart: 1 });
  });

  it("first-settled: a settle after a new open() does not close the new instance", async () => {
    const { core, counts } = make({ ...opts, closeOn: "first-settled" });
    const a = held();
    const b = held();
    void core.close(() => a.promise);
    const second = core.close(() => b.promise);
    core.open();
    b.resolve();
    await second;
    assert.deepEqual(core.getState(), { phase: "open", pending: false });
    assert.equal(counts.exitStart, 0);
  });

  it("original-settled (default): the second action settling leaves the transition pending", async () => {
    const { core, counts } = make(opts);
    const a = held();
    const first = core.close(() => a.promise);
    await core.close(() => Promise.resolve());
    assert.equal(counts.exitStart, 0);
    assert.deepEqual(core.getState(), { phase: "open", pending: true });
    a.resolve();
    await first;
    assert.equal(counts.exitStart, 1);
  });
});
