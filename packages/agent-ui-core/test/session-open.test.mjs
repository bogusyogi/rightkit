import { test } from "node:test";
import assert from "node:assert/strict";
import { mainChatOccupied, openSession, openSessionIntentFromModifiers } from "../dist/lib/openSession.js";
import { initialHighlightIndex, orderedTaskIds, taskSwitcherColumnCount, TaskSwitcherUi } from "../dist/lib/taskSwitcher.js";
import { decodeSessionShareCode, encodeSessionShareCode, SessionShareCodeError } from "../dist/lib/sessionShareCode.js";

function open(id, intent, overrides = {}) {
  const log = [];
  openSession(id, (to) => log.push(["navigate", to]), intent, {
    activeSessionId: null,
    selectedStoredSessionId: null,
    workspaceIsPage: false,
    focusOpenSession: () => null,
    openSessionTile: (...args) => log.push(["tile", ...args]),
    reuseBlankDraftTile: () => false,
    canOpenSessionWindow: () => true,
    openSessionInNewWindow: (session) => log.push(["window", session]),
    sessionRoute: (session) => `/c/${session}`,
    ...overrides,
  });
  return log;
}

test("the main chat is occupied by a shown, live or resuming conversation", () => {
  assert.equal(mainChatOccupied("runtime-a", "stored-a"), true);
  assert.equal(mainChatOccupied("runtime-a", null), true);
  assert.equal(mainChatOccupied(null, "stored-a"), true);
  assert.equal(mainChatOccupied(null, null), false);
});

test("modifiers choose tab or window and otherwise keep the caller's base", () => {
  assert.equal(openSessionIntentFromModifiers(), "in-place");
  assert.equal(openSessionIntentFromModifiers(null), "in-place");
  assert.equal(openSessionIntentFromModifiers({}, "stack"), "stack");
  assert.equal(openSessionIntentFromModifiers({ metaKey: true }), "tab");
  assert.equal(openSessionIntentFromModifiers({ ctrlKey: true }), "tab");
  assert.equal(openSessionIntentFromModifiers({ metaKey: true, shiftKey: true }), "window");
  assert.equal(openSessionIntentFromModifiers({ shiftKey: true }), "in-place");
});

test("opening a session focuses, routes, stacks or pops out", () => {
  assert.deepEqual(open("s1", "in-place", { focusOpenSession: () => "tile" }), []);
  assert.deepEqual(open("s1", "in-place"), [["navigate", "/c/s1"]]);
  assert.deepEqual(open("s1", "in-place", { focusOpenSession: () => "main", workspaceIsPage: true }), [["navigate", "/c/s1"]]);
  assert.deepEqual(open("s1", "tab", { focusOpenSession: () => "tile" }), []);
  assert.deepEqual(open("s1", "tab"), [["tile", "s1", "center"]]);
  assert.deepEqual(open("s1", "stack", { selectedStoredSessionId: "s0" }), [["tile", "s1", "center"]]);
  const reused = [];
  assert.deepEqual(
    open("s1", "stack", { selectedStoredSessionId: "s0", reuseBlankDraftTile: (id) => (reused.push(id), true) }),
    [],
  );
  assert.deepEqual(reused, ["s1"]);
  assert.deepEqual(open("s1", "stack"), [["navigate", "/c/s1"]]);
  assert.deepEqual(open("s1", "window"), [["window", "s1"]]);
  assert.deepEqual(open("s2", "window", { canOpenSessionWindow: () => false }), [["tile", "s2", "center"]]);
  assert.deepEqual(open("", "in-place"), []);
});

test("the task switcher lists the ten most recently visited started tasks", () => {
  const recent = Array.from({ length: 12 }, (_, index) => `recent-${index}`);
  assert.deepEqual(
    orderedTaskIds("current", ["missing", ...recent], ["unvisited", "current", ...recent]),
    ["current", ...recent.slice(0, 9)],
  );
});

test("the first switch targets the previous task, reverse wraps, a draft can switch", () => {
  const ordered = ["current", "previous", "oldest"];
  assert.equal(initialHighlightIndex(ordered, "current", false), 1);
  assert.equal(initialHighlightIndex(ordered, "current", true), 2);
  assert.equal(initialHighlightIndex(["current"], "current", false), 0);
  const fromDraft = orderedTaskIds("draft", ["draft", "started"], ["started"]);
  assert.deepEqual(fromDraft, ["started"]);
  assert.equal(initialHighlightIndex(fromDraft, "draft", false), 0);
});

test("the switcher grid is capped at ten tasks and two rows", () => {
  assert.equal(taskSwitcherColumnCount(20, 1400), 5);
  assert.equal(taskSwitcherColumnCount(10, 520), 5);
  assert.equal(taskSwitcherColumnCount(4, 520), 2);
  assert.equal(taskSwitcherColumnCount(4, 180), 2);
});

test("the switcher snapshots order, cycles the highlight and commits once", () => {
  const switcher = new TaskSwitcherUi();
  switcher.recordAccess("previous");
  switcher.recordAccess("current");
  assert.equal(switcher.openSwitcher("current", ["current", "previous", "oldest"]), true);
  assert.deepEqual(switcher.snapshot.orderedSessionIds, ["current", "previous"]);
  switcher.cycle();
  assert.equal(switcher.snapshot.highlightedSessionId, "current");
  assert.equal(switcher.finish(false, "current", ["current", "previous"]), "current");
  assert.equal(switcher.isOpen, false);
});

const node = (id, label, status, timestamp, model = "example/model") => ({
  category: "workspace",
  id,
  label,
  model,
  status,
  timestamp,
});
const graph = () => ({
  clusters: [],
  edges: [
    { source: "s-a", target: "s-b" },
    { source: "s-b", target: "s-c" },
  ],
  nodes: [
    node("s-a", "API hardening", "running", 1_700_000_000),
    node("s-b", "Review daemon changes", "unread", 1_700_010_000),
    node("s-c", "Release notes", "idle", null, null),
  ],
  stats: {},
});
const topology = (g) => {
  const at = new Map(g.nodes.map((n, index) => [n.id, index]));
  return g.edges.map((edge) => [at.get(edge.source), at.get(edge.target)]);
};

test("a share code keeps the view graph and topology", async () => {
  const original = graph();
  const decoded = await decodeSessionShareCode(await encodeSessionShareCode(original));
  assert.equal(decoded.nodes.length, original.nodes.length);
  decoded.nodes.forEach((got, index) => {
    const source = original.nodes[index];
    for (const field of ["label", "category", "model", "status"]) assert.equal(got[field], source[field], field);
    if (source.timestamp === null) assert.equal(got.timestamp, null);
    else assert.ok(Math.abs(got.timestamp - source.timestamp) <= 4);
  });
  assert.deepEqual(topology(decoded), topology(original));
});

test("a share code is opaque, URL-safe, versioned and drops dangling edges", async () => {
  const code = await encodeSessionShareCode(graph());
  assert.ok(code.startsWith("CRS"));
  assert.match(code.slice(3), /^[A-Za-z0-9_-]+$/);
  assert.ok(code.length < JSON.stringify(graph()).length);
  assert.equal(code.includes("API hardening"), false);
  const dangling = graph();
  dangling.edges.push({ source: "s-a", target: "missing" });
  assert.equal((await decodeSessionShareCode(await encodeSessionShareCode(dangling))).edges.length, 2);
});

test("a share code survives clipboard wrapping and refuses garbage or corruption", async () => {
  const empty = await encodeSessionShareCode({ clusters: [], edges: [], nodes: [], stats: {} });
  const wrapped = ` ${empty.slice(0, 5)}\n${empty.slice(5)}\t`;
  assert.equal((await decodeSessionShareCode(wrapped)).nodes.length, 0);
  await assert.rejects(async () => decodeSessionShareCode("not a real code !!!"), SessionShareCodeError);
  const code = await encodeSessionShareCode(graph());
  const at = Math.floor(code.length / 2);
  const corrupted = `${code.slice(0, at)}${code[at] === "A" ? "B" : "A"}${code.slice(at + 1)}`;
  await assert.rejects(async () => decodeSessionShareCode(corrupted), SessionShareCodeError);
});
