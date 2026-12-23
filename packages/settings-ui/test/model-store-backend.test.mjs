import { test } from "node:test";
import assert from "node:assert/strict";
import { createModelStoreBackend, modelStoreCommands } from "../dist/model-store-backend.js";

const text = {
  ready: (size) => `Ready (${size})`,
  partial: "Repair needed",
  missing: "Not installed",
  noDownload: "No download",
  noCancel: "Cannot cancel",
  noRemove: "Cannot remove",
};
const model = (id, state, extra = {}) => ({ id, label: id, state, bytesOnDisk: 1024, sizeHintBytes: 2048, canDownload: true, inProgress: false, ...extra });

function backend(models) {
  const ensured = [];
  return { ensured, api: createModelStoreBackend({ status: async () => ({ models }), ensure: async (id) => { ensured.push(id); }, text }) };
}

test("each store state becomes the section's state, and a shared model is never removable", async () => {
  const { api } = backend([model("a", "ready"), model("b", "partial"), model("c", "missing"), model("d", "missing", { inProgress: true })]);
  const entries = await api.list();
  assert.deepEqual(entries.map((entry) => entry.state), ["installed", "missing", "missing", "downloading"]);
  assert.match(entries[0].description, /^Ready \(.+\)$/);
  assert.equal(entries[1].description, "Repair needed");
  assert.ok(entries.every((entry) => entry.shared === true && entry.removable === false && entry.active === false));
});

test("install refuses a model with no download unless it is already there", async () => {
  const { api, ensured } = backend([model("gone", "missing", { canDownload: false }), model("here", "ready", { canDownload: false }), model("new", "missing")]);
  await assert.rejects(api.install("gone"), /No download/);
  await api.install("here");
  await api.install("new");
  assert.deepEqual(ensured, ["here", "new"]);
  await assert.rejects(api.cancel("new"), /Cannot cancel/);
  await assert.rejects(api.remove("new"), /Cannot remove/);
});

test("the shell commands read without a deep check and repair one named model", async () => {
  const calls = [];
  const { status, ensure } = modelStoreCommands(async (command, args) => { calls.push([command, args]); });
  await status();
  await ensure("ocr");
  assert.deepEqual(calls, [["model_store_status", { deep: false }], ["model_store_ensure", { modelId: "ocr" }]]);
});
