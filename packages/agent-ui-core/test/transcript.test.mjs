import { test } from "node:test";
import assert from "node:assert/strict";
import {
  createTranscriptRenderCache,
  layoutTranscriptRows,
  projectTranscriptGroups,
  transcriptViewportWindow,
} from "@rightkit/agent-ui-core/lib/performance/longTranscriptRender";
import {
  assistantToolCalls,
  isInternalRunFailure,
  normalizeTranscriptMessage,
  visibleTranscriptMessages,
} from "@rightkit/agent-ui-core/lib/transcriptMessages";
import {
  literalFindRegex,
  markdownSearchMatches,
  MAX_TRANSCRIPT_SEARCH_MATCHES,
  searchTranscript,
  TranscriptSearch,
} from "@rightkit/agent-ui-core/lib/transcriptSearch";

const createdAt = "2026-08-29T00:00:00Z";
const user = (id, content) => ({ $kind: "user", id, createdAt, content, pinned: false });
const assistant = (id, content) => ({ $kind: "assistant", id, createdAt, content, toolCalls: [], pinned: false });
const input = (messages) => ({ messages, pendingQuestion: null, density: "normal" });

test("the prepared groups are reused while the rows are the same objects", () => {
  const messages = [user("u-1", "Build it"), assistant("a-1", "Done")];
  const cache = createTranscriptRenderCache();
  const first = projectTranscriptGroups(cache, input(messages));
  assert.equal(projectTranscriptGroups(cache, input([...messages])), first);
});

test("a replaced streamed row rebuilds the groups even at the same length", () => {
  const messages = [user("u-1", "Build it"), assistant("a-1", "Done")];
  const cache = createTranscriptRenderCache();
  const first = projectTranscriptGroups(cache, input(messages));
  const second = projectTranscriptGroups(cache, input([messages[0], assistant("a-1", "Gone")]));
  assert.notEqual(second, first);
  assert.notEqual(second[1], first[1]);
});

test("row layout uses measured sizes and gaps, and the window overscans the viewport", () => {
  const layout = layoutTranscriptRows(200, new Map([[0, 120], [1, 144]]), 96, 8);
  assert.deepEqual(layout.rows[0], { index: 0, start: 0, size: 120 });
  assert.deepEqual(layout.rows[1], { index: 1, start: 128, size: 144 });
  assert.equal(layout.totalSize, 200 * 96 + 199 * 8 + 72);
  const window = transcriptViewportWindow(layout, 0, 240, 2);
  assert.equal(window.first, 0);
  assert.equal(window.last, 5);
  assert.deepEqual(window.rows.map((row) => row.index), [0, 1, 2, 3, 4]);
});

test("a stored assistant message without toolCalls is a turn with no tools", () => {
  const message = { $kind: "assistant", id: "final", createdAt, content: "ready", pinned: false };
  assert.deepEqual(assistantToolCalls(message), []);
  assert.deepEqual(normalizeTranscriptMessage(message).toolCalls, []);
});

test("blueprint bootstrap notes are hidden, by id or by their opening words", () => {
  const rows = [
    user("u1", "hello"),
    assistant("blueprint-init-1", "ordinary words"),
    assistant("a-2", "Blueprint verified: OKF understanding bundle written"),
    assistant("final", "done"),
  ];
  assert.deepEqual(visibleTranscriptMessages(rows).map((row) => row.id), ["u1", "final"]);
});

test("a blueprint initialization failure stays out of the user's status", () => {
  assert.equal(isInternalRunFailure({ $kind: "runFailed", sessionId: "s1", seq: 12, createdAt, kind: "blueprint_init", error: "401" }), true);
});

test("search is literal and ignores case", () => {
  const [matches, limited] = markdownSearchMatches("Waku **waku** WAKU", literalFindRegex("waku"), 20);
  assert.equal(limited, false);
  assert.deepEqual(matches.map((match) => match.range), [{ start: 0, end: 4 }, { start: 7, end: 11 }, { start: 14, end: 18 }]);
});

test("search ranges are UTF-8 byte offsets", () => {
  const [matches] = markdownSearchMatches("\u4e16**\u754c** \u4e16\u754c", literalFindRegex("\u754c"), 20);
  assert.deepEqual(matches.map((match) => match.range), [{ start: 5, end: 8 }, { start: 14, end: 17 }]);
});

test("search matches carry the ordinal of their markdown block", () => {
  const [matches] = markdownSearchMatches("first\n\n> needle\n\n```txt\nneedle\n```", literalFindRegex("needle"), 20);
  assert.deepEqual(matches.map((match) => match.ordinal), [1 << 16, 2 << 16]);
});

test("search says when the match cap cuts the results", () => {
  assert.equal(MAX_TRANSCRIPT_SEARCH_MATCHES, 20_000);
  const result = searchTranscript([user("u1", "x".repeat(MAX_TRANSCRIPT_SEARCH_MATCHES + 1))], "x");
  assert.equal(result.matches.length, MAX_TRANSCRIPT_SEARCH_MATCHES);
  assert.equal(result.limited, true);
});

test("a match carries its message and row, and selection starts at the origin row", () => {
  const result = searchTranscript([user("u1", "needle"), user("u2", "needle"), user("u3", "after")], "needle", {
    originRow: 4,
    rowIndexForMessage: (index) => index * 4,
  });
  const second = result.matches[1];
  assert.equal(second.messageIndex, 1);
  assert.equal(second.rowIndex, 4);
  assert.equal(second.messageId, "u2");
  assert.deepEqual(second.text.range, { start: 0, end: 6 });
  assert.equal(result.current, 1);
});

test("search navigation wraps both ways and names the target row", () => {
  const search = new TranscriptSearch();
  search.refresh([user("u1", "needle"), user("u2", "needle")], "needle");
  assert.equal(search.target().key, "message-u1");
  search.navigate();
  assert.equal(search.target().key, "message-u2");
  assert.equal(search.target().rowIndex, 1);
  search.navigate();
  assert.equal(search.target().current, 0);
  search.navigate(true);
  assert.equal(search.target().current, 1);
});
