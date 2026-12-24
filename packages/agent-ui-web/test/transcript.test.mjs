import { test } from "node:test";
import assert from "node:assert/strict";
import { createElement, useState } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { totalTokens } from "@rightkit/agent-ui-web/contexts/usage";
import { COLLAPSE_THRESHOLD, INITIAL_SHOW, diffLineMarker, gutterNumber, parseDiff, visibleDiffLines } from "@rightkit/agent-ui-web/components/diffParse";
import { matchingMessageIds, stepMatch, useTranscriptSearch } from "@rightkit/agent-ui-web/components/useTranscriptWindow";
import { approvalToolCallId, imageSource, messageBody } from "@rightkit/agent-ui-web/components/transcriptRules";
import { answerRows, readSessionStream, streamCursorAfter } from "@rightkit/agent-ui-web/contexts/SessionContext";

const delta = (seq, text) => ({ $kind: "assistantDelta", seq, text, isReasoning: false });
const completed = (seq, content) => ({ $kind: "assistantMessageCompleted", seq, message: { content } });
const notice = { id: "goalProgressUpdated-7", role: "tool", text: "Goal active" };
const said = (rows) => rows.map((row) => [row.role, row.text, Boolean(row.streaming)]);

test("an answer with a notice under it is shown once", () => {
  let rows = answerRows([], delta(7, "Hello "));
  rows = answerRows([...rows, notice], delta(7, "world"));
  rows = answerRows(rows, completed(8, "Hello world"));
  assert.deepEqual(said(rows), [["assistant", "Hello world", false], ["tool", "Goal active", false]]);
});

test("text before a tool call stays its own row", () => {
  let rows = answerRows([], delta(1, "Looking"));
  rows = answerRows(rows, { $kind: "toolCallStarted", seq: 2, call: { id: "c1", name: "shell" } });
  rows = answerRows([...rows, { id: "tc1", role: "tool", text: "shell" }], completed(3, "Done"));
  assert.deepEqual(said(rows), [["assistant", "Looking", false], ["tool", "shell", false], ["assistant", "Done", false]]);
});

test("a resync reads the stored events after the cursor and never takes its own number", async () => {
  const frames = [
    { $kind: "toolCallStarted", seq: 5 },
    { $kind: "streamResyncRequired", seq: 99 },
  ];
  const body = new Response(frames.map((frame) => `data: ${JSON.stringify(frame)}\n\n`).join("")).body;
  const pages = [
    { events: [{ $kind: "toolApprovalRequested", seq: 6 }], next: 6, complete: false },
    { events: [{ $kind: "toolApprovalResolved", seq: 7 }], next: 8, complete: true },
  ];
  const cursor = { current: 4 };
  const applied = [];
  const asked = [];
  await readSessionStream({
    body,
    cursor,
    apply: (event) => {
      const next = streamCursorAfter(event, cursor.current);
      if (next === null) return;
      cursor.current = next;
      applied.push(event.seq);
    },
    replayPage: async (after) => {
      asked.push(after);
      return Response.json(pages.shift());
    },
    stopped: () => false,
  });
  assert.deepEqual(applied, [5, 6, 7]);
  assert.deepEqual(asked, [5, 6]);
  assert.equal(cursor.current, 8);
});

test("live text sharing a stored event's number is kept and moves no cursor", () => {
  const delta = { $kind: "assistantDelta", seq: 7 };
  assert.equal(streamCursorAfter(delta, 7), 7);
  assert.equal(streamCursorAfter({ $kind: "assistantDelta", seq: 8 }, 7), 7);
  assert.equal(streamCursorAfter({ $kind: "assistantMessageCompleted", seq: 8 }, 7), 8);
  assert.equal(streamCursorAfter({ $kind: "toolCallStarted", seq: 7 }, 7), null);
});

test("search ignores case, and an empty query matches nothing", () => {
  const msgs = [{ id: "a", role: "user", text: "Build it" }, { id: "b", role: "assistant", text: "done" }, { id: "c", role: "tool", text: "rebuild" }];
  assert.deepEqual(matchingMessageIds(msgs, "BUILD"), ["a", "c"]);
  assert.deepEqual(matchingMessageIds(msgs, ""), []);
});

test("stepping through matches wraps at both ends and survives no matches", () => {
  assert.equal(stepMatch(2, 3, 1), 0);
  assert.equal(stepMatch(0, 3, -1), 2);
  assert.equal(stepMatch(0, 0, 1), 0);
  assert.equal(stepMatch(0, 0, -1), 0);
});

test("a new query starts at its first match", () => {
  const msgs = ["ab", "ab", "a"].map((text, index) => ({ id: String(index), role: "user", text }));
  const steps = [(search) => search.setSearchQuery("a"), (search) => search.previousMatch(), (search) => search.setSearchQuery("ab")];
  const seen = [];
  renderToStaticMarkup(createElement(function Probe() {
    const [step, setStep] = useState(0);
    const search = useTranscriptSearch(msgs);
    seen[step] = [search.currentMatchIndex, search.matchingIds.length];
    if (step < steps.length) {
      steps[step](search);
      setStep(step + 1);
    }
    return null;
  }));
  assert.deepEqual(seen, [[0, 0], [0, 3], [2, 3], [0, 2]]);
});

test("the token total counts cached tokens too", () => {
  assert.equal(totalTokens({ promptTokens: 1, completionTokens: 20, cacheReadTokens: 300, cacheCreationTokens: 4000, costUsd: 9 }), 4321);
});

test("a diff over the threshold shows its first lines until it is expanded", () => {
  const lines = parseDiff(Array.from({ length: COLLAPSE_THRESHOLD + 1 }, () => " same").join("\n"));
  const collapsed = visibleDiffLines(lines, false);
  assert.equal(collapsed.lines.length, INITIAL_SHOW);
  assert.equal(collapsed.hiddenCount, COLLAPSE_THRESHOLD + 1 - INITIAL_SHOW);
  assert.deepEqual(visibleDiffLines(lines, true), { lines, collapsible: true, hiddenCount: 0 });
  assert.equal(visibleDiffLines(lines.slice(1), false).collapsible, false);
});

test("added lines carry the new number and the others the old one", () => {
  const lines = parseDiff("@@ -5,2 +9,2 @@\n same\n-old\n+new");
  assert.deepEqual(lines.map(gutterNumber), [undefined, 5, 6, 10]);
});

test("only a finished answer is markdown, and a diff is drawn as one", () => {
  const patch = "@@ -1 +1 @@\n-a\n+b";
  assert.equal(messageBody({ role: "assistant", text: "hello" }), "markdown");
  assert.equal(messageBody({ role: "assistant", text: "hello", streaming: true }), "text");
  assert.equal(messageBody({ role: "assistant", text: patch }), "diff");
  assert.equal(messageBody({ role: "assistant", text: patch, streaming: true }), "text");
  assert.equal(messageBody({ role: "tool", text: patch }), "diff");
  assert.equal(messageBody({ role: "tool", text: "done" }), "text");
  assert.equal(messageBody({ role: "user", text: patch }), "text");
});

test("an approval, an image and a diff line say what they are", () => {
  assert.equal(approvalToolCallId({ role: "approval", toolCallId: "t1" }), "t1");
  assert.equal(approvalToolCallId({ role: "approval" }), undefined);
  assert.equal(approvalToolCallId({ role: "tool", toolCallId: "t1" }), undefined);
  assert.equal(imageSource({ type: "image", mimeType: "image/png", data: "AAAA" }), "data:image/png;base64,AAAA");
  assert.equal(imageSource({ type: "file", mimeType: "text/plain", data: "AAAA" }), undefined);
  assert.deepEqual(["add", "remove", "context", "header"].map(diffLineMarker), ["+", "-", " ", " "]);
});
