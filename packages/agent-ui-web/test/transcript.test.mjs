import { test } from "node:test";
import assert from "node:assert/strict";
import { createElement, useState } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { totalTokens } from "@rightkit/agent-ui-web/contexts/usage";
import { COLLAPSE_THRESHOLD, INITIAL_SHOW, gutterNumber, parseDiff, visibleDiffLines } from "@rightkit/agent-ui-web/components/diffParse";
import { matchingMessageIds, stepMatch, useTranscriptSearch } from "@rightkit/agent-ui-web/components/useTranscriptWindow";
import { streamCursorAfter } from "@rightkit/agent-ui-web/contexts/SessionContext";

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
