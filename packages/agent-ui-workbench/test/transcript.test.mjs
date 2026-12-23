import { test } from "node:test";
import assert from "node:assert/strict";
import { githubRepositoryIdentity } from "@rightkit/agent-ui-core/lib/types/references";
import { groupTranscriptMessages, normalizeTranscriptDensity } from "@rightkit/agent-ui-core/lib/transcriptGroups";
import { buildInlineReferenceResolver } from "../dist/components/workbench/references/referenceRegistry.js";
import { splitTextReferences } from "../dist/components/workbench/textReferences.js";
import { extractExitCode, isImageBlock, parseImageBlock, parseToolArguments } from "../dist/components/workbench/transcriptParsing.js";
import { previewToolArguments, truncateOutput } from "../dist/components/workbench/transcriptDisplay.js";
import { foldTranscriptEvents } from "../dist/components/workbench/transcriptEvents.js";

const provenance = { source: "workspace_resolver", createdAt: "2026-07-20T00:00:00Z", trust: "workspaceTrusted" };
const fileRef = { id: "ref-file-1", kind: "workspace_file", destination: "/tmp/notes.md", filename: "notes.md", mime: "text/markdown", provenance, actions: ["open", "preview"] };
const skillRef = { id: "skill:blueprint", kind: "skill", destination: "@blueprint", filename: "Blueprint", provenance, actions: [] };
const resolve = (references, url) => buildInlineReferenceResolver(references).resolveByUrl(url);

test("an unknown path is not turned into a reference", () => {
  assert.equal(resolve([], "/tmp/unknown.txt"), undefined);
});

test("a known path becomes its reference", () => {
  assert.ok(splitTextReferences("see /tmp/notes.md please").some((segment) => segment.kind === "path" && segment.text === "/tmp/notes.md"));
  const { reference } = resolve([fileRef], "/tmp/notes.md");
  assert.deepEqual([reference.id, reference.kind], ["ref-file-1", "workspace_file"]);
});

test("a reference is also found by filename", () => {
  assert.equal(resolve([fileRef], "notes.md").reference.id, "ref-file-1");
});

test("a GitHub repository root becomes a repository chip", () => {
  assert.equal(githubRepositoryIdentity("https://github.com/stablyai/orca").label, "stablyai/orca");
});

test("other GitHub URLs and look-alike hosts stay external links", () => {
  for (const url of [
    "https://github.com/stablyai",
    "https://github.com/stablyai/orca/issues/1",
    "https://github.com/stablyai/orca/tree/main",
    "https://github.com.evil.test/stablyai/orca",
  ]) {
    assert.equal(githubRepositoryIdentity(url), null, url);
  }
});

test("only registered skill mentions become skill objects", () => {
  assert.ok(splitTextReferences("use @blueprint").some((segment) => segment.kind === "mention" && segment.name === "blueprint"));
  assert.equal(resolve([skillRef], "@blueprint").reference.kind, "skill");
  assert.equal(resolve([skillRef], "@nobody"), undefined);
});

const at = "2026-07-01T00:00:00Z";
const tool = (summary) => ({ $kind: "tool", id: "t1", createdAt: at, toolCallId: "tc1", summary, isError: false, pinned: false });

test("summary density groups processing without tool results", () => {
  const messages = [
    { $kind: "assistant", id: "a1", createdAt: at, content: "thinking", toolCalls: [{ id: "tc1", name: "read_file", argumentsJson: "{}" }], pinned: false },
    tool("ok"),
  ];
  const summary = groupTranscriptMessages(messages, null, "summary");
  const verbose = groupTranscriptMessages(messages, null, "verbose");
  assert.equal(summary[0].kind, "assistant:processing");
  assert.equal(summary[0].toolResults.length, 0);
  assert.equal(verbose[0].kind, "assistant:processing");
  assert.equal(verbose[0].toolResults.length, 1);
});

test("compact and comfortable are aliases of summary and verbose", () => {
  assert.equal(normalizeTranscriptDensity("compact"), "summary");
  assert.equal(normalizeTranscriptDensity("comfortable"), "verbose");
});

test("an image-block tool result renders as an image", () => {
  const summary = "[image-block]\npath: test.png\nsize: 100 bytes\nmime: image/png\ndimensions: 1x1\ndata_url: data:image/png;base64,iVBORw0KGgo=";
  assert.equal(isImageBlock(summary), true);
  const image = parseImageBlock(summary);
  assert.deepEqual([image.dataUrl, image.path], ["data:image/png;base64,iVBORw0KGgo=", "test.png"]);
});

test("another tool result renders as text", () => {
  assert.equal(isImageBlock("File read successfully: 42 lines"), false);
});

test("a tool card shows the tool name and its arguments", () => {
  assert.deepEqual(parseToolArguments(JSON.stringify({ command: "ls -la", cwd: "/tmp" })), [{ key: "command", value: "ls -la" }, { key: "cwd", value: "/tmp" }]);
});

test("long tool output is truncated and marked", () => {
  const { head, truncated } = truncateOutput("x".repeat(2500), 2000);
  assert.deepEqual([head.length, truncated], [2000, true]);
});

test("a tool card shows the exit code", () => {
  assert.equal(extractExitCode("... exit code: 0"), 0);
});

test("a tool card previews more arguments at a higher density and counts the rest", () => {
  const args = [1, 2, 3, 4, 5, 6];
  assert.deepEqual(previewToolArguments(args, "summary"), { shown: [1], hidden: 5 });
  assert.deepEqual(previewToolArguments(args, "normal"), { shown: [1, 2, 3], hidden: 3 });
  assert.deepEqual(previewToolArguments(args, "verbose"), { shown: [1, 2, 3, 4, 5], hidden: 1 });
  assert.deepEqual(previewToolArguments([1], "normal"), { shown: [1], hidden: 0 });
});

const base = { sessionId: "s", createdAt: at };
const edit = (seq, id, path) => ({ ...base, seq, $kind: "toolCallStarted", call: { id, name: "edit_file", argumentsJson: JSON.stringify({ path }) } });
const result = (seq, toolCallId, summary) => ({ ...base, seq, $kind: "toolResultAdded", result: { ...tool(summary), toolCallId } });
const diff = "@@ -1,1 +1,1 @@\n-old\n+new";

test("edit results collect into one group that closes with the assistant message", () => {
  const items = foldTranscriptEvents([
    { ...base, seq: 5, $kind: "assistantMessageCompleted" },
    edit(1, "c1", "a.ts"), result(2, "c1", diff), edit(3, "c2", "b.ts"), result(4, "c2", diff),
    edit(6, "c3", "c.ts"), result(7, "c3", diff),
  ]);
  assert.deepEqual(items.map((item) => item.kind), ["toolCall", "toolCall", "editedFiles", "toolCall", "editedFiles"]);
  assert.deepEqual(items[2].files.map((file) => file.filePath), ["a.ts", "b.ts"]);
  assert.deepEqual(items.map((item) => item.key).slice(2), ["edited-files-assistantMessageCompleted-5", "toolCallStarted-6", "edited-files-stream-end"]);
});

test("a result that is not a file change stays its own item", () => {
  const items = foldTranscriptEvents([edit(1, "c1", "a.ts"), result(2, "c1", "failed"), result(3, undefined, "note")]);
  assert.deepEqual(items.slice(1).map((item) => [item.kind, item.toolCallId, item.summary]), [["toolResult", "c1", "failed"], ["toolResult", null, "note"]]);
});

test("a withdrawn approval request is dropped and its resolution approves nothing", () => {
  const request = (seq, id) => ({ ...base, seq, $kind: "toolApprovalRequested", call: { id, name: "shell", argumentsJson: "{}" }, riskLabel: "", middlewareDecisions: [] });
  const resolved = (seq, toolCallId, reason) => ({ ...base, seq, $kind: "toolApprovalResolved", toolCallId, approved: true, reason });
  const items = foldTranscriptEvents([request(1, "c1"), request(2, "c2"), resolved(3, "c1", "cancelled"), resolved(4, "c2", "user")]);
  assert.deepEqual(items.map((item) => [item.kind, item.key]), [
    ["event", "toolApprovalRequested-2"], ["approvalWithdrawn", "toolApprovalResolved-3"], ["event", "toolApprovalResolved-4"],
  ]);
});
