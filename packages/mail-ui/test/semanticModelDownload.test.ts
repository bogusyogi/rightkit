import test, { mock } from "node:test";
import assert from "node:assert/strict";
import { createSemanticModelDownload, MODEL_RETRY_MS, type SemanticModelDownloadDeps } from "../src/lib/semanticModelDownload";
import type { SemanticIndexStatus, SemanticModelStatus } from "../src/lib/ipc/semantic";

/** The engine's answers, changeable between attempts, and what was asked of it. */
function engine() {
  const model: SemanticModelStatus = { installed: false, runtime_available: true, metered: false };
  const state = { canInstall: true, model, answer: {} as unknown, fail: false, installs: 0, asked: 0, errors: 0 };
  const deps: SemanticModelDownloadDeps = {
    indexStatus: async () => {
      state.asked += 1;
      return { can_install: state.canInstall } as SemanticIndexStatus;
    },
    modelStatus: async () => state.model,
    install: async () => {
      state.installs += 1;
      if (state.fail) throw new Error("disk full");
      return state.answer;
    },
    onError: () => { state.errors += 1; },
  };
  return { state, download: createSemanticModelDownload(deps) };
}

const settle = async () => { for (let i = 0; i < 10; i += 1) await Promise.resolve(); };
const anHour = async () => { mock.timers.tick(MODEL_RETRY_MS); await settle(); };

test.beforeEach(() => mock.timers.enable({ apis: ["setTimeout"] }));
test.afterEach(() => mock.timers.reset());

test("a missing model is downloaded once and never asked about again", async () => {
  const { state, download } = engine();
  await download.start();
  await download.start();
  await anHour();
  assert.deepEqual([state.installs, state.asked], [1, 1]);
});

test("nothing is downloaded when it is here, cannot be used or has no source", async () => {
  for (const change of [
    (s: ReturnType<typeof engine>["state"]) => { s.model = { ...s.model, installed: true }; },
    (s: ReturnType<typeof engine>["state"]) => { s.model = { ...s.model, runtime_available: false }; },
    (s: ReturnType<typeof engine>["state"]) => { s.canInstall = false; },
  ]) {
    const { state, download } = engine();
    change(state);
    await download.start();
    await anHour();
    assert.deepEqual([state.installs, state.asked], [0, 1]);
  }
});

test("a metered connection waits an hour", async () => {
  const { state, download } = engine();
  state.model = { ...state.model, metered: true };
  await download.start();
  assert.equal(state.installs, 0);
  state.model = { ...state.model, metered: false };
  await anHour();
  assert.equal(state.installs, 1);
});

test("a failed download, and one that somebody else started, are looked at again", async () => {
  const { state, download } = engine();
  state.fail = true;
  await download.start();
  assert.equal(state.errors, 1);
  state.fail = false;
  state.answer = null;
  await anHour();
  assert.equal(state.installs, 2);
  state.answer = {};
  await anHour();
  await anHour();
  assert.equal(state.installs, 3);
});

test("an earlier start replaces the waiting retry, and stop drops it", async () => {
  const { state, download } = engine();
  state.model = { ...state.model, metered: true };
  await download.start();
  await download.start();
  await anHour();
  assert.equal(state.asked, 3, "one retry, not two");
  download.stop();
  await anHour();
  assert.equal(state.asked, 3);
});

test("a running attempt is not doubled, and leaves no retry behind when it was stopped", async () => {
  const { state, download } = engine();
  state.model = { ...state.model, metered: true };
  const running = download.start();
  await download.start();
  assert.equal(state.asked, 1);
  download.stop();
  await running;
  await anHour();
  assert.equal(state.asked, 1);
});
