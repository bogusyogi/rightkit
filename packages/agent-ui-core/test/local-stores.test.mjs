import { test, beforeEach, after } from "node:test";
import assert from "node:assert/strict";

const values = new Map();
globalThis.localStorage = {
  getItem: (key) => values.get(key) ?? null,
  setItem: (key, value) => values.set(key, String(value)),
  removeItem: (key) => values.delete(key),
};
const { useReferenceStore } = await import("@rightkit/agent-ui-core/state/referenceStore");
const { REFERENCE_MAX_PER_SESSION, REFERENCE_STORAGE_KEY } = await import("@rightkit/agent-ui-core/lib/types/references");
const { useBrowserWorkspaceStore } = await import("@rightkit/agent-ui-core/state/browserStore");
const { buildThemeFromMarketplace, parseVscodeTheme, useImportedThemeStore, vscodeThemeSlug } = await import(
  "@rightkit/agent-ui-core/state/importedThemeStore"
);
const { groupProjectRecents, normalizeProjectPath, projectLabel, useProjectRecentsStore } = await import(
  "@rightkit/agent-ui-core/state/projectRecentsStore"
);
const { connectSubagentsIpc, useSubagentsStore } = await import("@rightkit/agent-ui-core/state/subagentsStore");
const { useStreamingStore } = await import("@rightkit/agent-ui-core/state/streamingStore");
const { useComposerStore } = await import("@rightkit/agent-ui-core/state/composerStore");
const { createRuntimeGuards } = await import("@rightkit/agent-ui-core/lib/concurrency/runtimeGuards");

beforeEach(() => {
  values.clear();
  useReferenceStore.setState({ references: [], restoreError: null });
  useBrowserWorkspaceStore.getState().reset();
  useImportedThemeStore.setState({ themes: {}, activeThemeId: null, mode: "dark" });
  useProjectRecentsStore.getState().clear();
  useSubagentsStore.getState().reset();
  useStreamingStore.setState({ streamingText: "", streamingReasoning: "", reasoningExpanded: false, streamingToolName: null });
});
after(() => {
  delete globalThis.localStorage;
});

const references = () => useReferenceStore.getState();
const ids = () => references().references.map((ref) => ref.id);
const provenance = { source: "composer.attachment", createdAt: "2026-07-20T00:00:00Z", trust: "user" };
const image = (id, extra = {}) => ({ id, kind: "image", destination: `${id}.png`, filename: `${id}.png`, provenance, actions: ["remove"], ...extra });
const doc = (id) => ({ id, kind: "generated_document", destination: "/work/doc.md", provenance, actions: ["open"] });
const stored = () => JSON.parse(values.get(REFERENCE_STORAGE_KEY));

test("a reference added twice is kept once", () => {
  references().addReferences([image("r1")]);
  references().addReferences([image("r1")]);
  assert.deepEqual(ids(), ["r1"]);
});

test("references keep arrival order", () => {
  for (const id of ["c", "a", "b"]) references().addReferences([image(id)]);
  assert.deepEqual(ids(), ["c", "a", "b"]);
});

test("the per-session reference limit keeps the newest", () => {
  references().addReferences(Array.from({ length: REFERENCE_MAX_PER_SESSION + 5 }, (_, index) => image(`ref-${index}`)));
  assert.equal(ids().length, REFERENCE_MAX_PER_SESSION);
  assert.equal(ids().at(-1), `ref-${REFERENCE_MAX_PER_SESSION + 4}`);
});

test("a missing reference list is ignored", () => {
  references().addReferences([image("a")]);
  references().addReferences(null);
  assert.deepEqual(ids(), ["a"]);
});

test("removing a reference drops that id only", () => {
  references().addReferences([image("a"), image("b")]);
  references().removeReference("a");
  assert.deepEqual(ids(), ["b"]);
  assert.deepEqual(stored().map((ref) => ref.id), ["b"]);
});

test("removing an unknown reference keeps the rest", () => {
  references().addReferences([image("a")]);
  references().removeReference("does-not-exist");
  assert.deepEqual(ids(), ["a"]);
});

test("a reference error is attached and removed again", () => {
  references().addReferences([image("a")]);
  references().setError("a", "boom");
  assert.equal(references().references[0].error, "boom");
  references().setError("a", undefined);
  assert.equal("error" in references().references[0], false);
});

test("clearing empties the references, the restore error and storage", () => {
  references().addReferences([image("a")]);
  useReferenceStore.setState({ restoreError: "old" });
  references().clear();
  assert.deepEqual(ids(), []);
  assert.equal(references().restoreError, null);
  assert.deepEqual(stored(), []);
});

test("references persist as metadata without preview bytes or errors", () => {
  references().addReferences([image("a", { previewUrl: "data:image/png;base64,AAA", error: "x" })]);
  assert.deepEqual(stored(), [{ id: "a", kind: "image", destination: "a.png", provenance, filename: "a.png", actions: ["remove"] }]);
});

test("a restored image says its bytes were lost and a document does not", () => {
  values.set(REFERENCE_STORAGE_KEY, JSON.stringify([image("img-1"), doc("doc-1")]));
  references().restorePersisted();
  const [first, second] = references().references;
  assert.match(first.error, /image bytes lost/);
  assert.equal(second.error, undefined);
  assert.equal(second.provenance.trust, "user");
});

test("unreadable stored references report a restore error", () => {
  values.set(REFERENCE_STORAGE_KEY, "not valid json");
  references().restorePersisted();
  assert.ok(references().restoreError);
});

test("stored references that are not a list are dropped without an error", () => {
  values.set(REFERENCE_STORAGE_KEY, JSON.stringify({ not: "an array" }));
  references().restorePersisted();
  assert.deepEqual(ids(), []);
  assert.equal(references().restoreError, null);
});

test("the wire form of references has no preview bytes or errors", () => {
  references().addReferences([image("a", { previewUrl: "data:image/png;base64,AAA", error: "x" }), doc("b")]);
  const wire = references().toWireMeta();
  assert.deepEqual(wire.map((meta) => meta.id), ["a", "b"]);
  assert.ok(wire.every((meta) => !("previewUrl" in meta) && !("error" in meta)));
});

const annotation = (id, note, dispatched) => ({ id, atMs: 0, note, dispatched });

test("a browser annotation is replaced by id, not added twice", () => {
  const store = useBrowserWorkspaceStore.getState();
  store.upsertAnnotation(annotation("ann-1", "first", false));
  store.upsertAnnotation(annotation("ann-2", "third", false));
  store.upsertAnnotation(annotation("ann-1", "second", true));
  assert.deepEqual(useBrowserWorkspaceStore.getState().annotations, [annotation("ann-1", "second", true), annotation("ann-2", "third", false)]);
});

test("resetting the browser store clears what was set", () => {
  const store = useBrowserWorkspaceStore.getState();
  store.setLoading(true);
  store.setError("oops");
  store.setAnnotations([annotation("a", "x", false)]);
  store.reset();
  const state = useBrowserWorkspaceStore.getState();
  assert.equal(state.loading, false);
  assert.equal(state.lastError, null);
  assert.deepEqual(state.annotations, []);
});

const vscode = (type, background, foreground, accent) =>
  JSON.stringify({ type, colors: { "editor.background": background, "editor.foreground": foreground, "button.background": accent } });

test("a theme file with comments and trailing commas parses, and its slug is stable", () => {
  const parsed = parseVscodeTheme('{\n // comment\n "colors": { "editor.background": "#123456", },\n}');
  assert.deepEqual(parsed.colors, { "editor.background": "#123456" });
  assert.equal(vscodeThemeSlug("Solarized Light"), "vsc-solarized-light");
});

test("an imported theme is selected and survives a reload", () => {
  const theme = useImportedThemeStore.getState().installFromVscodeText(vscode("dark", "#101010", "#f0f0f0", "#ff0055"));
  assert.equal(theme.id, "vsc-theme");
  assert.equal(useImportedThemeStore.getState().activeThemeId, theme.id);
  useImportedThemeStore.setState({ themes: {}, activeThemeId: null });
  useImportedThemeStore.getState().reload();
  assert.equal(useImportedThemeStore.getState().activeThemeId, theme.id);
  assert.equal(useImportedThemeStore.getState().themes[theme.id].label, "VS Code Theme");
  assert.equal(useImportedThemeStore.getState().themes[theme.id].colors.accent, "#ff0055");
});

test("marketplace light and dark variants fold into one theme", () => {
  const theme = buildThemeFromMarketplace({
    extensionId: "x.solarized",
    displayName: "Solarized",
    themes: [
      { uiTheme: "vs-dark", contents: vscode("dark", "#101010", "#eeeeee", "#ff0055") },
      { uiTheme: "vs", contents: vscode("light", "#ffffff", "#111111", "#0055aa") },
    ],
  });
  assert.equal(theme.id, "vsc-solarized");
  assert.equal(theme.colors.background, "#ffffff");
  assert.equal(theme.darkColors.background, "#101010");
});

const recents = () => useProjectRecentsStore.getState();

test("project paths are normalized and labelled by their last folder", () => {
  assert.equal(normalizeProjectPath("C:\\work\\demo\\"), "C:/work/demo");
  assert.equal(projectLabel("/work/demo"), "demo");
  assert.equal(projectLabel("C:/"), "C:/");
});

test("a pinned project stays above a more recent one", () => {
  recents().addOrTouch("/work/old", "Old");
  recents().addOrTouch("/work/new", "New");
  recents().togglePinned("/work/old");
  assert.deepEqual(recents().projects.map((project) => project.label), ["Old", "New"]);
});

test("a project group persists and is restored", () => {
  recents().addOrTouch("/work/demo", "Demo");
  recents().setGroup("/work/demo", "Clients");
  useProjectRecentsStore.setState({ projects: [], activePath: null });
  recents().hydrate();
  const [group] = groupProjectRecents(recents().projects);
  assert.equal(group.name, "Clients");
  assert.deepEqual(group.projects.map((project) => project.label), ["Demo"]);
});

const subagents = () => useSubagentsStore.getState();
const statuses = () => subagents().subagents.map((row) => [row.id, row.status]);
const start = (id) => subagents().start({ id, name: id });

test("a subagent goes from starting through running to done", () => {
  start("w1");
  assert.deepEqual(statuses(), [["w1", "starting"]]);
  subagents().markRunning("w1");
  assert.deepEqual(statuses(), [["w1", "running"]]);
  subagents().markDone("w1");
  assert.deepEqual(statuses(), [["w1", "done"]]);
});

test("a failure or stop changes its own row only", () => {
  start("w1");
  start("w2");
  start("w3");
  subagents().markFailed("w1");
  subagents().markStopped("w2");
  assert.deepEqual(statuses(), [["w1", "failed"], ["w2", "stopped"], ["w3", "starting"]]);
});

test("a finished subagent is not restarted by a late running event", () => {
  start("w1");
  subagents().markDone("w1");
  subagents().markRunning("w1");
  assert.deepEqual(statuses(), [["w1", "done"]]);
});

test("host lifecycle events drive the subagent store", () => {
  let publish;
  const disconnect = connectSubagentsIpc({
    subscribe: (listener) => ((publish = listener), () => {}),
    stop: async () => {},
  });
  publish({ type: "started", subagent: { id: "w1", name: "Researcher" } });
  publish({ type: "running", id: "w1" });
  assert.deepEqual(statuses(), [["w1", "running"]]);
  disconnect();
});

const streaming = () => useStreamingStore.getState();

test("streamed text does not notify composer subscribers", () => {
  let calls = 0;
  const unsubscribe = useComposerStore.subscribe(() => (calls += 1));
  streaming().appendText("hello ");
  streaming().appendReasoning("thinking");
  streaming().setStreamingToolName("read_file");
  unsubscribe();
  assert.equal(calls, 0);
});

test("each appended token reaches streaming subscribers, accumulated", () => {
  const seen = [];
  const unsubscribe = useStreamingStore.subscribe((state) => seen.push(state.streamingText));
  for (const token of ["a", "b", "c"]) streaming().appendText(token);
  unsubscribe();
  assert.deepEqual(seen, ["a", "ab", "abc"]);
});

test("clearing the stream resets text, reasoning and tool name but not the expand choice", () => {
  streaming().appendText("partial");
  streaming().appendReasoning("why");
  streaming().setStreamingToolName("view_image");
  streaming().setReasoningExpanded(true);
  streaming().clear();
  assert.equal(streaming().streamingText, "");
  assert.equal(streaming().streamingReasoning, "");
  assert.equal(streaming().streamingToolName, null);
  assert.equal(streaming().reasoningExpanded, true);
});

const inSession = (sessionId = "session-a") => {
  const guards = createRuntimeGuards();
  return { guards, scope: guards.openSession(sessionId) };
};

test("only the newest request of a session is current", () => {
  const { guards } = inSession();
  const first = guards.beginRequest();
  const second = guards.beginRequest();
  assert.equal(guards.isCurrent(first), false);
  assert.equal(guards.isCurrent(second), true);
});

test("a request from before a session switch and back is stale", () => {
  const { guards } = inSession();
  const old = guards.beginRequest();
  guards.openSession("session-b");
  guards.openSession("session-a");
  const current = guards.beginRequest();
  assert.equal(guards.isCurrent(old), false);
  assert.equal(guards.isCurrent(current), true);
});

test("a late frame from an earlier opening of the same session is rejected", () => {
  const { guards, scope } = inSession();
  guards.openSession("session-b");
  guards.openSession("session-a");
  assert.equal(guards.acceptsFrame(scope, { sessionId: "session-a" }), false);
  assert.equal(guards.acceptsFrame(guards.scope(), { sessionId: "session-a" }), true);
});

test("a frame for another session is rejected", () => {
  const { guards, scope } = inSession();
  assert.equal(guards.acceptsFrame(scope, { sessionId: "session-b" }), false);
  assert.equal(guards.acceptsFrame(scope, { sessionId: "session-a" }), true);
});

test("invalidating a request keeps the session scope", () => {
  const { guards, scope } = inSession();
  const request = guards.beginRequest();
  guards.invalidateRequest();
  assert.equal(guards.isCurrent(request), false);
  assert.equal(guards.acceptsFrame(scope, { sessionId: "session-a" }), true);
});

test("guards refuse a request outside the active session", () => {
  const guards = createRuntimeGuards();
  assert.throws(() => guards.beginRequest("session-a"));
  assert.throws(() => guards.openSession(""));
  guards.openSession("session-a");
  assert.throws(() => guards.beginRequest("session-b"));
});
