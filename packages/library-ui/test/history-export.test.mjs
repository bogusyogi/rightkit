import { test } from "node:test";
import assert from "node:assert/strict";
import { createHistoryExport } from "../dist/history/history-controller.js";

const names = { history: "app-history", diagnostics: "app-diagnostics" };
const json = { name: "JSON", extension: "json" };
const client = (path, calls) => ({
  pickPath: async (options) => { calls.push(options.defaultPath); return path; },
  exportAll: async () => 9,
  writeText: async (file, text) => { calls.push([file, text]); },
  exportDiagnostics: async () => { throw "disk full"; },
});

test("a selection is written, everything is exported by the host, and a cancelled dialog reports nothing", async () => {
  const calls = [];
  const history = createHistoryExport(client("out.json", calls), names);
  assert.deepEqual(await history.run(json, { count: 2, contents: () => "[]" }), { kind: "exportedSelected", count: 2 });
  assert.deepEqual(calls[1], ["out.json", "[]"]);
  assert.match(calls[0], /^app-history-\d{4}-\d\d-\d\d\.json$/);
  assert.deepEqual(await history.run(json, null), { kind: "exportedAll", count: 9 });
  assert.deepEqual(await history.diagnostics(), { kind: "diagnosticsFailed", reason: "disk full" });
  assert.equal(await createHistoryExport(client(null, []), names).run(json, null), null);
});
