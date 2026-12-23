import { test } from "node:test";
import assert from "node:assert/strict";
import { createSettingsStore, sharedSettingsStore } from "../dist/store.js";

const settle = () => new Promise((resolve) => setImmediate(resolve));

function deferred() {
  let resolve;
  let reject;
  const promise = new Promise((yes, no) => {
    resolve = yes;
    reject = no;
  });
  return { promise, resolve, reject };
}

/** Every load and patch waits until the test settles it. */
function manualBackend() {
  const loads = [];
  const patches = [];
  return {
    loads,
    patches,
    load() {
      const call = deferred();
      loads.push(call);
      return call.promise;
    },
    patch() {
      const call = deferred();
      patches.push(call);
      return call.promise;
    },
  };
}

function seeded(values) {
  const backend = manualBackend();
  const store = createSettingsStore(backend);
  store.seed({ values, revision: 1 });
  return { backend, store };
}

test("settings writes serialize so newer writes persist after older success or failure", async () => {
  for (const olderOutcome of ["success", "failure"]) {
    const { backend, store } = seeded({ volume: 50 });
    const older = store.write({ volume: 20 });
    const newer = store.write({ volume: 80 });
    await settle();
    assert.equal(backend.patches.length, 1);
    if (olderOutcome === "success") backend.patches[0].resolve({ values: { volume: 20 }, revision: 2 });
    else backend.patches[0].reject(new Error("older slider write failed"));
    await older;
    await settle();
    assert.equal(backend.patches.length, 2);
    assert.deepEqual(store.getState().values, { volume: 80 });
    backend.patches[1].resolve({ values: { volume: 80 }, revision: 3 });
    assert.equal((await newer).ok, true);
    assert.deepEqual(store.getState().values, { volume: 80 });
    // Only a failed write makes the store read the document again.
    assert.equal(backend.loads.length, olderOutcome === "success" ? 0 : 1);
  }
});

test("latest settings failure reconciles after older different-key writes settle", async () => {
  const { backend, store } = seeded({ theme: "dark", volume: 50 });
  const olderTheme = store.write({ theme: "light" });
  const newerVolume = store.write({ volume: 80 });
  await settle();
  backend.patches[0].resolve({ values: { theme: "light", volume: 50 }, revision: 2 });
  await olderTheme;
  await settle();
  assert.equal(backend.loads.length, 0);
  backend.patches[1].reject(new Error("latest volume write failed"));
  assert.equal((await newerVolume).ok, false);
  assert.equal(backend.loads.length, 1);
  backend.loads[0].resolve({ values: { theme: "dark", volume: 50 }, revision: 3 });
  await settle();
  assert.deepEqual(store.getState().values, { theme: "dark", volume: 50 });
});

test("a late consumer refetches instead of joining a load made stale by a write", async () => {
  const backend = manualBackend();
  const store = createSettingsStore(backend);
  const first = store.load();
  const write = store.write({ theme: "light" });
  await settle();
  backend.patches[0].resolve({ values: { theme: "light" }, revision: 2 });
  await write;
  const late = store.refresh();
  assert.equal(backend.loads.length, 2);
  backend.loads[0].resolve({ values: { theme: "dark" }, revision: 1 });
  backend.loads[1].resolve({ values: { theme: "light" }, revision: 2 });
  await Promise.all([first, late]);
  assert.deepEqual(store.getState().values, { theme: "light" });
});

test("a failed same-key write rolls back to the immediately prior stored value when the reload fails", async () => {
  const { backend, store } = seeded({ volume: 50, theme: "dark" });
  const older = store.write({ volume: 20 });
  const newer = store.write({ volume: 80 });
  await settle();
  backend.patches[0].resolve({ values: { volume: 20, theme: "dark" }, revision: 2 });
  await older;
  await settle();
  backend.patches[1].reject(new Error("latest slider write failed"));
  assert.equal((await newer).ok, false);
  backend.loads[0].reject(new Error("authoritative reload failed"));
  await settle();
  assert.deepEqual(store.getState().values, { volume: 20, theme: "dark" });
});

test("a failed different-key write preserves the earlier successful one when the reload fails", async () => {
  const { backend, store } = seeded({ theme: "dark", volume: 50 });
  const theme = store.write({ theme: "light" });
  const volume = store.write({ volume: 80 });
  await settle();
  backend.patches[0].resolve({ values: { theme: "light", volume: 50 }, revision: 2 });
  await theme;
  await settle();
  backend.patches[1].reject(new Error("latest volume write failed"));
  assert.equal((await volume).ok, false);
  backend.loads[0].reject(new Error("authoritative reload failed"));
  await settle();
  assert.deepEqual(store.getState().values, { theme: "light", volume: 50 });
});

test("two consumers of one backend converge on the stored values after a failure", async () => {
  const backend = manualBackend();
  const storeA = sharedSettingsStore(backend);
  const storeB = sharedSettingsStore(backend);
  storeA.seed({ values: { theme: "dark", volume: 50 }, revision: 1 });
  let consumerA;
  let consumerB;
  storeA.subscribe(() => { consumerA = storeA.getState().values; });
  storeB.subscribe(() => { consumerB = storeB.getState().values; });

  const writeA = storeA.write({ volume: 20 });
  const writeB = storeB.write({ volume: 80 });
  await settle();
  backend.patches[0].resolve({ values: { theme: "light", volume: 20 }, revision: 2 });
  await writeA;
  await settle();
  backend.patches[1].reject(new Error("consumer B write failed"));
  assert.equal((await writeB).ok, false);
  backend.loads[0].reject(new Error("authoritative reload failed"));
  await settle();

  assert.deepEqual(consumerA, { theme: "light", volume: 20 });
  assert.deepEqual(consumerB, { theme: "light", volume: 20 });
});

test("a failed write cannot overwrite a newer same-key optimistic value", async () => {
  const { backend, store } = seeded({ volume: 50 });
  const failed = store.write({ volume: 80 });
  const newer = store.write({ volume: 90 });
  await settle();
  backend.patches[0].reject(new Error("write failed"));
  await failed;
  assert.deepEqual(store.getState().values, { volume: 90 });
  await settle();
  backend.patches[1].resolve({ values: { volume: 90 }, revision: 2 });
  await newer;
});

test("an unsubscribed listener hears no further settings updates", () => {
  const { store } = seeded({ theme: "dark" });
  const updates = [];
  const unsubscribe = store.subscribe(() => updates.push(store.getState().values));
  void store.write({ theme: "light" });
  unsubscribe();
  void store.write({ theme: "dark" });
  assert.deepEqual(updates, [{ theme: "light" }]);
});
