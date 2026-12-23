import { test } from "node:test";
import assert from "node:assert/strict";
import { createElement as h } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import {
  activityActionLabel,
  activityDisplayTitle,
  activityFileChangeStats,
  activityRowDetail,
} from "../dist/components/activityLabelProjection.js";
import { parseGoals } from "../dist/components/goals/parser.js";
import GoalsPanel from "../dist/components/GoalsPanel.js";
import { ExecutionGraphPane } from "../dist/components/execution/ExecutionGraphPane.js";
import { LongTranscriptViewport } from "../dist/components/performance/LongTranscriptViewport.js";
import {
  CHAT_LIST_ANCHOR_OFFSET,
  getAnchoredTurnMetrics,
  getRowBottom,
  resolveChatListAnchoredEndSpace,
  resolveTimelineIsAtEnd,
} from "@rightkit/agent-ui-hooks/components/chat/timelineScrollAnchoring";

const has = (html, ...texts) => texts.forEach((text) => assert.ok(html.includes(text), text));
const lacks = (html, ...texts) => texts.forEach((text) => assert.ok(!html.includes(text), text));
const activity = (over) => ({ kind: "tool", title: "Tool", complete: true, ...over });

test("namespaced provider tools get a readable title", () => {
  const item = activity({ title: "mcp__threads__create_thread" });
  assert.equal(activityDisplayTitle(item), "Create thread");
  assert.equal(activityRowDetail(item), "Create thread");
  assert.equal(activityActionLabel(item), "Tool");
});

test("ask-user rows say that questions are asked", () => {
  const item = activity({ title: "AskUserQuestion", arguments: '{"questions":[]}' });
  assert.equal(activityDisplayTitle(item), "Ask questions");
  assert.equal(activityRowDetail(item), "");
  assert.equal(activityActionLabel(item), "Ask questions");
});

test("command, web search and plan activity titles state what is happening", () => {
  assert.equal(activityDisplayTitle(activity({ kind: "command", title: "bash", complete: false, arguments: JSON.stringify({ description: "Run focused tests" }) })), "Running command: Run focused tests");
  assert.equal(activityDisplayTitle(activity({ kind: "search", title: "web_search", arguments: JSON.stringify({ query: "Waku" }) })), "Searched the web for Waku");
  assert.equal(activityDisplayTitle(activity({ kind: "plan", title: "update_plan", complete: false })), "Updating plan");
});

test("a file change shows its file and diff counts, and a failed one shows none", () => {
  const item = activity({
    kind: "file-change",
    title: "apply_patch",
    arguments: JSON.stringify({ patch: "*** Begin Patch\\n*** Update File: /tmp/src/app.rs\\n@@\\n-old\\n+new\\n+more\\n*** End Patch" }),
  });
  assert.equal(activityDisplayTitle(item), "Edited app.rs");
  assert.deepEqual(activityFileChangeStats(item), { additions: 2, deletions: 1 });
  assert.equal(activityFileChangeStats({ ...item, failed: true }), null);
});

/** Runs `parse` and returns its result with the number of debug lines it logged. */
function logged(parse) {
  const original = console.debug;
  let count = 0;
  console.debug = () => { count += 1; };
  try {
    return { result: parse(), count };
  } finally {
    console.debug = original;
  }
}

test("goal tags parse as complete, block and progress updates", () => {
  assert.deepEqual(parseGoals("[goal-A: complete] ship landed"), [{ id: "A", op: "complete", evidence: "ship landed" }]);
});

test("a block tag carries its reason", () => {
  assert.deepEqual(parseGoals("[goal-B: block] waiting on API key"), [{ id: "B", op: "block", reason: "waiting on API key" }]);
});

test("a progress tag carries its note", () => {
  assert.deepEqual(parseGoals("[goal-C: progress] drafted 3 of 5 sections"), [{ id: "C", op: "progress", note: "drafted 3 of 5 sections" }]);
});

test("the goal operation is read regardless of case", () => {
  assert.deepEqual(parseGoals("[goal-A: COMPLETE] done"), [{ id: "A", op: "complete", evidence: "done" }]);
  assert.deepEqual(parseGoals("[goal-A: Block] nope"), [{ id: "A", op: "block", reason: "nope" }]);
});

const shipped = [{ id: "A", op: "complete", evidence: "shipped" }];

test("a goal header without a space after the colon parses", () => {
  assert.deepEqual(parseGoals("[goal-A:complete] shipped"), shipped);
});

test("an uppercase goal id keeps its case", () => {
  assert.deepEqual(parseGoals("[goal-ABC:complete] done"), [{ id: "ABC", op: "complete", evidence: "done" }]);
});

test("extra spaces inside a goal header are accepted", () => {
  assert.deepEqual(parseGoals("[goal-A : complete] shipped"), shipped);
});

test("surrounding whitespace in a goal header is accepted", () => {
  assert.deepEqual(parseGoals("[  goal-A:complete ] shipped"), shipped);
});

test("empty input has no goal updates", () => {
  assert.deepEqual(parseGoals(""), []);
  assert.deepEqual(parseGoals("   "), []);
});

test("a line with no goal header is skipped and logged", () => {
  const { result, count } = logged(() => parseGoals("just a plain line"));
  assert.deepEqual(result, []);
  assert.ok(count > 0);
});

test("an unknown goal operation is skipped and logged", () => {
  const { result, count } = logged(() => parseGoals("[goal-A: charged] over budget"));
  assert.deepEqual(result, []);
  assert.ok(count > 0);
});

test("blank lines are skipped without logging", () => {
  const { result, count } = logged(() => parseGoals("\n\n\n"));
  assert.deepEqual(result, []);
  assert.equal(count, 0);
});

test("valid goal lines survive malformed ones", () => {
  const text = ["[goal-A: complete] first done", "random chatter", "[goal-B: progress] halfway", "not a goal line either", "[goal-C: block] needs review"].join("\n");
  const { result, count } = logged(() => parseGoals(text));
  assert.deepEqual(result, [
    { id: "A", op: "complete", evidence: "first done" },
    { id: "B", op: "progress", note: "halfway" },
    { id: "C", op: "block", reason: "needs review" },
  ]);
  assert.ok(count > 0);
});

test("several goal updates in one turn keep their order", () => {
  const text = ["[goal-A: complete] done", "[goal-B: complete] done", "[goal-A: progress] earlier note (re-emitted)"].join("\n");
  assert.deepEqual(parseGoals(text), [
    { id: "A", op: "complete", evidence: "done" },
    { id: "B", op: "complete", evidence: "done" },
    { id: "A", op: "progress", note: "earlier note (re-emitted)" },
  ]);
});

test("a turn that is all chatter has no goal updates", () => {
  assert.deepEqual(logged(() => parseGoals("Hi there!\nLet's keep going.\n")).result, []);
});

const goal = (over = {}) => ({ id: "G1", title: "Ship the launch", status: "in_progress", lastUpdateTurn: 0, ...over });
const panel = (props) => renderToStaticMarkup(h(GoalsPanel, props));

test("each goal is listed with its status", () => {
  has(panel({ goals: [goal(), goal({ id: "G2", status: "blocked" }), goal({ id: "G3", status: "done" })] }),
    'data-goal-id="G1"', 'data-goal-id="G2"', 'data-goal-id="G3"', 'data-status="in_progress"', 'data-status="blocked"', 'data-status="done"', "Active", "Blocked", "Done");
});

test("an expanded goal shows its note", () => {
  has(panel({ goals: [goal({ note: "drafting the first 3 sections" })], expandedId: "G1" }), "drafting the first 3 sections");
});

test("a collapsed goal hides its note", () => {
  lacks(panel({ goals: [goal({ note: "should not render" })], expandedId: null }), "should not render");
});

test("a goal updated within five turns is not stale", () => {
  lacks(panel({ goals: [goal()], turn: 5 }), "goal-stale-banner");
});

test("a goal with no update for more than five turns asks what happened", () => {
  has(panel({ goals: [goal()], turn: 6 }), 'data-testid="goal-stale-banner"', "Mark done", "Still going", "Blocked");
});

test("only active goals go stale", () => {
  lacks(panel({ goals: [goal({ status: "done" }), goal({ id: "G2", status: "blocked" })], turn: 20 }), "goal-stale-banner");
});

test("the execution graph joins tasks and agents with dependency, model, tool and cost", () => {
  const task = {
    id: "verify", title: "Verify result", deps: ["build"], doneWhen: "checks pass", doneWhenPredicates: [], state: "blocked",
    category: "verification", estimatedDuration: "2m", assignedRole: "reviewer", escalationPath: "root", openQuestions: [],
    createdAt: "2026-08-26T00:00:00Z", updatedAt: "2026-08-26T00:00:01Z", taskStorePath: "ignored",
  };
  const agent = {
    subSessionId: "worker-1", role: "coder", taskTitle: "Build change", status: "running", startedAt: 1,
    model: "provider/model", toolUses: 2, lastTools: ["apply_patch"], elapsedMs: 4000,
  };
  const noop = () => {};
  const html = renderToStaticMarkup(h(ExecutionGraphPane, { tasks: [task], agents: [agent], costUsd: 0.25, onClose: noop, onStopAgent: noop, onOpenAgentSession: noop }));
  has(html, "daemon truth", "Verify result", "blocked by build", "provider/model", "Latest: apply_patch", "$0.2500");
});

const messages = (count) => Array.from({ length: count }, (_, index) => index % 2
  ? { $kind: "assistant", id: `assistant-${index}`, createdAt: "2026-08-29T00:00:01Z", content: `Answer ${index}`, toolCalls: [], pinned: false }
  : { $kind: "user", id: `user-${index}`, createdAt: "2026-08-29T00:00:00Z", content: `Prompt ${index}`, pinned: false });
const viewport = (count) => renderToStaticMarkup(h(LongTranscriptViewport, {
  density: "normal", messages: messages(count), pendingQuestion: null,
  renderGroup: (group) => h("article", { "data-testid": group.id }, group.id),
}));

test("an ordinary transcript renders in full", () => {
  has(viewport(4), 'data-transcript-render-mode="static"', 'data-testid="user-0"', 'data-testid="assistant-3"');
});

test("a long transcript renders only a window of rows", () => {
  const html = viewport(100);
  has(html, 'data-transcript-render-mode="virtualized"', 'data-index="0"');
  lacks(html, 'data-index="99"', 'data-testid="assistant-99"');
});

const state = (positions, sizes, scroll = 0, scrollLength = 700) => ({
  data: positions.map((_, index) => index), scroll, scrollLength,
  positionAtIndex: (index) => positions[index], sizeAtIndex: (index) => sizes[index],
});
const metrics = (list, anchorIndex = 1, composerOverlayHeight = 180) =>
  getAnchoredTurnMetrics({ state: list, anchorIndex, composerOverlayHeight, anchorOffset: 16 });

test("a row's bottom is its position plus its size", () => {
  assert.equal(getRowBottom(state([0, 120], [80, 40]), 1), 160);
});

test("an unmeasured row has no bottom", () => {
  assert.equal(getRowBottom(state([0], [80]), 5), null);
});

test("a zero-height row counts as one pixel", () => {
  assert.equal(getRowBottom(state([0, 120], [120, 0]), 1), 121);
});

test("an empty timeline has no turn metrics", () => {
  assert.equal(getAnchoredTurnMetrics({ state: state([], []), anchorIndex: 0, composerOverlayHeight: 180, anchorOffset: CHAT_LIST_ANCHOR_OFFSET }), null);
});

test("a turn that fits above the composer does not overflow", () => {
  const result = metrics(state([0, 300, 460], [240, 80, 140], 0, 760));
  assert.equal(result.turnHeight, 300);
  assert.equal(result.usableViewportHeight, 564);
  assert.equal(result.overflowsUsableViewport, false);
  assert.equal(result.targetScrollToRevealEnd, 36);
  assert.equal(result.scrollDeltaToRevealEnd, 36);
});

test("the scroll target is the real row end, not a reserved tail", () => {
  const result = metrics(state([0, 1720, 1880], [1600, 80, 120], 1900, 760));
  assert.equal(result.lastBottom, 2000);
  assert.equal(result.targetScrollToRevealEnd, 1436);
  assert.equal(result.scrollDeltaToRevealEnd, 0);
});

test("overflow is measured for the anchored turn only", () => {
  const result = metrics(state([0, 900, 1180], [800, 220, 300], 900, 760));
  assert.equal(result.turnHeight, 580);
  assert.equal(result.usableViewportHeight, 564);
  assert.equal(result.overflowsUsableViewport, true);
});

test("the scroll delta is the least that reveals the turn end", () => {
  const result = metrics(state([0, 900, 1180], [800, 220, 360], 900, 760));
  assert.equal(result.lastBottom, 1540);
  assert.equal(result.visibleUsableBottom, 1464);
  assert.equal(result.scrollDeltaToRevealEnd, 76);
});

test("the composer height reduces the usable viewport", () => {
  const list = state([0, 300], [120, 470]);
  assert.equal(metrics(list, 1, 0).overflowsUsableViewport, false);
  assert.equal(metrics(list, 1, 220).overflowsUsableViewport, true);
});

test("an anchor index past the end means the last row", () => {
  const result = metrics(state([0, 300], [240, 80], 0, 760), 99, 0);
  assert.equal(result.anchorTop, 300);
  assert.equal(result.turnHeight, 80);
});

test("at-end uses a tight band against the content length", () => {
  const at = (scroll) => resolveTimelineIsAtEnd({ contentLength: 2000, scroll, scrollLength: 600 });
  assert.equal(at(1400), true);
  assert.equal(at(1365), true);
  assert.equal(at(1300), false);
});

test("at-end falls back to the list flags without distances", () => {
  assert.equal(resolveTimelineIsAtEnd({ isNearEnd: true, isAtEnd: false }), true);
  assert.equal(resolveTimelineIsAtEnd({ isAtEnd: true }), true);
});

test("at-end is unknown without a state", () => {
  assert.equal(resolveTimelineIsAtEnd(undefined), undefined);
});

const rows = [{ id: "a" }, { id: "b" }, { id: "a" }];
const anchored = (id, options) => resolveChatListAnchoredEndSpace(rows, id, (row) => row.id, options);

test("no end space without an anchor", () => {
  assert.equal(anchored(null), undefined);
});

test("no end space when the anchor is not listed", () => {
  assert.equal(anchored("z"), undefined);
});

test("a resent message anchors to its last row", () => {
  assert.deepEqual(anchored("a"), { anchorIndex: 2, anchorOffset: CHAT_LIST_ANCHOR_OFFSET });
});

test("an explicit anchor offset is used", () => {
  assert.deepEqual(anchored("b", { anchorOffset: 40 }), { anchorIndex: 1, anchorOffset: 40 });
});
