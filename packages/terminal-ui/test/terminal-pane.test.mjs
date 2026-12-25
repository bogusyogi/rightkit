import { afterEach, beforeEach, test } from "node:test";
import assert from "node:assert/strict";
import { createElement, useState } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { useTerminalOverlay } from "@rightkit/terminal-ui/hooks/useTerminalOverlay";
import { terminalControls, useTerminalPaneLayout } from "@rightkit/terminal-ui/hooks/useTerminalPaneLayout";

const KEY = "cr.terminalPane.width.v1";
const real = {};
let stored;

beforeEach(() => {
  for (const name of ["window", "localStorage"]) real[name] = Object.getOwnPropertyDescriptor(globalThis, name);
  stored = new Map();
  Object.defineProperty(globalThis, "localStorage", {
    configurable: true,
    value: {
      getItem: (key) => stored.get(key) ?? null,
      setItem: (key, value) => stored.set(key, String(value)),
      removeItem: (key) => stored.delete(key),
    },
  });
  Object.defineProperty(globalThis, "window", { configurable: true, writable: true, value: { innerWidth: 1280 } });
});

afterEach(() => {
  for (const name of ["window", "localStorage"]) {
    if (real[name]) Object.defineProperty(globalThis, name, real[name]);
    else delete globalThis[name];
  }
});

const running = {
  id: "proc-1",
  command: "example serve",
  kind: "terminal",
  backendId: "local",
  statusLabel: "Running",
  controlMode: "interactive",
};

function separator() {
  let values;
  renderToStaticMarkup(createElement(function Probe() {
    values = useTerminalPaneLayout({ storageKey: KEY, processes: [running], selectedProcessId: "proc-1" }).separatorValues;
    return null;
  }));
  return values;
}

test("the pane opens at its default width", () => {
  assert.equal(separator().now, 320);
  assert.equal(separator().min, 260);
});

test("a stored width is restored when the pane mounts again", () => {
  stored.set(KEY, "380");
  assert.equal(separator().now, 380);
});

test("a narrow window limits the pane to under half its width", () => {
  globalThis.window.innerWidth = 900;
  stored.set(KEY, "5000");
  const values = separator();
  assert.ok(values.max <= 405);
  assert.equal(values.now, values.max);
});

test("the arrow keys resize the pane in steps and the width is stored", () => {
  const keys = ["ArrowRight", "ArrowLeft", "ArrowLeft"];
  const widths = [];
  renderToStaticMarkup(createElement(function Probe() {
    const [index, setIndex] = useState(0);
    const layout = useTerminalPaneLayout({ storageKey: KEY, processes: [], selectedProcessId: null });
    widths[index] = layout.paneWidth;
    if (index < keys.length) {
      layout.handleSeparatorKeyDown({ key: keys[index], preventDefault: () => {} });
      setIndex(index + 1);
    }
    return null;
  }));
  assert.deepEqual(widths, [320, 336, 320, 304]);
  assert.equal(stored.get(KEY), "304");
});

test("a pending action blocks only the control it belongs to", () => {
  const controls = (overrides) => terminalControls({
    processId: "p1", stopCandidateId: "p1", input: "ls", actionPending: null, hasSession: true, ...overrides,
  });
  assert.deepEqual(controls(), {
    creating: false, sending: false, stopping: false, stopLocked: false, canOpen: true, canType: true, canSend: true, hasSubmittableInput: true,
  });
  assert.equal(controls({ actionPending: "create" }).canOpen, false);
  assert.equal(controls({ hasSession: false }).canOpen, false);
  assert.equal(controls({ actionPending: "stdin:p1" }).canSend, false);
  assert.equal(controls({ actionPending: "stdin:p2" }).canSend, true);
  assert.equal(controls({ input: "" }).canSend, false);
  assert.equal(controls({ processId: null }).canType, false);
  assert.equal(controls({ actionPending: "kill:p1" }).stopLocked, true);
  assert.equal(controls({ actionPending: "kill:p2" }).stopLocked, false);
});

test("in the overlay Tab accepts the ghost text, Enter sends, and five suggestions show at most", () => {
  const calls = [];
  let overlay;
  renderToStaticMarkup(createElement(function Probe() {
    overlay = useTerminalOverlay({
      terminal: {
        processes: [running], selectedProcessId: null, input: "git ", history: [], actionPending: null,
        setInput: (value) => calls.push(value), sendInput: () => calls.push("send"),
      },
      ready: true,
      hasSession: true,
      history: ["git a", "git b", "git c", "git d", "git e", "git f"],
    });
    return null;
  }));
  const press = (key) => overlay.handleInputKeyDown({ key, preventDefault: () => {} });
  assert.equal(overlay.selectedProcess.id, "proc-1");
  assert.equal(overlay.suggestions.length, 5);
  assert.ok(overlay.ghostSuggestion);
  press("Tab");
  press("Enter");
  press("x");
  assert.deepEqual(calls, [`git ${overlay.ghostSuggestion}`, "send"]);
});

test("Enter in the pane sends and no other key does", () => {
  const sent = [];
  let layout;
  renderToStaticMarkup(createElement(function Probe() {
    layout = useTerminalPaneLayout({ storageKey: KEY, processes: [], selectedProcessId: null, onSendInput: () => sent.push("send") });
    return null;
  }));
  layout.handleInputKeyDown({ key: "x", preventDefault: () => sent.push("prevented") });
  layout.handleInputKeyDown({ key: "Enter", preventDefault: () => sent.push("prevented") });
  assert.deepEqual(sent, ["prevented", "send"]);
});

test("confirming a stop ends the chosen process and closes the question", () => {
  const stopped = [];
  const candidates = [];
  renderToStaticMarkup(createElement(function Probe() {
    const [step, setStep] = useState(0);
    const layout = useTerminalPaneLayout({ storageKey: KEY, processes: [running], selectedProcessId: "proc-1", onStopProcess: (id) => stopped.push(id) });
    candidates[step] = layout.stopCandidate?.id ?? null;
    if (step === 0) {
      layout.setStopCandidate(running);
      setStep(1);
    } else if (step === 1) {
      layout.confirmStop();
      setStep(2);
    }
    return null;
  }));
  assert.deepEqual(stopped, ["proc-1"]);
  assert.deepEqual(candidates, [null, "proc-1", null]);
});
