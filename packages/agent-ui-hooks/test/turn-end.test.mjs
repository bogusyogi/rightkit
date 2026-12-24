// A real HTTP server whose event history holds an answer that does not end its turn.
import { after, before, test } from "node:test";
import assert from "node:assert/strict";
import { once } from "node:events";
import { createServer } from "node:http";
import { JSDOM } from "jsdom";

const dom = new JSDOM("<!doctype html><div id=root></div>", { url: "http://localhost/" });
for (const [key, value] of Object.entries({
  window: dom.window,
  document: dom.window.document,
  localStorage: dom.window.localStorage,
  IS_REACT_ACT_ENVIRONMENT: true,
})) {
  Object.defineProperty(globalThis, key, { configurable: true, writable: true, value });
}
const { act, createElement } = await import("react");
const { createRoot } = await import("react-dom/client");
const { useSessionEvents } = await import("@rightkit/agent-ui-hooks/hooks/useSessionEvents");

let history = [];
// The first read of the history only catches up, without acting on turn events: they arrive in a later one.
let reads = 0;
const server = createServer((request, response) => {
  const path = new URL(request.url, "http://localhost").pathname;
  // The live stream stays open and silent.
  if (path === "/sessions/s1/events") return;
  const body = path === "/sessions/s1/events/history" && reads++ > 0 ? history : [];
  response.writeHead(200, { "content-type": "application/json" });
  response.end(JSON.stringify(body));
});
let config;
let root;
before(async () => {
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  config = { url: `http://127.0.0.1:${server.address().port}`, token: "fake-token" };
});
after(async () => {
  await act(async () => root.unmount());
  server.closeAllConnections();
  server.close();
});

const at = (seq, $kind, extra) => ({ $kind, sessionId: "s1", seq, createdAt: "2026-01-01T00:00:00Z", ...extra });
const answer = (seq, phase) =>
  at(seq, "assistantMessageCompleted", {
    phase,
    message: { $kind: "assistant", id: `a${seq}`, createdAt: "2026-01-01T00:00:00Z", content: phase, toolCalls: [] },
  });

async function open(events) {
  history = events;
  reads = 0;
  const working = [];
  const noop = () => {};
  const options = {
    config,
    isConnected: true,
    sessionId: "s1",
    formatError: (_error, fallback) => fallback,
    onWorking: (value) => working.push(value),
  };
  for (const name of [
    "onApprovalEvent", "onLoadPermissionDenials", "onLoadRuntime", "onLoadTasks", "onRefresh", "onResetApproval",
    "onSessionStarted", "onSessionTitleUpdated", "onStatus", "onSubAgentEvent", "onGoalEvent", "onUsageUpdated",
  ]) options[name] = noop;
  let api;
  const Probe = () => {
    api = useSessionEvents(options);
    return null;
  };
  if (root) await act(async () => root.unmount());
  root = createRoot(dom.window.document.getElementById("root"));
  await act(async () => root.render(createElement(Probe)));
  for (let turn = 0; turn < 500 && api.messages.length === 0; turn += 1) {
    await act(async () => new Promise((resolve) => setTimeout(resolve, 10)));
  }
  assert.equal(api.messages.length, 1);
  return working;
}

const running = at(1, "toolCallStarted", { call: { id: "c1", name: "shell", arguments: {} } });

test("an interim answer leaves the turn working", async () => {
  const working = await open([running, answer(2, "interim")]);
  assert.equal(working.at(-1), true);
});

test("sessionTurnFinished ends the turn", async () => {
  const working = await open([running, answer(2, "final"), at(3, "sessionTurnFinished", { turnId: "t1", status: "completed" })]);
  assert.equal(working.at(-1), false);
});

test("a session that cannot be saved ends the turn", async () => {
  const working = await open([running, answer(2, "interim"), at(3, "persistenceFailed", { reason: "disk full" })]);
  assert.equal(working.at(-1), false);
});
