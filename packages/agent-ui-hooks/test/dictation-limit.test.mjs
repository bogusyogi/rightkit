// The recorder stops at its ten minutes; the hook must not stay on "recording".
import { test } from "node:test";
import assert from "node:assert/strict";
import { JSDOM } from "jsdom";

const dom = new JSDOM("<!doctype html><div id=root></div>", { url: "http://localhost/" });
for (const [key, value] of Object.entries({
  window: dom.window,
  document: dom.window.document,
  IS_REACT_ACT_ENVIRONMENT: true,
})) {
  Object.defineProperty(globalThis, key, { configurable: true, writable: true, value });
}

// The desktop bridge, as the webview has it.
const called = [];
const answers = { voice_availability: "ready", voice_dictation_stop: "what was said" };
dom.window.__TAURI_INTERNALS__ = {
  transformCallback: () => 1,
  invoke: async (command) => {
    called.push(command);
    return answers[command];
  },
};
dom.window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener: () => {} };

const { act, createElement } = await import("react");
const { createRoot } = await import("react-dom/client");
const { useDictation } = await import("@rightkit/agent-ui-hooks/hooks/useDictation");

test("a recording that reaches the ten minute limit is stopped and transcribed", async (t) => {
  const texts = [];
  let api;
  const Probe = () => {
    api = useDictation({ onText: (text) => texts.push(text) });
    return null;
  };
  const root = createRoot(document.getElementById("root"));
  await act(async () => root.render(createElement(Probe)));
  t.mock.timers.enable({ apis: ["setTimeout"] });
  await act(async () => api.toggle());
  assert.equal(api.phase, "recording");

  await act(async () => t.mock.timers.tick(10 * 60 * 1000 - 1));
  assert.equal(api.phase, "recording");
  await act(async () => t.mock.timers.tick(1));
  assert.ok(called.includes("voice_dictation_stop"));
  assert.deepEqual(texts, ["what was said"]);
  assert.equal(api.phase, "idle");
  await act(async () => root.unmount());
});
