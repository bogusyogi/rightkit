import { afterEach, beforeEach, test } from "node:test";
import assert from "node:assert/strict";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { useAppInteractionActions } from "@rightkit/agent-ui-hooks/hooks/app/useAppInteractionActions";
import { useComposerStore } from "@rightkit/agent-ui-core/state/composerStore";
import { useReferenceStore } from "@rightkit/agent-ui-core/state/referenceStore";
import { restoreQueuedMessage } from "@rightkit/agent-ui-hooks/hooks/app/restoreQueuedMessage";
import { setPermissionMode } from "@rightkit/agent-ui-core/lib/daemon";

const config = { url: "http://127.0.0.1:9171", token: "fake-token" };
const real = {};
let calls;
let commandResult;
let holdModeWrite;
let answerModeWrite;

beforeEach(() => {
  for (const name of ["fetch", "window", "localStorage"]) real[name] = Object.getOwnPropertyDescriptor(globalThis, name);
  const stored = new Map();
  Object.defineProperty(globalThis, "localStorage", {
    configurable: true,
    value: {
      getItem: (key) => stored.get(key) ?? null,
      setItem: (key, value) => stored.set(key, String(value)),
      removeItem: (key) => stored.delete(key),
    },
  });
  Object.defineProperty(globalThis, "window", { configurable: true, writable: true, value: { setTimeout: () => 0 } });
  calls = [];
  commandResult = { action: "none", output: "", success: true };
  holdModeWrite = false;
  Object.defineProperty(globalThis, "fetch", {
    configurable: true,
    writable: true,
    value: async (input, init) => {
      const request = new Request(input, init);
      const text = await request.text();
      const path = new URL(request.url).pathname;
      calls.push({ method: request.method, path, body: text ? JSON.parse(text) : undefined });
      if (holdModeWrite && path.endsWith("/permission-mode")) {
        return new Promise((resolve) => {
          answerModeWrite = (status) => resolve(Response.json({}, { status }));
        });
      }
      return Response.json(path === "/commands/execute" ? commandResult : {});
    },
  });
});

afterEach(() => {
  for (const name of ["fetch", "window", "localStorage"]) {
    if (real[name]) Object.defineProperty(globalThis, name, real[name]);
    else delete globalThis[name];
  }
  useComposerStore.setState({ composer: "", attachments: [] });
  useReferenceStore.setState({ references: [] });
});

function mount(overrides = {}) {
  const seen = { rows: [], log: [] };
  const note = (name) => (...args) => {
    seen.log.push([name, ...args]);
  };
  const params = {
    config,
    selected: { id: "s1", title: "Session", model: "model", workspaceRoot: "/work/project", createdAt: "", updatedAt: "" },
    workspaceRoot: "/work/project",
    providerKeyMissing: false,
    isWorking: false,
    permissionMode: "ask",
    messages: [],
    terminalInput: "",
    selectedTerminalProcessId: null,
    composerState: useComposerStore.getState(),
    addPendingUserNonce: note("nonce"),
    queueMessage: note("queue"),
    setMessages: (update) => {
      seen.rows = typeof update === "function" ? update(seen.rows) : update;
    },
    setStreamingText: note("streamingText"),
    setStreamingReasoning: note("streamingReasoning"),
    setIsWorking: note("working"),
    setStatus: note("status"),
    setPane: note("pane"),
    setSelectedId: note("select"),
    setTerminalActionPending: note("terminalPending"),
    setTerminalError: note("terminalError"),
    setSelectedTerminalProcessId: note("terminalProcess"),
    setTerminalInput: note("terminalInput"),
    loadTerminalProcesses: async () => {},
    loadTerminalLogs: async () => {},
    refresh: async (value) => note("refresh")(value),
    compact: async () => note("compact")(),
    messageOf: (_error, fallback) => fallback,
    isEditableUserMessage: () => true,
    newSession: async () => null,
    newSessionDriverKind: "native",
    readySessionId: "s1",
    ...overrides,
  };
  let actions;
  renderToStaticMarkup(createElement(function Probe() {
    actions = useAppInteractionActions(params);
    return null;
  }));
  return { actions, seen };
}

const named = (seen, name) => seen.log.filter((entry) => entry[0] === name);

test("writing to a reopened plan session leaves its permission mode alone", async () => {
  const { actions } = mount();
  await actions.sendSessionMessage("look around");
  assert.equal(calls.filter((call) => call.path === "/sessions/s1/messages").length, 1);
  assert.deepEqual(calls.filter((call) => call.path.includes("permission")), []);
});

async function pickThenSend(status) {
  holdModeWrite = true;
  const mounted = mount();
  const picked = setPermissionMode(config, "s1", "plan").then(() => "written", () => "refused");
  const sent = mounted.actions.sendSessionMessage("go");
  await new Promise((resolve) => setTimeout(resolve, 20));
  assert.deepEqual(calls.map((call) => call.path), ["/sessions/s1/permission-mode"]);
  answerModeWrite(status);
  await Promise.all([picked, sent]);
  return mounted.seen;
}

test("a message sent right after a mode pick goes out once the daemon has the mode", async () => {
  await pickThenSend(200);
  assert.deepEqual(calls.map((call) => call.path), ["/sessions/s1/permission-mode", "/sessions/s1/messages"]);
});

test("a message is not sent when the mode pick before it fails", async () => {
  const seen = await pickThenSend(500);
  assert.deepEqual(calls.map((call) => call.path), ["/sessions/s1/permission-mode"]);
  assert.deepEqual(seen.rows, []);
});

test("the typed command is echoed into the transcript", async () => {
  const { actions, seen } = mount();
  await actions.runSlashCommand("/audit now");
  assert.deepEqual(seen.rows.map((row) => [row.$kind, row.content]), [["user", "/audit now"]]);
});

test("a conduct_goal result invokes the orchestrator with the goal", async () => {
  commandResult = { action: { conduct_goal: "  map the repo " }, output: "", success: true };
  const { actions } = mount();
  await actions.runSlashCommand("/audit");
  const orchestrate = calls.filter((call) => call.path === "/sessions/s1/orchestrate");
  assert.equal(orchestrate.length, 1);
  assert.equal(orchestrate[0].body.goal, "map the repo");
  assert.equal(orchestrate[0].body.requestLabel, "/audit");
});

test("the session is marked working while a goal is orchestrated", async () => {
  commandResult = { action: { conduct_goal: "map the repo" }, output: "", success: true };
  const { actions, seen } = mount();
  await actions.runSlashCommand("/audit");
  assert.deepEqual(named(seen, "working"), [["working", true]]);
});

test("the other command actions clear, compact, list, switch and submit", async () => {
  const run = async (action) => {
    commandResult = { action, output: "", success: true };
    const mounted = mount();
    await mounted.actions.runSlashCommand("/x");
    return mounted.seen;
  };
  assert.deepEqual((await run("clear_chat")).rows, []);
  assert.equal(named(await run("compact_context"), "compact").length, 1);
  assert.deepEqual(named(await run("list_sessions"), "refresh"), [["refresh", config]]);
  assert.deepEqual(named(await run({ switch_session: "s2" }), "select"), [["select", "s2"]]);
  calls.length = 0;
  await run({ submit_message: " carry on " });
  const sent = calls.filter((call) => call.path === "/sessions/s1/messages");
  assert.deepEqual(sent.map((call) => call.body.text), ["carry on"]);
});

test("typed references go into the optimistic row and the request before they are cleared", async () => {
  useComposerStore.setState({ composer: "inspect it", attachments: [] });
  useReferenceStore.setState({
    references: [{
      id: "repo:example/tool",
      kind: "repository",
      destination: "https://example.invalid/tool",
      filename: "example/tool",
      provenance: { source: "composer", createdAt: "2026-01-01T00:00:00Z", trust: "user" },
      previewUrl: "data:image/png;base64,AA==",
    }],
  });
  const { actions, seen } = mount();
  await actions.submit();
  const sent = calls.find((call) => call.path === "/sessions/s1/messages").body.references;
  assert.deepEqual(sent.map((reference) => reference.id), ["repo:example/tool"]);
  assert.equal("previewUrl" in sent[0], false);
  assert.deepEqual(seen.rows[0].attachments.map((reference) => reference.id), ["repo:example/tool"]);
  assert.deepEqual(useReferenceStore.getState().references, []);
  assert.equal(useComposerStore.getState().composer, "");
});

test("editing a sent message keeps the unsent draft and its references", async () => {
  const reference = (id) => ({
    id,
    kind: "repository",
    destination: `https://example.invalid/${id}`,
    filename: id,
    provenance: { source: "composer", createdAt: "2026-01-01T00:00:00Z", trust: "user" },
  });
  useComposerStore.setState({ composer: "half typed", promptHistoryIndex: null, attachments: [] });
  useReferenceStore.setState({ references: [reference("draft-ref")] });
  const { actions } = mount({
    messages: [{ $kind: "user", id: "u1", content: "sent before", attachments: [reference("sent-ref")] }],
  });
  await actions.editMessage("u1");
  assert.equal(useComposerStore.getState().composer, "sent before\nhalf typed");
  assert.deepEqual(useReferenceStore.getState().references.map((item) => item.id), ["draft-ref", "sent-ref"]);
});

test("editing a queued message keeps the draft held behind a recalled prompt", () => {
  const image = (data) => ({ type: "image", data, mimeType: "image/png" });
  useComposerStore.setState({
    composer: "older",
    promptHistory: ["older"],
    promptHistoryIndex: 0,
    promptHistoryDraft: "half typed",
    attachments: [image("draft")],
  });
  restoreQueuedMessage({ id: "q1", text: "queued", attachments: [image("queued")] });
  const state = useComposerStore.getState();
  assert.equal(state.composer, "queued\nhalf typed");
  assert.deepEqual(state.attachments.map((item) => item.data), ["queued", "draft"]);
  assert.equal(state.promptHistoryIndex, null);
});
