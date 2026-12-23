import test from "node:test";
import assert from "node:assert/strict";
import {
  enqueueSettingWrite,
  saveSetting,
  settleSettingWrites,
} from "../src/lib/settingsWriteQueue";

function deferred() {
  let resolve!: () => void;
  let reject!: (e: unknown) => void;
  const promise = new Promise<void>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

test("writes for one key run strictly in order", async () => {
  const log: string[] = [];
  const a = deferred();
  const p1 = enqueueSettingWrite("k", async () => {
    log.push("a:start");
    await a.promise;
    log.push("a:end");
  });
  const p2 = enqueueSettingWrite("k", async () => {
    log.push("b:start");
  });
  await Promise.resolve();
  assert.deepEqual(log, ["a:start"]);
  a.resolve();
  await Promise.all([p1, p2]);
  assert.deepEqual(log, ["a:start", "a:end", "b:start"]);
});

test("a failed write does not block the next one", async () => {
  const p1 = enqueueSettingWrite("k2", () => Promise.reject(new Error("boom")));
  await assert.rejects(p1);
  assert.equal(await enqueueSettingWrite("k2", async () => 7), 7);
});

test("settleSettingWrites waits for an in-flight save before a refresh reads", async () => {
  let backend = false;
  let store = false;
  const gate = deferred();
  void saveSetting({
    key: "flag",
    optimistic: () => {
      store = true;
    },
    write: async () => {
      await gate.promise;
      backend = true;
    },
    read: async () => backend,
    apply: (v) => {
      store = v;
    },
  });
  let refreshed: boolean | null = null;
  const refresh = settleSettingWrites().then(async () => {
    refreshed = backend; // what refreshStaticSettings would read
    store = refreshed;
  });
  await Promise.resolve();
  assert.equal(refreshed, null, "refresh must not read while save is in flight");
  gate.resolve();
  await refresh;
  assert.equal(refreshed, true);
  assert.equal(store, true);
});

test("rapid toggles commit in order and settle on the last value", async () => {
  let backend = true;
  const applied: boolean[] = [];
  const gate = deferred();
  const save = (v: boolean, g?: Promise<void>) =>
    saveSetting({
      key: "toggle",
      write: async () => {
        if (g) await g;
        backend = v;
      },
      read: async () => backend,
      apply: (c) => applied.push(c),
    });
  const p1 = save(false, gate.promise);
  const p2 = save(true);
  gate.resolve();
  await Promise.all([p1, p2]);
  assert.equal(backend, true);
  assert.deepEqual(applied, [true], "only the newest write reconciles");
});

test("failure reverts to the confirmed value and reports the error", async () => {
  const backend = true;
  let store = false; // optimistic
  let error: unknown = null;
  await saveSetting({
    key: "fail",
    optimistic: () => {
      store = false;
    },
    write: () => Promise.reject(new Error("nope")),
    read: async () => backend,
    apply: (v) => {
      store = v;
    },
    onError: (e) => {
      error = e;
    },
  });
  assert.equal(store, true);
  assert.match(String(error), /nope/);
});
