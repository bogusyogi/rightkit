import { test } from "node:test";
import assert from "node:assert/strict";
import { buildStageDiffHunkPayload, looksLikeDiff, parseDiffHunks, parseDiffRows } from "@rightkit/agent-ui-hooks/components/workbench/diffModel";
import { deletePlanStep, movePlanStep, parseEditablePlan, updatePlanStep } from "../dist/components/workbench/planEditing.js";
import { buildStructuredQuestionAnswers, submitStructuredAnswers } from "../dist/components/workbench/structuredAnswers.js";
import { turnResultSections, turnTestsReading } from "../dist/components/workbench/useResultSummary.js";
import { driverStripButtons } from "../dist/components/workbench/useDriverLifecycleStrip.js";
import { scheduleIdFixed } from "../dist/components/runtime/scheduleDraft.js";
import { canRefreshTriggers, triggerIdLocked } from "../dist/components/runtime/useWebhookTriggers.js";
import { preferenceManifest, validateApplyResponse } from "../dist/components/runtime/contextAdmission.js";
import { inboxKindLabel, summarizeWorkflowVersion } from "../dist/components/runtime/WorkflowControlPanels.js";
import { parseMarkdown } from "../dist/components/runtime/markdownArtifact.js";
import { FINDING_GROUPS, isCouncilJoinLink, isTerminalFinding, receiptAnchor } from "../dist/components/runtime/reviewRoom.js";
import { mopRateTier, scoreTier } from "../dist/components/runtime/scoreTier.js";
import { benchmarkRepeatsAllowed } from "../dist/components/runtime/useBenchmarkForm.js";
import { workspaceFileActions } from "../dist/components/runtime/useWorkspaceFileViewer.js";
import { runtimeLabel } from "../dist/components/runtime/runtimeTabs.js";
import { messageTargetText } from "../dist/components/runtime/runtimeUtils.js";
import { canOpenRunArtifact } from "../dist/components/runtime/recipeRules.js";
import { canBindSessionSpec } from "../dist/components/runtime/specs/derivations.js";
const pick = (actual, expected) => assert.deepEqual(Object.fromEntries(Object.keys(expected).map((key) => [key, actual[key]])), expected);
test("a unified diff tracks old and new line numbers", () => {
  const rows = parseDiffRows(["@@ -10,2 +10,3 @@", " context", "-old line", "+new line", "+extra line"].join("\n"));
  assert.equal(rows.length, 5);
  pick(rows[0], { kind: "hunk", text: "@@ -10,2 +10,3 @@" });
  pick(rows[1], { kind: "ctx", oldN: 10, newN: 10, text: "context" });
  pick(rows[2], { kind: "del", oldN: 11, newN: null, text: "old line" });
  pick(rows[3], { kind: "add", oldN: null, newN: 11, text: "new line" });
  pick(rows[4], { kind: "add", oldN: null, newN: 12, text: "extra line" });
});
test("a unified diff is recognised", () => {
  assert.equal(looksLikeDiff("@@ -1,1 +1,1 @@\n-before\n+after"), true);
});
test("hunks are grouped under their file, each with its own patch", () => {
  const header = ["diff --git a/src/example.ts b/src/example.ts", "index 1111111..2222222 100644", "--- a/src/example.ts", "+++ b/src/example.ts"];
  const first = ["@@ -10,2 +10,2 @@", " keep", "-old value", "+new value"];
  const hunks = parseDiffHunks([...header, ...first, "@@ -20,1 +20,2 @@", "-remove me", "+replace me", "+and add this"].join("\n"));
  assert.equal(hunks.length, 2);
  pick(hunks[0], { filePath: "src/example.ts", header: "@@ -10,2 +10,2 @@", index: 0 });
  assert.deepEqual(hunks[0].rows.map((row) => [row.kind, row.text]), [["hunk", "@@ -10,2 +10,2 @@"], ["ctx", "keep"], ["del", "old value"], ["add", "new value"]]);
  assert.equal(hunks[0].patch, [...header, ...first].join("\n"));
});
test("staging a hunk sends that hunk and the decision", () => {
  const hunk = { id: "src/example.ts:0", index: 0, filePath: "src/example.ts", header: "@@ -10,2 +10,2 @@", patch: "@@ -10,2 +10,2 @@\n-old\n+new" };
  assert.deepEqual(buildStageDiffHunkPayload("tool-7", hunk, "approve"), {
    toolCallId: "tool-7", decision: "approve", hunkId: "src/example.ts:0", hunkIndex: 0,
    filePath: "src/example.ts", hunkHeader: "@@ -10,2 +10,2 @@", patch: "@@ -10,2 +10,2 @@\n-old\n+new",
  });
});
test("content lines starting with three signs stay inside the hunk", () => {
  const rows = parseDiffRows("@@ -1,2 +1,2 @@\n----not a file header\n++++not a file header");
  assert.deepEqual(rows.map((row) => [row.kind, row.text]), [["hunk", "@@ -1,2 +1,2 @@"], ["del", "---not a file header"], ["add", "+++not a file header"]]);
});
test("a checklist plan is parsed without losing the text around it", () => {
  const draft = parseEditablePlan("Plan:\n1. Inspect state\n- Add tests\n- [ ] Wire UI\nNotes stay visible");
  assert.equal(draft.intro, "Plan:");
  assert.deepEqual(draft.steps.map((step) => step.text), ["Inspect state", "Add tests", "Wire UI"]);
  assert.equal(draft.outro, "Notes stay visible");
});
test("plan steps are edited, deleted and moved with stable ids", () => {
  const draft = parseEditablePlan("- First\n- Second\n- Third");
  const updated = updatePlanStep(draft, draft.steps[1].id, "Middle");
  const moved = movePlanStep(deletePlanStep(updated, draft.steps[0].id), draft.steps[2].id, -1);
  assert.deepEqual(moved.steps.map((step) => step.text), ["Third", "Middle"]);
  assert.deepEqual(moved.steps.map((step) => step.id), [draft.steps[2].id, draft.steps[1].id]);
});
const questions = [{ question: "Which approach?", header: "Approach", multiSelect: false, options: [{ label: "Option A", description: "" }, { label: "Option B", description: "" }] }];
const answers = (list, selected, otherText = "") => buildStructuredQuestionAnswers(list, [{ selected, otherText }], "Other");
test("a single-select answer is keyed by the question index, as the engine reads it", () => {
  assert.deepEqual(answers(questions, ["Option A"]), { 0: "Option A" });
});
test("multi-select answers stay a list", () => {
  assert.deepEqual(answers([{ ...questions[0], multiSelect: true }], ["Option A", "Option B"]), { 0: ["Option A", "Option B"] });
});
test("typed text replaces the Other choice", () => {
  assert.deepEqual(answers(questions, ["Other"], "a different framework"), { 0: "a different framework" });
});
test("pending and adjudicated preference manifests are accepted", () => {
  const manifest = { schema_version: "1.3", batch_id: "batch-1", created_at: "2026-09-22T00:00:00Z", installation_id: "install-1", canonical_pool_sha256: "pool-1", source_refs: [], source_session_ids: [], records: [], manifest_sha256: "manifest-1" };
  assert.equal(preferenceManifest(manifest).manifest_sha256, "manifest-1");
  assert.equal(preferenceManifest({ ...manifest, semantic_adjudication: { verdict: "accept" } }).manifest_sha256, "manifest-1");
});
test("admitted records need a valid apply response and an admission receipt", () => {
  const response = { valid: true, errors: [], accepted_record_ids: ["record-1"] };
  assert.doesNotThrow(() => validateApplyResponse({ response: { ...response, accepted_record_ids: [], manifest_hash: "manifest-1" } }));
  assert.doesNotThrow(() => validateApplyResponse({ response, cortex_receipt: { receipt_id: "receipt-1" } }));
  assert.throws(() => validateApplyResponse({ response }), /Cortex admission receipt/);
  assert.throws(() => validateApplyResponse({ response: { valid: false, errors: ["rejected"] } }), /rejected/);
});
test("each workflow attention kind is named", () => {
  assert.equal(inboxKindLabel("approval"), "Approval required");
  assert.equal(inboxKindLabel("uncertain_effect"), "Effect outcome uncertain");
  assert.equal(inboxKindLabel("deliverable"), "Deliverable ready");
});
test("a workflow version shows workspace, capabilities, budgets, trigger and version", () => {
  const detail = summarizeWorkflowVersion({
    id: "v1", versionNumber: 3, publicationState: "published", compiledPlanJson: "{}", createdAt: "now",
    definitionJson: JSON.stringify({ definition: { owner_scope: "workspace:/tmp/demo" }, nodes: [{ capabilities: ["fs.read"], retry: { max_attempts: 2 }, config: { max_runtime_ms: 5000 } }] }),
  }, { id: "t1", kind: "cron", enabled: false });
  pick(detail, { version: "v3 · published", trigger: "cron · paused", workspace: "workspace:/tmp/demo", location: "/tmp/demo", capabilities: "fs.read" });
  assert.ok(detail.budgets.includes("max_runtime_ms=5000"));
});
test("markdown headings of each level are parsed", () => {
  const blocks = parseMarkdown("# Title\n\n## Subhead\n\n### Sub-sub\n");
  pick(blocks[0], { kind: "heading", level: 1, text: "Title" });
  pick(blocks[1], { kind: "heading", level: 2, text: "Subhead" });
  pick(blocks[2], { kind: "heading", level: 3, text: "Sub-sub" });
});
test("fenced code is parsed with its language", () => {
  pick(parseMarkdown("```ts\nconst x = 1;\n```\n")[0], { kind: "code", lang: "ts", text: "const x = 1;" });
});
test("unordered lists are parsed", () => {
  pick(parseMarkdown("- one\n- two\n- three\n")[0], { kind: "list", items: ["one", "two", "three"] });
});
test("adjacent lines join into one paragraph", () => {
  pick(parseMarkdown("first line\nsecond line\n")[0], { kind: "paragraph", text: "first line second line" });
});
test("block quotes are parsed", () => {
  pick(parseMarkdown("> quoted line\n")[0], { kind: "quote", text: "quoted line" });
});
test("empty markdown has no blocks", () => {
  assert.deepEqual(parseMarkdown(""), []);
  assert.deepEqual(parseMarkdown("   \n\n   \n"), []);
});
test("review findings use the five fixed states", () => {
  assert.deepEqual(FINDING_GROUPS.map((group) => group.status), ["Open", "ExitProposed", "Recontested", "Folded", "Refuted"]);
});
test("an open or proposed finding is never terminal", () => {
  const terminal = (status) => isTerminalFinding({ finding_id: "f1", claim: "claim", severity: "medium", status });
  assert.deepEqual(["Open", "ExitProposed", "Recontested", "Folded", "Refuted"].map(terminal), [false, false, false, true, true]);
});
test("receipt anchors are stable and expose no file URI", () => {
  const anchor = receiptAnchor({ kind: "artifact", locator: "docs/plan.md", digest: "abc" }, 0);
  assert.equal(anchor, "room-receipt-artifact-0-docs-plan-md");
  assert.ok(!anchor.includes("file:"));
});
test("only the private loopback join link shape is accepted", () => {
  assert.equal(isCouncilJoinLink("http://127.0.0.1:43119/join/private-capability"), true);
  assert.equal(isCouncilJoinLink("http://127.0.0.1:43119/pair"), false);
  assert.equal(isCouncilJoinLink("http://example.com:43119/join/private-capability"), false);
  assert.equal(isCouncilJoinLink("http://127.0.0.1:43119/join/private-capability?copy=true"), false);
});
test("scores are graded at 0.85 and 0.6, and a MOP rate above 0.1 is a danger", () => {
  assert.deepEqual([0.85, 0.84, 0.6, 0.59].map(scoreTier), ["high", "medium", "medium", "low"]);
  assert.deepEqual([0.1, 0.11].map(mopRateTier), ["good", "danger"]);
});
test("a benchmark repeats between 1 and 20 times", () => {
  assert.deepEqual([0, 1, 2.5, 20, 21, 500, Number.NaN].map(benchmarkRepeatsAllowed), [false, true, false, true, false, false, false]);
});
test("only a ready, changed and settled buffer can be saved", () => {
  const buffer = { status: "ready", dirty: true, loading: false };
  assert.deepEqual(workspaceFileActions(buffer), { canRevert: true, canSave: true });
  assert.deepEqual(workspaceFileActions({ ...buffer, status: "stale" }), { canRevert: true, canSave: false });
  assert.deepEqual(workspaceFileActions({ ...buffer, status: "error" }), { canRevert: true, canSave: false });
  assert.deepEqual(workspaceFileActions({ ...buffer, status: "error", saveFailed: true }), { canRevert: true, canSave: true });
  assert.deepEqual(workspaceFileActions({ ...buffer, dirty: false }), { canRevert: false, canSave: false });
  assert.deepEqual(workspaceFileActions({ ...buffer, loading: true }), { canRevert: false, canSave: false });
});

test("a host's own view name wins over the shared one", () => {
  assert.equal(runtimeLabel("room"), "Review Room");
  assert.equal(runtimeLabel("room", { room: "Room" }), "Room");
  assert.equal(runtimeLabel("specs", { room: "Room" }), "Specs");
});

test("a message with no target went to everyone", () => {
  assert.equal(messageTargetText({ targetSessionId: null }, "all"), "all");
  assert.equal(messageTargetText({ targetSessionId: "s2" }, "all"), "s2");
});

test("only a run with an artifact opens one, and a bound spec is not bound again", () => {
  assert.equal(canOpenRunArtifact({ resultArtifactId: null }), false);
  assert.equal(canOpenRunArtifact({ resultArtifactId: "a1" }), true);
  assert.equal(canBindSessionSpec({ selectedIsBound: true }), false);
  assert.equal(canBindSessionSpec({ selectedIsBound: false }), true);
});

test("a goal check replaces the reviewer, and an unknown reviewer is not shown", () => {
  const reviewer = { role: "reviewer", model: null };
  const entries = [{ additions: 2, deletions: 1 }];
  assert.deepEqual(turnResultSections({ goalVerification: "failed", reviewer, entries }), {
    goalCheck: "failed", reviewedBy: undefined, changes: { files: 1, additions: 2, deletions: 1 }, hasChanges: true,
  });
  assert.deepEqual(turnResultSections({ goalVerification: null, reviewer, entries: undefined }).reviewedBy, { role: "reviewer", name: "reviewer" });
  assert.equal(turnResultSections({ goalVerification: null, reviewer: null, entries: [] }).reviewedBy, null);
  assert.equal(turnResultSections({ goalVerification: undefined, reviewer: undefined, entries: [] }).hasChanges, false);
});

test("a failed run reads the runner's words over the count", () => {
  assert.deepEqual(turnTestsReading({ failed: 2, passed: 1, outcome: "failed", words: "2 broke" }), { failed: true, words: "2 broke", count: 2 });
  assert.deepEqual(turnTestsReading({ failed: 0, passed: 3, outcome: "passed", words: "ok" }), { failed: false, words: null, count: 3 });
});

test("incomplete answers are never submitted", () => {
  const questions = [{ question: "?", multiSelect: false, options: [] }];
  const sent = [];
  for (const state of [{ selected: [], otherText: "" }, { selected: ["Other"], otherText: "  " }, { selected: ["Other"], otherText: "mine" }]) {
    submitStructuredAnswers(questions, [state], "Other", (answers) => sent.push(answers));
  }
  assert.deepEqual(sent, [{ 0: "mine" }]);
});

test("a recovery action replaces Retry and Manage", () => {
  assert.deepEqual(driverStripButtons("lease_expired", true), { recovery: true, retry: false, manage: false });
  assert.deepEqual(driverStripButtons(null, true), { recovery: false, retry: true, manage: true });
  assert.deepEqual(driverStripButtons(null, false), { recovery: false, retry: false, manage: true });
});

test("an id is fixed while editing, and triggers refresh only when connected and idle", () => {
  assert.equal(scheduleIdFixed({ editingId: "a" }), true);
  assert.equal(scheduleIdFixed({ editingId: null }), false);
  assert.equal(triggerIdLocked({ editingId: null }, true), true);
  assert.equal(triggerIdLocked({ editingId: null }, false), false);
  assert.deepEqual([[true, false], [true, true], [false, false]].map(([connected, loading]) => canRefreshTriggers(connected, loading)), [true, false, false]);
});
