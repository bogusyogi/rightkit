import { test, beforeEach, after } from "node:test";
import assert from "node:assert/strict";

const values = new Map();
globalThis.localStorage = {
  getItem: (key) => values.get(key) ?? null,
  setItem: (key, value) => values.set(key, String(value)),
  removeItem: (key) => values.delete(key),
  clear: () => values.clear(),
};
const { projectLayoutOrDefault, readPersistedLayout, useLayoutStore } = await import("../dist/state/layoutStore.js");
const { useSidePanelStore } = await import("../dist/state/sidePanelStore.js");
const { attentionStateForSession, isActionableAttention, useSessionAttentionStore } = await import(
  "../dist/state/sessionAttentionStore.js"
);
after(() => {
  delete globalThis.localStorage;
});
beforeEach(() => {
  useSessionAttentionStore.getState().reset();
  useLayoutStore.setState({ byProject: {} });
  useSidePanelStore.setState({ open: false, tab: "background-tasks" });
  values.clear();
});

const layout = () => useLayoutStore.getState();
const dock = (id) => layout().byProject[id];

test("a new project keeps utility panes closed until it is changed", () => {
  assert.deepEqual(projectLayoutOrDefault({}, "fresh").visible, []);
  assert.equal(projectLayoutOrDefault({}, "fresh").rightTab, "files");
  layout().setVisible("fresh", ["files", "terminal"]);
  assert.deepEqual(dock("fresh").visible, ["files", "terminal"]);
  assert.deepEqual(readPersistedLayout().fresh.visible, ["files", "terminal"]);
});

test("tab, size, maximize and reset are per project", () => {
  layout().setRightTab("p1", "files");
  layout().setRightTab("p2", "artifacts");
  assert.equal(dock("p1").sizes.sidebar, 306);
  layout().setSize("p1", "sidebar", 360);
  assert.equal(dock("p1").sizes.sidebar, 360);
  layout().setMaximized("p1", "terminal");
  assert.equal(dock("p1").maximized, "terminal");
  layout().resetToDefault("p1");
  assert.equal(dock("p1").rightTab, "files");
  assert.equal(dock("p1").maximized, null);
  assert.deepEqual(dock("p1").visible, []);
  assert.equal(dock("p2").rightTab, "artifacts");
});

test("toggling a surface or the right panel opens, switches and closes it", () => {
  layout().toggleSurface("p1", "artifacts");
  assert.ok(dock("p1").visible.includes("artifacts"));
  assert.equal(dock("p1").rightTab, "artifacts");
  assert.equal(useSidePanelStore.getState().open, true);
  layout().toggleSurface("p1", "artifacts");
  assert.equal(dock("p1").visible.includes("artifacts"), false);

  layout().toggleRightPanel("p2", "files");
  layout().toggleRightPanel("p2", "artifacts");
  assert.deepEqual(dock("p2").visible, ["artifacts"]);
  assert.equal(dock("p2").rightTab, "artifacts");
  layout().toggleRightPanel("p2", "artifacts");
  assert.equal(useSidePanelStore.getState().open, false);
  assert.deepEqual(dock("p2").visible, []);
});

test("the toggle reads the visible panels, not the side-panel mirror", () => {
  layout().toggleRightPanel("p1", "files");
  useSidePanelStore.setState({ open: false });
  layout().toggleRightPanel("p1", "files");
  assert.deepEqual(dock("p1").visible, []);
});

test("a corrupt maximized pane is dropped when the stored layout is read", () => {
  values.set("cr.layout.v1", JSON.stringify({ p1: { maximized: "not-a-pane", visible: ["browser"] } }));
  const restored = readPersistedLayout();
  assert.equal(restored.p1.maximized, null);
  assert.deepEqual(restored.p1.visible, ["browser"]);
});

const attention = () => useSessionAttentionStore.getState();
const unread = () => JSON.parse(values.get("cr.session-attention.v1") ?? "{}").unreadSessionIds;

test("daemon row statuses share one projection", () => {
  attention().syncSessions([
    { id: "a", status: "in_progress" },
    { id: "b", status: "needs_input" },
    { id: "c", status: "failed" },
  ]);
  assert.deepEqual(attention().bySessionId, { a: "running", b: "needs-input", c: "failed" });
  assert.equal(isActionableAttention("failed"), true);
  assert.equal(isActionableAttention("needs-input"), true);
  assert.equal(isActionableAttention("background"), false);
  assert.equal(attentionStateForSession(null, "running"), "draft");
  assert.equal(attentionStateForSession("s1", "idle", { s1: "background" }), "background");
});

test("an unread completion is stored, never for the focused session, and cleared on open", () => {
  attention().setFocusedSession("open");
  attention().markFinished("open");
  attention().markFinished("away");
  assert.notEqual(attention().bySessionId.open, "unread");
  assert.equal(attention().bySessionId.away, "unread");
  assert.deepEqual(unread(), ["away"]);
  attention().setFocusedSession("away");
  assert.equal(attention().bySessionId.away, "idle");
  assert.deepEqual(unread(), []);
});

test("an away summary is kept until the session is forgotten", () => {
  const summary = { sessionId: "away", bullets: ["Finished the review"] };
  attention().setAwaySummary("away", summary);
  assert.deepEqual(attention().awaySummaryBySessionId.away, summary);
  attention().forgetSession("away");
  assert.equal(attention().awaySummaryBySessionId.away, undefined);
});
