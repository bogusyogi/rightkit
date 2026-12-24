import { test } from "node:test";
import assert from "node:assert/strict";
import { STANDARD_DELIVERY_WIRE, appFilterOption, deliveryExportRow, isLocallyDeletable, recentDeliveryText, selectRecentDeliveries } from "../dist/history/delivery-row.js";
import { createFileTranscriptionPort } from "../dist/tauri/fileTranscriptionPort.js";

const config = { localDevice: "mac", knownDevices: ["mac", "iphone"], syncedSourceKind: "cloud_sync" };
const row = (id, kind = "pasted", device) => ({
  delivery_id: id, transcript: id, delivered_at_ms: 0, outcome: { kind }, source: device ? { kind: "x", device } : null,
});

test("recent rows are this device's, without excluded outcomes, capped", () => {
  const items = [row("a"), row("b", "cancelled"), row("c", "draft"), row("d", "pasted", "iphone"), row("e", "pasted", "mac")];
  const ids = (options) => selectRecentDeliveries(items, config, options).map((r) => r.delivery_id);
  assert.deepEqual(ids({ excludeKinds: ["cancelled", "draft"] }), ["a", "e"]);
  assert.deepEqual(ids({ excludeKinds: [], limit: 2 }), ["a", "b"]);
});

test("original text is shown only when asked for and present", () => {
  const edited = { ...row("a"), raw_transcript: "raw" };
  assert.deepEqual(recentDeliveryText(edited, false), { hasAiEdit: true, shownText: "a" });
  assert.deepEqual(recentDeliveryText(edited, true), { hasAiEdit: true, shownText: "raw" });
  assert.deepEqual(recentDeliveryText(row("a"), true), { hasAiEdit: false, shownText: "a" });
});

test("transcription port uses the named commands", async () => {
  const calls = [];
  const invoke = async (command, args) => void calls.push([command, args]);
  const dialog = async () => ({ pickFile: async () => "f", pickSavePath: async (options) => JSON.stringify(options) });
  const names = { transcribe: "t", copyText: "c", writeText: "w" };
  const port = createFileTranscriptionPort({ invoke, commands: names, onDragDrop: async () => () => {}, dialog });
  await port.transcribe("p");
  await port.copyText("x");
  await port.writeText("p", "y");
  assert.equal(port.openPermissionSettings, undefined);
  assert.equal(await port.pickFile(), "f");
  assert.deepEqual(JSON.parse(await port.pickSavePath("a.txt", "txt")), { defaultPath: "a.txt", filters: [{ name: "TXT", extensions: ["txt"] }] });
  assert.deepEqual(calls, [["t", { path: "p" }], ["c", { text: "x" }], ["w", { path: "p", contents: "y" }]]);
});

test("a synced record offers no app filter, and an export row keeps only a differing original", () => {
  const rows = { ...config, fileSourceKind: "file", cancelledKind: "cancelled", deviceLabels: {}, thisDeviceName: () => "", labels: { synced: "s", unknownApp: "u", outcomes: { pasted: "p" } } };
  const item = { ...row("a"), target: { process_name: "code.exe" } };
  assert.deepEqual(appFilterOption(item, rows), ["code.exe", "Code"]);
  assert.equal(appFilterOption({ ...item, source: { kind: "cloud_sync" } }, rows), null);
  assert.deepEqual(deliveryExportRow(item, rows), { time: "1970-01-01T00:00:00.000Z", app: "Code", status: "p", text: "a", original: "" });
  assert.equal(deliveryExportRow({ ...item, raw_transcript: "raw" }, rows).original, "raw");
});

test("under the store's wire values only this computer's own rows may be deleted", () => {
  const deletable = (source) => isLocallyDeletable({ ...row("a"), source }, STANDARD_DELIVERY_WIRE);
  assert.equal(deletable(null), true);
  assert.equal(deletable({ kind: "file_transcription" }), true);
  assert.equal(deletable({ kind: "cloud_sync" }), false);
  assert.equal(deletable({ kind: "cloud_sync", device: "iPhone" }), false);
  assert.equal(deletable({ kind: "cloud_sync", device: "Mac" }), true);
});
