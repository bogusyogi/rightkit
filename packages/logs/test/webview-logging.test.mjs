import { test } from "node:test";
import assert from "node:assert/strict";
import { installWebviewLogging } from "../dist/index.js";

test("webview logging starts once per window and flushes when the page goes away", async () => {
  const lines = [];
  let flushes = 0;
  const listeners = {};
  const target = { addEventListener: (type, listener) => { listeners[type] = listener; }, removeEventListener() {} };
  const options = {
    logs: { info: (event, fields) => lines.push(["info", event, fields]), warn: (event, fields) => lines.push(["warn", event, fields]), flush: async () => { flushes += 1; } },
    invoke: async () => undefined,
    surface: "main",
    deviceId: async () => { throw new Error("none"); },
    target,
  };
  installWebviewLogging(options);
  installWebviewLogging(options);
  await new Promise((resolve) => setImmediate(resolve));
  assert.deepEqual(lines, [["info", "webview_started", { surface: "main" }], ["warn", "device_id_unavailable", { surface: "main" }]]);
  listeners.pagehide();
  assert.equal(flushes, 1);
  assert.equal(typeof listeners.error, "function");
});
