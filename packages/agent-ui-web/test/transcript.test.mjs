import { test } from "node:test";
import assert from "node:assert/strict";
import { COLLAPSE_THRESHOLD, INITIAL_SHOW, gutterNumber, parseDiff, visibleDiffLines } from "@rightkit/agent-ui-web/components/diffParse";
import { matchingMessageIds, stepMatch } from "@rightkit/agent-ui-web/components/useTranscriptWindow";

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
