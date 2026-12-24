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
const { executeCommand, setPermissionMode, steerMessage } = await import("@rightkit/agent-ui-core/lib/daemon");
const { createBrowserWorkspaceClient } = await import("@rightkit/agent-ui-core/lib/daemon/browserWorkspace");
const { useGoalManagement } = await import("@rightkit/agent-ui-core/hooks/useGoalManagement");
const { useTeamsRuntime } = await import("@rightkit/agent-ui-hooks/hooks/useTeamsRuntime");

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
  // Wrapped: an async function that returned the promise itself would make the caller wait for the release it has yet to give.
  return { picked };
}

test("a queued message waits for the mode pick on its way", async () => {
  const { picked } = await queueThenPick("q1");
  release(200);
  assert.equal(await picked, "written");
  await tick();
  assert.deepEqual(paths, ["/sessions/q1/permission-mode", "/sessions/q1/messages"]);
});

test("a queued message is held, not sent, when the mode pick fails", async () => {
  const { picked } = await queueThenPick("q2");
  release(409);
  assert.equal(await picked, "refused");
  await tick();
  assert.deepEqual(paths, ["/sessions/q2/permission-mode"]);
  assert.deepEqual(api.queuedMessages.map((message) => [message.text, message.held]), [["later", true]]);
  assert.ok(statuses.includes("The permission mode was not changed, so nothing was sent."));
});

const REFUSED = "The permission mode was not changed, so nothing was sent.";

/** A pick is on its way; `send` must wait for it, and send nothing when it fails. */
async function sendDuringFailedPick(sessionId, send) {
  const picked = setPermissionMode(config, sessionId, "plan").then(() => "written", () => "refused");
  const sent = send().then(() => "sent", (error) => error.message);
  await tick();
  assert.deepEqual(paths, [`/sessions/${sessionId}/permission-mode`]);
  release(500);
  assert.equal(await picked, "refused");
  assert.equal(await sent, REFUSED);
  assert.deepEqual(paths, [`/sessions/${sessionId}/permission-mode`]);
}

test("a steer is not sent when the mode pick before it fails", async () => {
  await sendDuringFailedPick("t1", () => steerMessage(config, "t1", "go"));
});

test("a command is not run when the mode pick before it fails", async () => {
  await sendDuringFailedPick("c1", () => executeCommand(config, "/audit", "c1"));
});

test("a browser annotation is not sent when the mode pick before it fails", async () => {
  const browser = createBrowserWorkspaceClient({ baseUrl: config.url, token: config.token });
  await sendDuringFailedPick("b1", () => browser.sendAnnotation("b1", "a1"));
});

test("a queued message steered into a run is held when the mode pick fails", async () => {
  const messages = [];
  await mount(
    () =>
      useQueuedMessages({
        config, sessionId: "t2", readySessionId: "t2", isWorking: true, hasPendingApproval: false, messages, ...queueCallbacks,
      }),
    null,
  );
  await act(async () => api.queueMessage("now"));
  const picked = setPermissionMode(config, "t2", "plan").then(() => "written", () => "refused");
  let steered;
  await act(async () => { steered = api.steerQueued(api.queuedMessages[0].id); });
  await tick();
  assert.deepEqual(paths, ["/sessions/t2/permission-mode"]);
  release(409);
  assert.equal(await picked, "refused");
  await act(async () => steered);
  assert.deepEqual(paths, ["/sessions/t2/permission-mode"]);
  assert.deepEqual(api.queuedMessages.map((message) => [message.text, message.held]), [["now", true]]);
});

async function pressSteerDuringPick(sessionId) {
  const messages = [];
  const render = await mount(
    (isWorking) =>
      useQueuedMessages({
        config, sessionId, readySessionId: sessionId, isWorking, hasPendingApproval: false, messages, ...queueCallbacks,
      }),
    true,
  );
  await act(async () => api.queueMessage("now"));
  const id = api.queuedMessages[0].id;
  const picked = setPermissionMode(config, sessionId, "plan");
  const steered = [];
  await act(async () => { steered.push(api.steerQueued(id)); });
  await tick();
  assert.deepEqual(api.queuedMessages.map((message) => message.text), ["now"]);
  return { render, id, steered, picked };
}

test("a steer keeps its message queued until the mode pick is written, then sends it once", async () => {
  const { id, steered, picked } = await pressSteerDuringPick("t3");
  await act(async () => { steered.push(api.steerQueued(id)); });
  release(200);
  await act(async () => Promise.all([picked, ...steered]));
  assert.deepEqual(paths, ["/sessions/t3/permission-mode", "/sessions/t3/steer"]);
  assert.deepEqual(api.queuedMessages, []);
});

test("a run that ends during the mode pick gets no steer: the queue sends the message", async () => {
  const { render, steered, picked } = await pressSteerDuringPick("t4");
  await render(false);
  release(200);
  await act(async () => Promise.all([picked, ...steered]));
  await tick();
  assert.deepEqual(paths, ["/sessions/t4/permission-mode", "/sessions/t4/messages"]);
});

const goalOptions = {
  config, sessionId: "g1", formatError: (error) => error.message,
  onStatus() {}, onSessionPane() {}, onGoalCommitted: async () => {},
};

for (const [name, start] of [
  ["a goal", () => api.goal.createGoal("ship it")],
  ["a team goal", () => api.teams.runTeamGoal("crew", "ship it")],
]) {
  test(`${name} is not stored when the mode pick before it fails`, async () => {
    await mount(() => ({ goal: useGoalManagement(goalOptions), teams: useTeamsRuntime(goalOptions) }), null);
    await tick();
    paths.length = 0;
    const picked = setPermissionMode(config, "g1", "plan").then(() => "written", () => "refused");
    let started;
    await act(async () => { started = start(); });
    await tick();
    release(500);
    assert.equal(await picked, "refused");
    await act(async () => started);
    assert.deepEqual(paths, ["/sessions/g1/permission-mode"]);
  });
}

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
