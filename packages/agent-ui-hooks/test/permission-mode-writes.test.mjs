// A message runs in the permission mode on screen: picks, and the sends that wait for them.
import { afterEach, beforeEach, test } from "node:test";
import assert from "node:assert/strict";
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
const { useQueuedMessages } = await import("@rightkit/agent-ui-hooks/hooks/useQueuedMessages");
const { useAppShellActions } = await import("@rightkit/agent-ui-hooks/hooks/app/useAppShellActions");
const { setPermissionMode } = await import("@rightkit/agent-ui-core/lib/daemon");

const config = { url: "http://127.0.0.1:9173", token: "fake-token" };
let paths;
let release;
let root;
let api;

beforeEach(() => {
  localStorage.clear();
  paths = [];
  release = undefined;
  globalThis.fetch = async (input, init) => {
    const path = new URL(new Request(input, init).url).pathname;
    paths.push(path);
    if (!path.endsWith("/permission-mode")) return Response.json({});
    return new Promise((resolve) => {
      release = (status) => resolve(new Response("{}", { status, headers: { "content-type": "application/json" } }));
    });
  };
});
afterEach(async () => act(async () => root?.unmount()));

const tick = () => act(async () => new Promise((resolve) => setTimeout(resolve, 20)));

async function mount(useHook, initial) {
  root = createRoot(dom.window.document.getElementById("root"));
  const Probe = ({ value }) => {
    api = useHook(value);
    return null;
  };
  const render = (value) => act(async () => root.render(createElement(Probe, { value })));
  await render(initial);
  return render;
}

const statuses = [];
const queueCallbacks = {
  addPendingUserNonce() {},
  dropPendingUserNonce: () => true,
  formatError: (error) => error.message,
  onEditQueuedMessage() {},
  onMessagesChanged() {},
  onStatus: (status) => statuses.push(status),
  onWorking() {},
};

async function queueThenPick(sessionId) {
  statuses.length = 0;
  const messages = [];
  const render = await mount(
    (isWorking) =>
      useQueuedMessages({
        config, sessionId, readySessionId: sessionId, isWorking, hasPendingApproval: false, messages, ...queueCallbacks,
      }),
    true,
  );
  await act(async () => api.queueMessage("later"));
  const picked = setPermissionMode(config, sessionId, "plan").then(() => "written", () => "refused");
  await render(false);
  await tick();
  assert.deepEqual(paths, [`/sessions/${sessionId}/permission-mode`]);
  return picked;
}

test("a queued message waits for the mode pick on its way", async () => {
  const picked = await queueThenPick("q1");
  release(200);
  assert.equal(await picked, "written");
  await tick();
  assert.deepEqual(paths, ["/sessions/q1/permission-mode", "/sessions/q1/messages"]);
});

test("a queued message is held, not sent, when the mode pick fails", async () => {
  const picked = await queueThenPick("q2");
  release(409);
  assert.equal(await picked, "refused");
  await tick();
  assert.deepEqual(paths, ["/sessions/q2/permission-mode"]);
  assert.deepEqual(api.queuedMessages.map((message) => [message.text, message.held]), [["later", true]]);
  assert.ok(statuses.includes("The permission mode was not changed, so nothing was sent."));
});

test("a failed pick leaves the chat now on screen alone, and picking the shown mode still writes it", async () => {
  let shown;
  const render = await mount(
    (sessionId) =>
      useAppShellActions({
        config, selected: { id: sessionId }, permissionMode: "ask",
        setPermissionModeState: (value) => { shown = value; },
        setStatus() {}, messageOf: (_error, fallback) => fallback,
      }),
    "a",
  );
  let picked;
  await act(async () => { picked = api.selectPermissionMode("plan"); });
  await tick();
  await render("b");
  shown = "accept-edits";
  release(500);
  await act(async () => picked);
  assert.equal(shown, "accept-edits");
  await act(async () => { picked = api.selectPermissionMode("ask"); });
  await tick();
  release(200);
  await act(async () => picked);
  assert.deepEqual(paths, ["/sessions/a/permission-mode", "/sessions/b/permission-mode"]);
});
