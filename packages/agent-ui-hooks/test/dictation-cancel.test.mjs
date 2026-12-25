// A cancel that arrives while the microphone is opening still closes it.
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

// The desktop bridge, as the webview has it; the test decides when a start answers.
const called = [];
let opening;
dom.window.__TAURI_INTERNALS__ = {
  transformCallback: () => 1,
  invoke: (command) => {
    called.push(command);
    if (command === "voice_dictation_start") {
      return new Promise((resolve, reject) => {
        opening = { resolve, reject };
      });
    }
    return Promise.resolve(command === "voice_availability" ? "ready" : undefined);
  },
};
dom.window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener: () => {} };

const { act, createElement } = await import("react");
const { createRoot } = await import("react-dom/client");
const { useDictation } = await import("@rightkit/agent-ui-hooks/hooks/useDictation");

async function unmountWhileOpening() {
  called.length = 0;
  let api;
  const Probe = () => {
    api = useDictation({ onText: () => {} });
    return null;
  };
  const root = createRoot(document.getElementById("root"));
  await act(async () => root.render(createElement(Probe)));
  await act(async () => api.toggle());
  await act(async () => root.unmount());
  assert.ok(!called.includes("voice_dictation_cancel"));
}

test("a cancel during a start is applied when the microphone has opened", async () => {
  await unmountWhileOpening();
  await act(async () => opening.resolve());
  assert.ok(called.includes("voice_dictation_cancel"));
});

test("a cancel during a refused start leaves another recording alone", async () => {
  await unmountWhileOpening();
  await act(async () => opening.reject({ code: "mic_busy" }));
  assert.ok(!called.includes("voice_dictation_cancel"));
});
