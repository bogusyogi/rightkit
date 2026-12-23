import { test } from "node:test";
import assert from "node:assert/strict";
import { createElement as h } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import DiffView, { buildStageDiffHunkPayload, looksLikeDiff, parseDiffHunks, parseDiffRows } from "@rightkit/agent-ui-hooks/components/workbench/DiffView";
import { VirtualizedCodeBlock, VIRTUALIZE_THRESHOLD } from "../dist/components/VirtualizedCodeBlock.js";
import { ExecutionBadge, ForkBadge, SafeModeBadge, SpecBadge, ToolsetBadge } from "../dist/components/workbench/ContextBadges.js";
import { DispatchBadge } from "../dist/components/workbench/DispatchBadge.js";
import AwaySummaryCard from "../dist/components/workbench/AwaySummaryCard.js";
import TasksPane from "../dist/components/workbench/TasksPane.js";
import TranscriptSearchBar from "../dist/components/workbench/TranscriptSearchBar.js";
import ReasoningBlock from "../dist/components/workbench/ReasoningBlock.js";
import { deletePlanStep, movePlanStep, parseEditablePlan, updatePlanStep } from "../dist/components/workbench/planEditing.js";
import { buildStructuredQuestionAnswers } from "../dist/components/workbench/StructuredQuestionCard.js";
import ArtifactTrustBadge from "../dist/components/runtime/ArtifactTrustBadge.js";
import { preferenceManifest, validateApplyResponse } from "../dist/components/runtime/ContextRuntimePanel.js";
import HarnessRadarPanel from "../dist/components/runtime/HarnessRadarPanel.js";
import ObservabilityRuntimePanel from "../dist/components/runtime/ObservabilityRuntimePanel.js";
import { inboxKindLabel, summarizeWorkflowVersion } from "../dist/components/runtime/WorkflowControlPanels.js";
import { parseMarkdown } from "../dist/components/runtime/markdownArtifact.js";
import { FINDING_GROUPS, isCouncilJoinLink, isTerminalFinding, receiptAnchor } from "../dist/components/runtime/reviewRoom.js";
import WebhookTriggersRuntimePanel from "../dist/components/runtime/WebhookTriggersRuntimePanel.js";

const render = (component, props) => renderToStaticMarkup(h(component, props));
const has = (html, ...texts) => texts.forEach((text) => assert.ok(html.includes(text), text));
const lacks = (html, ...texts) => texts.forEach((text) => assert.ok(!html.includes(text), text));
const noop = () => {};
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

test("a diff view shows removals and additions", () => {
  assert.equal(looksLikeDiff("@@ -1,1 +1,1 @@\n-before\n+after"), true);
  has(render(DiffView, { text: "@@ -1,1 +1,1 @@\n-before\n+after" }), "before", "after");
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

test("a diff can be copied", () => {
  has(render(DiffView, { text: "@@ -1,1 +1,1 @@\n-before\n+after" }), 'aria-label="Copy diff"');
});

const lines = (count) => Array.from({ length: count }, (_, index) => ({ text: `line ${index}`, lineNumber: index + 1 }));

test("a small code block renders every line with numbers and language", () => {
  has(render(VirtualizedCodeBlock, { lines: lines(2), language: "typescript" }), 'data-code-block-mode="static"', 'data-language="typescript"', ">line 0<", ">1<");
});

test("a very large code block renders only a window", () => {
  const html = render(VirtualizedCodeBlock, { lines: lines(VIRTUALIZE_THRESHOLD + 1), language: "rust" });
  has(html, 'data-code-block-mode="virtualized"', 'data-index="0"');
  lacks(html, `>line ${VIRTUALIZE_THRESHOLD}<`);
});

test("a code block keeps caller styles and can omit line numbers", () => {
  const html = render(VirtualizedCodeBlock, { lines: [{ text: "info", isInfo: true }], language: "text", showLineNumbers: false, lineStyles: () => ({ color: "red" }) });
  has(html, "color:red", "info");
  lacks(html, "tools-edit-line-number");
});

test("no toolset badge without a toolset", () => {
  assert.equal(render(ToolsetBadge, {}), "");
  assert.equal(render(ToolsetBadge, { toolset: "   " }), "");
});

test("the toolset badge shows the trimmed name", () => {
  has(render(ToolsetBadge, { toolset: " core " }), "Toolset", ">core<", "Active toolset: core");
});

test("no execution badge for the local backend without a workspace", () => {
  assert.equal(render(ExecutionBadge, { executionBackend: "local" }), "");
  assert.equal(render(ExecutionBadge, {}), "");
});

test("the execution badge names a non-local backend", () => {
  has(render(ExecutionBadge, { executionBackend: "docker" }), "Exec", ">docker<", "Execution backend: docker");
});

test("the execution badge shows the workspace of a local backend", () => {
  has(render(ExecutionBadge, { executionBackend: "local", executionWorkspaceId: "ws-1" }), ">ws-1<", "Workspace: ws-1");
});

test("no safe mode badge when safe mode is off", () => {
  assert.equal(render(SafeModeBadge, { safeMode: false }), "");
  assert.equal(render(SafeModeBadge, {}), "");
});

test("safe mode says what is disabled", () => {
  has(render(SafeModeBadge, { safeMode: true }), "Safe", "user plugins, hooks, and persistent permission rules are disabled");
});

test("no fork badge without a parent", () => {
  assert.equal(render(ForkBadge, {}), "");
  assert.equal(render(ForkBadge, { forkedFromSessionId: null }), "");
});

test("the fork badge shows the parent session", () => {
  has(render(ForkBadge, { forkedFromSessionId: "session-42" }), "Fork", ">session-42<", "Forked from session: session-42");
});

test("no spec badge without a spec", () => {
  for (const props of [{}, { specId: null }, { specId: "   " }]) assert.equal(render(SpecBadge, props), "");
});

test("the spec badge shows the bound spec", () => {
  has(render(SpecBadge, { specId: "spec-9" }), "Spec", ">spec-9<", "Bound spec: spec-9");
});

test("the dispatch badge shows the strategy with its rationale", () => {
  has(render(DispatchBadge, { decision: { strategy: "multi-agent", rationale: "repo-wide work benefits from decomposition" } }),
    "multi-agent", 'title="repo-wide work benefits from decomposition"');
});

test("no dispatch badge before a decision", () => {
  assert.equal(render(DispatchBadge, { decision: null }), "");
});

const summary = (over = {}) => ({ sessionId: "s1", sinceIndex: 0, nextIndex: 5, messageCount: 5, userMessages: 2, assistantMessages: 2, toolResults: 1, errorCount: 0, latestAt: "2026-07-01T00:00:00Z", hasActivity: true, bullets: [], ...over });
const away = (props) => render(AwaySummaryCard, { summary: null, pending: false, available: true, onRefresh: noop, ...props });

test("no return digest when there is none and none is available", () => {
  assert.equal(away({ available: false }), "");
});

test("the return digest counts new updates", () => {
  has(away({ summary: summary({ messageCount: 7 }) }), "Return digest", "7 updates since the last digest");
});

test("new activity without a digest offers to summarize it", () => {
  has(away({}), "New session activity is ready to summarize");
});

test("refresh is disabled while the digest is pending", () => {
  has(away({ summary: summary(), pending: true }), 'disabled=""', "Refreshing");
});

test("the return digest lists its bullets", () => {
  has(away({ summary: summary({ bullets: ["Fixed the build", "Reviewed the diff"] }) }), "Fixed the build", "Reviewed the diff");
});

const at = "2026-08-11T00:00:00Z";
const task = (state) => ({ id: `task-${state}`, title: `Task ${state}`, deps: [], doneWhen: "verified", doneWhenPredicates: [], state, category: "test", estimatedDuration: "1m", assignedRole: "worker", escalationPath: "root", openQuestions: [], createdAt: at, updatedAt: at, taskStorePath: "/private/workspace/tasks.json" });

test("an empty task list says so", () => {
  const html = render(TasksPane, { tasks: [] });
  has(html, "No tasks yet");
  lacks(html, "Nothing here", "IN PROGRESS");
});

test("tasks are listed with their status and no absolute path as text", () => {
  const html = render(TasksPane, { tasks: [task("open"), task("inProgress")] });
  has(html, "Task open", "Task inProgress", "In progress", "2 tasks", "Workspace task records");
  lacks(html, ">/private/workspace/tasks.json<", "Nothing here");
});

const search = (props) => render(TranscriptSearchBar, { findQuery: "needle", setFindQuery: noop, findActive: 0, findCount: 0, findInputRef: { current: null }, closeFind: noop, stepFind: noop, ...props });

test("find shows its position, a capped count and its controls", () => {
  has(search({ findActive: 3, findCount: 20000, limited: true }), "Find in conversation", "3/20000+", 'aria-label="Previous match"', 'aria-label="Next match"', 'aria-label="Close find"');
});

test("find says when highlighting is unavailable and disables stepping", () => {
  has(search({ supportsHighlight: false }), "Find unavailable", "disabled");
});

test("reasoning is collapsed by default", () => {
  const html = render(ReasoningBlock, { content: "long private reasoning" });
  has(html, "Thinking");
  lacks(html, "long private reasoning");
});

test("expanded reasoning shows its content", () => {
  has(render(ReasoningBlock, { content: "long private reasoning", expanded: true }), "long private reasoning");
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
const answers = (list, selected, otherText = "") => buildStructuredQuestionAnswers(list, [{ selected, otherText }]);

test("a single-select answer is keyed by the question header", () => {
  assert.deepEqual(answers(questions, ["Option A"]), { Approach: "Option A" });
});

test("multi-select answers stay a list", () => {
  assert.deepEqual(answers([{ ...questions[0], multiSelect: true }], ["Option A", "Option B"]), { Approach: ["Option A", "Option B"] });
});

test("typed text replaces the Other choice", () => {
  assert.deepEqual(answers(questions, ["Other"], "a different framework"), { Approach: "a different framework" });
});

const artifact = (over) => ({ id: "artifact-1", path: "out/report.md", kind: "markdown", contentHash: "hash-1", shippable: false, producer: "agent", provenance: "generated", approvals: [], meta: "{}", createdAt: "2026-07-01T00:00:00Z", ...over });
const badge = (over) => render(ArtifactTrustBadge, { artifact: artifact(over) });
const verdict = { passed: true, juror: "juror", boundHash: "hash-1", summary: "ok" };

test("a shippable artifact says so with its approval count", () => {
  has(badge({ shippable: true, approvals: [{ approver: "reviewer", boundHash: "hash-1", createdAt: "2026-07-01T00:00:00Z" }] }), "Shippable", "Approval count: 1");
});

test("a verdict bound to old content is stale", () => {
  has(badge({ contentHash: "hash-2", verdict }), "Stale verdict", "border-warning");
});

test("a verdict bound to the current content shows Passed", () => {
  has(badge({ verdict }), "Passed");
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

const radar = (snapshot, over = {}) => render(HarnessRadarPanel, {
  snapshot: { sources: [], entries: [], capabilities: [], capabilityMap: {}, proposals: [], changes: [], validations: [], notes: [], ...snapshot },
  pendingPromotionId: null, schedulePending: false, onPromoteProposal: noop, onScheduleRefresh: noop, ...over,
});

test("an empty radar says nothing is mapped", () => {
  has(radar({}), "No capabilities mapped", "No radar entries");
});

test("the radar counts watched projects per capability", () => {
  has(radar({
    capabilities: ["codeReview"], capabilityMap: { codeReview: 3 },
    entries: [{ sourceId: "src-1", projectName: "acme/tool", repoUrl: "https://github.com/acme/tool", category: "linter", tags: ["ci"], summary: "Runs static analysis in CI." }],
  }), "3 watched projects", "acme/tool", "Runs static analysis in CI.");
});

test("the radar shows source validation and a pending schedule", () => {
  has(radar({ validations: [{ sourceId: "src-1", status: "warn", entryCount: 4, capabilityCount: 2, missingCapabilities: [], missingCategories: [], issues: [{ severity: "warn", code: "stale", message: "snapshot is 9 days old" }] }] }, { schedulePending: true }),
    "Source validation", "warn", "snapshot is 9 days old", "Scheduling");
});

test("the pending radar proposal shows Queuing", () => {
  has(radar({ proposals: [{ id: "prop-1", title: "Adopt a router", capability: "modelRouting", sourceId: "src-1", projectNames: ["acme/router"], rationale: "Turn-level cost routing." }] }, { pendingPromotionId: "prop-1" }),
    "Adopt a router", "Queuing", "Turn-level cost routing.");
});

const registry = { middleware: [], spans: [], observations: [] };
const observe = (props) => render(ObservabilityRuntimePanel, { middleware: registry, spans: [], observations: [], ...props });

test("observability says when there are no spans or middleware", () => {
  has(observe({}), "No spans yet", "No middleware or observations");
});

test("each span shows its session and observations", () => {
  has(observe({
    spans: [{ id: "span-1", sessionId: "s1", phase: "preToolCall", status: "ok", startedAt: "2026-07-01T00:00:00Z", attributes: { tool: "shell.run" } }],
    observations: [{ id: "obs-1", spanId: "span-1", sessionId: "s1", severity: "info", message: "middleware allowed the call", payload: {}, createdAt: "2026-07-01T00:00:01Z" }],
  }), "root span", "session s1", "1 observation", "middleware allowed the call");
});

test("middleware shows whether it is enabled", () => {
  has(observe({ middleware: { ...registry, middleware: [{ id: "mw-1", title: "Sandbox guard", source: "builtIn", phase: "preToolCall", effect: "deny", tool: "shell.run", enabled: true, order: 0, description: "Blocks shell commands outside the sandbox." }] } }),
    "Sandbox guard", "enabled");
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

const trigger = { id: "repo-review", provider: "github", workspaceRoot: "/workspace/repo", prompt: "Review the incoming pull request.", mode: "agent", permissionMode: "ask", title: "Repository review", enabled: true, secretConfigured: true, createdAt: "2026-07-17T00:00:00Z", updatedAt: "2026-07-17T00:00:00Z" };
const webhooks = (over = {}) => render(WebhookTriggersRuntimePanel, {
  connected: true, daemonUrl: "http://127.0.0.1:5057", triggers: [], audit: [], loading: false, error: null, pendingId: null,
  draft: { editingId: null, id: "", provider: "github", workspaceRoot: "/workspace/repo", title: "", prompt: "Review this event.", secretEnv: "WEBHOOK_SECRET_NAME", enabled: true },
  onRefresh: noop, onDraft: noop, onEdit: noop, onResetDraft: noop, onSave: noop, onEnabled: noop, onDelete: noop, ...over,
});

test("disconnected webhooks cannot be created and the secret is never stored", () => {
  const html = webhooks({ connected: false });
  has(html, "Connect the daemon", "No webhook triggers", "Create trigger", 'disabled=""');
  assert.match(html, /never stores or returns its secret value/i);
});

test("a webhook trigger shows its endpoint, Ask mode and secret readiness", () => {
  has(webhooks({ triggers: [trigger] }), "Repository review", "Ask mode", "Env secret ready", "http://127.0.0.1:5057/triggers/repo-review/deliver/github");
});

test("webhook deliveries show outcomes and say payloads are redacted", () => {
  has(webhooks({ triggers: [trigger], audit: [{ createdAt: "2026-07-17T12:00:00Z", triggerId: "repo-review", provider: "github", deliveryId: "delivery-1", outcome: "accepted", reason: "session_submitted", sessionId: "trigger-repo-review-abc" }] }),
    "accepted", "session_submitted", "trigger-repo-review-abc", "Payloads and secrets are redacted");
});
