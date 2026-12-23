import { test } from "node:test";
import assert from "node:assert/strict";
import { altModelCardStatus, localModelCard, replacementOffer } from "../dist/speech-models.js";
import { createModelUpdateStore, modelUpdatePercent } from "../dist/model-update-store.js";
import { formatDownloadSize } from "../dist/primitives.js";

const installed = { installed: true };
const card = (over) => localModelCard({ status: installed, isActiveLane: true, usesAlt: false, downloading: false, loaded: true, ...over });

test("local model card states", () => {
  assert.deepEqual(card({}), { active: true, selectDisabled: false, status: "active" });
  assert.equal(card({ usesAlt: true }).status, "ready");
  assert.deepEqual(card({ status: undefined }), { active: true, selectDisabled: true, status: "checking" });
  assert.equal(card({ status: { installed: false } }).status, "download");
  assert.equal(card({ status: { installed: false }, downloading: true }).status, null);
  assert.equal(card({ loaded: false }).selectDisabled, true);
});

test("alternate model card status and replacement offer", () => {
  const status = (value, over) => altModelCardStatus({ pro: true, status: value, usesAlt: false, downloading: false, ...over });
  assert.equal(status({ installed: true, prepared: true }, { pro: false }), "pro");
  assert.equal(status({ installed: true, prepared: true }, { usesAlt: true }), "active");
  assert.equal(status({ installed: true, prepared: true }), "ready");
  assert.equal(status({ installed: true, prepared: false }), "prepare");
  assert.equal(status({ installed: false, prepared: false }), "download");
  assert.equal(status({ installed: false, prepared: false }, { downloading: true }), null);
  assert.equal(replacementOffer(true, false), "progress");
  assert.equal(replacementOffer(false, false), "download");
  assert.equal(replacementOffer(false, true), null);
});

test("cancel dismisses a prompt and only hides a later view", () => {
  const calls = [];
  const store = createModelUpdateStore({
    invoke: async (command) => void calls.push(command),
    listen: async () => () => {},
    backend: "b",
    modelLabel: "m",
    commands: { download: "download", dismiss: "dismiss" },
    progressEvent: "progress",
    notReadyMessage: "n",
    unknownErrorMessage: "u",
  });
  store.open();
  store.cancel();
  assert.deepEqual(calls, ["dismiss"]);
  assert.equal(store.get().status, "closed");
  store.cancel();
  assert.deepEqual(calls, ["dismiss"]);
});

test("progress and size", () => {
  assert.equal(modelUpdatePercent({ phase: "starting", pct: 0 }), undefined);
  assert.equal(modelUpdatePercent({ phase: "downloading", pct: 40 }), 40);
  assert.equal(formatDownloadSize(0), "");
  assert.notEqual(formatDownloadSize(1000), "");
});
