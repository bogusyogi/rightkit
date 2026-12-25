// Panel hooks mounted in a DOM, with the network answered here.
import { afterEach, beforeEach, test } from "node:test";
import assert from "node:assert/strict";
import { JSDOM } from "jsdom";

const dom = new JSDOM("<!doctype html><div id=root></div>", { url: "http://localhost/" });
for (const [key, value] of Object.entries({
  window: dom.window,
  document: dom.window.document,
  localStorage: dom.window.localStorage,
  ResizeObserver: class { observe() {} disconnect() {} },
  IS_REACT_ACT_ENVIRONMENT: true,
})) {
  Object.defineProperty(globalThis, key, { configurable: true, writable: true, value });
}

const { act, createElement } = await import("react");
const { createRoot } = await import("react-dom/client");
const { useFilesTreeWindow, useLiveFilesTree } = await import("@rightkit/agent-ui-components/components/panels/filesPanelModel");
const { useQuickOpen } = await import("@rightkit/agent-ui-components/components/panels/useFilePalettes");
const { useBrowserPane } = await import("@rightkit/agent-ui-components/components/browser/useBrowserPane");
const { useReviewPane } = await import("@rightkit/agent-ui-components/components/review/useReviewPane");
const { dispatch, resetStore } = await import("@rightkit/agent-ui-components/components/review/useRunChangesState");
const { useAttentionPanel } = await import("@rightkit/agent-ui-components/components/attention/useAttentionPanel");
const { useConnectionSwitcher } = await import("@rightkit/agent-ui-components/hooks/useConnectionSwitcher");
const { useComposerSubmit } = await import("@rightkit/agent-ui-components/hooks/composer/useComposerSubmit");
const { useAppEffects } = await import("@rightkit/agent-ui-components/hooks/app/useAppEffects");
const { useCliAccountProfiles } = await import("@rightkit/agent-ui-components/hooks/app/useCliAccountProfiles");
const { useAppAdminActions } = await import("@rightkit/agent-ui-components/hooks/app/useAppAdminActions");
const { resolvePlan, runCommand, setPermissionMode } = await import("@rightkit/agent-ui-core/lib/daemon");
const { useBrowserWorkspaceStore } = await import("@rightkit/agent-ui-core/state/browserStore");
const { useWorkspaceStore } = await import("@rightkit/agent-ui-core/state/workspaceStore");
const { defaultToastBus } = await import("@rightkit/react-shell");

const config = { url: "http://127.0.0.1:9172", token: "fake-token" };
let calls;
let answer;
let root;
let api;
let props;
let rerender;

beforeEach(() => {
  calls = [];
  answer = () => ({});
  globalThis.fetch = async (input, init) => {
    const request = new Request(input, init);
    const text = await request.text();
    const call = { method: request.method, path: new URL(request.url).pathname, body: text ? JSON.parse(text) : undefined };
    calls.push(call);
    const out = await answer(call);
    return out instanceof Response ? out : Response.json(out);
  };
});
afterEach(async () => act(async () => root.unmount()));

async function mount(useHook, initial) {
  root = createRoot(dom.window.document.getElementById("root"));
  const Probe = ({ value }) => {
    api = useHook(value);
    return null;
  };
  props = initial;
  rerender = (next = props) => {
    props = next;
    return act(async () => root.render(createElement(Probe, { value: next })));
  };
  await rerender();
}

async function until(check) {
  for (let turn = 0; turn < 300; turn += 1) {
    if (check()) return;
    await act(async () => new Promise((resolve) => setTimeout(resolve, 10)));
  }
  assert.fail(`never true: ${check}`);
}

test("new tree rows leave the scroll position where the user put it", async () => {
  const rows = (count) => Array.from({ length: count }, (_, index) => ({ path: `f${index}` }));
  await mount((value) => useFilesTreeWindow(value, 0), rows(50));
  const node = dom.window.document.createElement("div");
  Object.defineProperty(node, "scrollTop", { writable: true, value: 500 });
  api.scrollRef.current = node;
  await rerender(rows(60));
  assert.equal(node.scrollTop, 500);
});

test("a clicked row and a focused row become the active row", async () => {
  const entries = ["a", "b", "c"].map((name) => ({ name, path: name, kind: "file" }));
  answer = () => ({ entries, truncated: false });
  const tree = dom.window.document.createElement("div");
  dom.window.document.body.append(tree);
  const panel = { workspaceRoot: "/tree", config, onClose() {}, onActivate() {} };
  await mount(() => {
    const model = useLiveFilesTree(panel);
    model.treeRef.current = tree;
    return model;
  });
  await until(() => api.rows.length === 3);
  await act(async () => api.activateDirectory(api.rows[2]));
  assert.equal(api.activeIndex, 2);
  const button = dom.window.document.createElement("button");
  button.id = "files-row-b";
  tree.append(button);
  await act(async () => button.focus());
  assert.equal(api.activeIndex, 1);
  tree.remove();
});

test("a tree that appears after the first render still follows focus", async () => {
  const entries = ["a", "b", "c"].map((name) => ({ name, path: name, kind: "file" }));
  answer = () => ({ entries, truncated: false });
  const tree = dom.window.document.createElement("div");
  dom.window.document.body.append(tree);
  const panel = { workspaceRoot: "/late-tree", config, onClose() {}, onActivate() {} };
  let shown = null;
  await mount(() => {
    const model = useLiveFilesTree(panel);
    model.treeRef.current = shown;
    return model;
  });
  await until(() => api.rows.length === 3);
  shown = tree;
  await rerender();
  const button = dom.window.document.createElement("button");
  button.id = "files-row-b";
  tree.append(button);
  await act(async () => button.focus());
  assert.equal(api.activeIndex, 1);
  tree.remove();
});

test("quick open offers files by path, folders never, and asks the daemon for the rest", async () => {
  useWorkspaceStore.getState().setWorkspaceRoot("/quick");
  useWorkspaceStore.getState().rememberPath("src", [{ name: "a.ts", path: "src/a.ts", kind: "file" }], false);
  const entries = [{ name: "src", path: "src", kind: "directory" }, { name: "readme.md", path: "readme.md", kind: "file" }];
  answer = () => ({ hits: [{ path: "deep/er/zebra.ts", kind: "file" }] });
  await mount(() => useQuickOpen(entries, () => {}, { config, workspaceRoot: "/quick" }));
  assert.deepEqual(api.visible, ["readme.md", "src/a.ts"]);
  await act(async () => api.setQuery("zebra"));
  await until(() => api.visible.includes("deep/er/zebra.ts"));
});

test("a poll keeps the typed address, and a refused address is still shown after it", async () => {
  answer = (call) =>
    call.method === "GET" ? new Promise(() => {}) : new Response(JSON.stringify({ error: "host blocked" }), { status: 403 });
  await mount(() => useBrowserPane({ baseUrl: config.url, token: config.token, sessionId: "s1" }));
  const summary = () => ({ profileKind: "ephemeral", sessions: [{ sessionId: "b1", url: "http://a/" }] });
  await act(async () => useBrowserWorkspaceStore.getState().setSummary(summary()));
  assert.equal(api.url, "http://a/");
  await act(async () => api.setUrl("http://typed"));
  await act(async () => useBrowserWorkspaceStore.getState().setSummary(summary()));
  assert.equal(api.url, "http://typed");
  await act(async () => api.onOpen());
  await act(async () => useBrowserWorkspaceStore.getState().setError(null));
  assert.ok(api.lastError);
});

test("Enter during a poll refresh opens the address", async () => {
  answer = (call) =>
    call.method === "GET" ? new Promise(() => {}) : new Response(JSON.stringify({ error: "host blocked" }), { status: 403 });
  useBrowserWorkspaceStore.getState().reset();
  await mount(() => useBrowserPane({ baseUrl: config.url, token: config.token, sessionId: "s1" }));
  await act(async () => api.setUrl("http://typed"));
  await act(async () => {
    void api.ws.refresh();
  });
  assert.equal(api.loading, true);
  await act(async () => api.onOpen());
  assert.equal(calls.find((call) => call.method === "POST")?.body.url, "http://typed");
});

const change = (fingerprint) => ({
  mutationId: "m1", path: "a.ts", stage: "unstaged", fingerprint, additions: 1, deletions: 0,
});
const capture = (fingerprint) =>
  dispatch({ type: "capture/ok", payload: { runId: "r1", entries: [change(fingerprint)] }, summary: { runId: "r1" } });

test("a new capture reads the open diff again, and a later edit is no longer marked kept", async () => {
  resetStore();
  answer = () => ({ rows: [], truncated: false, nextCursor: null });
  await mount(() => useReviewPane({ config, workspaceRoot: "/w", author: "me", formatRevisionRequest: () => "" }));
  const diffs = () => calls.filter((call) => call.path.includes("diff")).length;
  await act(async () => capture("one"));
  await until(() => diffs() === 1);
  await act(async () => api.keep([change("one")]));
  assert.equal(api.stageOf(change("one")), "staged");
  await act(async () => capture("two"));
  await until(() => diffs() === 2);
  assert.equal(api.stageOf(change("two")), "unstaged");
  resetStore();
});

test("an unreadable quiet-hours window stops the save and is named", async () => {
  await mount(() => useAttentionPanel({ config, workspaceRoot: "" }));
  await act(async () => api.setQuietHoursText("9:00-17:00, 10pm-7am"));
  await act(async () => api.actions.saveQuietHoursDraft());
  assert.match(api.error, /10pm-7am/);
  assert.equal(api.quietHoursText, "9:00-17:00, 10pm-7am");
  assert.equal(calls.length, 0);
});

test("saving an edited connection keeps the settings the editor does not show", async () => {
  await mount(() => useConnectionSwitcher({ config }));
  await act(async () =>
    api.editProfile({
      id: "direct:c1", connectionId: "c1", label: "LAN", url: "http://10.0.0.2/v1", protocol: "openai_compatible",
      authKind: "none", authHeaderName: null, trustPrivateNetwork: true, publicHeaders: { "x-a": "1" },
      manualModelIds: ["m"],
    }),
  );
  assert.equal(api.editor.trustPrivateNetwork, true);
  await act(async () => api.submitEditor());
  const sent = calls.find((call) => call.method !== "GET").body;
  assert.deepEqual([sent.trustPrivateNetwork, sent.publicHeaders, sent.manualModelIds], [true, { "x-a": "1" }, ["m"]]);
});

test("a dropped file that cannot be sent is refused with a message", async () => {
  const messages = [];
  const off = defaultToastBus.subscribe((event) => messages.push(JSON.stringify(event)));
  await mount(() =>
    useComposerSubmit({
      editorHandleRef: { current: null }, workspaceRoot: "/w", disabled: false, isWorking: false, showGoalComposer: false,
      completion: { items: [], state: { mode: "none" }, close() {} }, completionNav: { activeIndex: 0, move() {} },
      onPickCompletion() {}, onSubmit() {}, onInterrupt() {}, onCreateGoal() {},
    }),
  );
  await act(async () => api.attachmentStaging.addFiles([new File(["%PDF"], "report.pdf", { type: "application/pdf" })]));
  assert.equal(api.attachmentStaging.stagedAttachments.length, 0);
  assert.match(messages.join(), /report\.pdf/);
  off();
});

/** Every parameter not given is a function that does nothing. */
const effects = (given) =>
  new Proxy(
    {
      config: null, health: null, pane: "chat", settingsTab: "general", workspaceRoot: "", selectedSessionId: null,
      messagesLength: 0, selectedTerminalProcessId: null, isWorking: false, pendingApproval: null,
      showRunMenu: false, showWorkspaceMenu: false, showBranchMenu: false, permissions: { resetWorkspaceTrust() {} },
      ...given,
    },
    { get: (target, key) => (key in target ? target[key] : noop) },
  );
const noop = () => {};

test("coming back to a session that moved on keeps the place the user left", async () => {
  let cursor;
  const setAwaySummaryCursor = (value) => { cursor = value; };
  const at = (selectedSessionId, messagesLength) => effects({ selectedSessionId, messagesLength, setAwaySummaryCursor });
  await mount((value) => useAppEffects(value), at("s1", 0));
  for (const [session, length] of [["s1", 4], ["s2", 4], ["s2", 0], ["s2", 2], ["s1", 2], ["s1", 0], ["s1", 7], ["s1", 8]]) {
    await rerender(at(session, length));
  }
  assert.equal(cursor, 4);
});

test("a reopened session shows its own permission mode", async () => {
  answer = () => [{ id: "s1", permissionMode: "plan" }];
  let mode = "bypass";
  const setPermissionModeState = (next) => { mode = typeof next === "function" ? next(mode) : next; };
  await mount(() => useAppEffects(effects({ config, selectedSessionId: "s1", setPermissionModeState })));
  await until(() => mode === "plan");
  assert.equal(calls.filter((call) => call.method !== "GET").length, 0);
});

test("the shown mode follows the daemon after a plan decision, a slash command and a turn", async () => {
  let stored = "plan";
  answer = (call) => {
    if (call.path === "/sessions") return [{ id: "m1", permissionMode: stored }];
    return call.path === "/commands/execute" ? { action: "none", output: "", success: true } : {};
  };
  let mode = null;
  const setPermissionModeState = (next) => { mode = next; };
  const at = (isWorking) => effects({ config, selectedSessionId: "m1", setPermissionModeState, isWorking });
  await mount((value) => useAppEffects(value), at(true));
  await until(() => mode === "plan");
  stored = "accept-edits";
  await act(async () => resolvePlan(config, "m1", "p1", true));
  await until(() => mode === "accept-edits");
  stored = "ask";
  await act(async () => { await runCommand(config, "m1", "/ask", {}); });
  await until(() => mode === "ask");
  stored = "plan";
  await rerender(at(false));
  await until(() => mode === "plan");
});

test("a mode read while a pick is on its way does not replace the pick", async () => {
  let release;
  answer = (call) =>
    call.method === "GET" ? [{ id: "m2", permissionMode: "ask" }] : new Promise((resolve) => { release = resolve; });
  let mode = null;
  const setPermissionModeState = (next) => { mode = next; };
  const at = (isWorking) => effects({ config, selectedSessionId: "m2", setPermissionModeState, isWorking });
  await mount((value) => useAppEffects(value), at(false));
  await until(() => mode === "ask");
  const picked = setPermissionMode(config, "m2", "plan");
  mode = "plan";
  const reads = () => calls.filter((call) => call.method === "GET").length;
  const before = reads();
  await rerender(at(true));
  await until(() => reads() > before && release);
  await act(async () => new Promise((resolve) => setTimeout(resolve, 20)));
  assert.equal(mode, "plan");
  release({});
  await act(async () => picked);
});

test("after the away digest is fetched the place follows the transcript again", async () => {
  let cursor;
  answer = () => ({ nextIndex: 7, hasActivity: true });
  const setAwaySummaryCursor = (value) => { cursor = value; };
  const at = (selectedSessionId, messagesLength) =>
    effects({ config, selected: { id: selectedSessionId }, selectedSessionId, messagesLength, awaySummaryCursor: 0, setAwaySummaryCursor });
  await mount((value) => {
    useAppEffects(effects({ selectedSessionId: value.selectedSessionId, messagesLength: value.messagesLength, setAwaySummaryCursor }));
    return useAppAdminActions(value);
  }, at("w1", 0));
  for (const [session, length] of [["w1", 4], ["w2", 4], ["w2", 2], ["w1", 2], ["w1", 0], ["w1", 7]]) {
    await rerender(at(session, length));
  }
  await act(async () => api.loadAwaySummary());
  await rerender(at("w1", 8));
  assert.equal(cursor, 8);
});

test("a refused browser action is not carried into the next chat", async () => {
  let release;
  const refusal = () => new Response(JSON.stringify({ error: "no browser" }), { status: 500 });
  answer = (call) => (call.method === "GET" ? new Promise(() => {}) : new Promise((resolve) => { release = resolve; }));
  useBrowserWorkspaceStore.getState().reset();
  await mount((sessionId) => useBrowserPane({ baseUrl: config.url, token: config.token, sessionId }), "c1");
  let pending;
  release = undefined;
  await act(async () => { pending = api.ws.pause(); });
  await until(() => release);
  release(refusal());
  await act(async () => pending);
  assert.ok(api.lastError);
  await rerender("c2");
  assert.equal(api.lastError, null);
  release = undefined;
  await act(async () => { pending = api.ws.pause(); });
  await until(() => release);
  await rerender("c3");
  release(refusal());
  await act(async () => pending);
  assert.equal(api.lastError, null);
});

test("a sign-in that does not start rejects with a reason", async () => {
  await mount(() => useCliAccountProfiles([], false));
  await assert.rejects(api.onLoginCliProvider("claude"), /Unable to sign in with claude/);
});
