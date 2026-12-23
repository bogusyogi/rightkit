import { test } from "node:test";
import assert from "node:assert/strict";
import { createElement as h } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { groupTranscriptMessages } from "@rightkit/agent-ui-core/lib/transcriptGroups";
import TranscriptGroupView, { TranscriptBubble } from "../dist/components/workbench/TranscriptBubble.js";
import TranscriptStream, { ApprovalCard, DiffCard, RoutingChip, ToolCallCard, TranscriptEmptyState } from "../dist/components/workbench/TranscriptStream.js";
import MarkdownText from "../dist/components/workbench/MarkdownText.js";
import { buildInlineReferenceResolver, setInlineReferenceResolver } from "../dist/components/workbench/references/referenceRegistry.js";

const render = (component, props) => renderToStaticMarkup(h(component, props));
const has = (html, ...texts) => texts.forEach((text) => assert.ok(html.includes(text), text));
const lacks = (html, ...texts) => texts.forEach((text) => assert.ok(!html.includes(text), text));
const markdown = (text) => render(MarkdownText, { text });

test("markdown tables render as tables", () => {
  const html = markdown(["Before", "", "| File | Status |", "| --- | :---: |", "| `App.tsx` | **ready** |", "", "After"].join("\n"));
  has(html, "<table", "<thead", "<tbody", "<th", "<td", "<code", "<strong", "App.tsx", "ready");
  lacks(html, "| File | Status |");
});

test("escaped pipes stay inside a table cell", () => {
  const html = markdown(["| Pattern | Meaning |", "| --- | --- |", String.raw`| foo\|bar | literal pipe |`].join("\n"));
  has(html, "<table", "foo|bar", "literal pipe");
});

test("bold text holding inline code leaks no asterisks", () => {
  const html = markdown("Point 2. **`plannerStatus` reconciles to live receipts, not to help text** — already fixed.");
  has(html, "<strong", "<code", "plannerStatus");
  lacks(html, "**");
});

test("URLs render as external links", () => {
  has(markdown("See [release notes](https://docs.anthropic.com/en/release-notes/api) and https://example.com/page"),
    "<a ", 'href="https://docs.anthropic.com/en/release-notes/api"', 'href="https://example.com/page"', 'rel="noopener noreferrer"');
});

test("a mailto: link is linked only when written as a link", () => {
  const html = markdown("Reach [support](mailto:support@example.com) or copy support@example.com");
  has(html, 'href="mailto:support@example.com"', "support");
  lacks(html, 'href="mailto:support@example.com">support@example.com<');
});

test("a javascript: link never gets an href", () => {
  const html = markdown("[bad](javascript:alert(1)) and [ok](mailto:bob@example.com)");
  lacks(html, 'href="javascript:');
  has(html, 'href="mailto:bob@example.com"');
});

test("headings are semantic and fenced code is escaped", () => {
  const html = markdown('# Title\n\n```ts\nconst value = "<safe>";\n```');
  has(html, "<h1", "<code", "&lt;safe&gt;");
  lacks(html, "<script");
});

test("an unterminated fence stays a code block", () => {
  const html = markdown("```\n**not emphasis**");
  has(html, "<pre", "**not emphasis**");
  lacks(html, "<strong");
});

test("task items and a later ordered-list start are kept", () => {
  has(markdown("3. first\n4. second\n\n- [x] shipped\n- [ ] pending"), 'start="3"', 'aria-label="Completed task"', 'aria-label="Incomplete task"');
});

const provenance = { source: "workspace_resolver", createdAt: "2026-07-20T00:00:00Z", trust: "workspaceTrusted" };
const fileRef = { id: "ref-file-1", kind: "workspace_file", destination: "/tmp/notes.md", filename: "notes.md", mime: "text/markdown", provenance, actions: ["open", "preview"] };
const skillRef = { id: "skill:blueprint", kind: "skill", destination: "@blueprint", filename: "Blueprint", provenance, actions: [] };
const resolved = (references, text) => {
  setInlineReferenceResolver(buildInlineReferenceResolver(references));
  try {
    return markdown(text);
  } finally {
    setInlineReferenceResolver(null);
  }
};

test("an unknown path is not turned into a reference", () => {
  const html = resolved([], "see /tmp/unknown.txt");
  has(html, "/tmp/unknown.txt");
  lacks(html, 'data-reference-id="');
});

test("a known path becomes its reference", () => {
  has(resolved([fileRef], "see /tmp/notes.md please"), 'data-reference-id="ref-file-1"', 'data-reference-kind="workspace_file"');
});

test("a reference is also found by filename", () => {
  has(resolved([fileRef], "read notes.md here"), 'data-reference-id="ref-file-1"');
});

test("a GitHub repository root becomes a repository chip", () => {
  has(markdown("see https://github.com/stablyai/orca"), 'data-rich-link="repository"', "stablyai/orca", 'href="https://github.com/stablyai/orca"');
});

test("other GitHub URLs and look-alike hosts stay external links", () => {
  for (const url of [
    "https://github.com/stablyai",
    "https://github.com/stablyai/orca/issues/1",
    "https://github.com/stablyai/orca/tree/main",
    "https://github.com.evil.test/stablyai/orca",
  ]) {
    const html = markdown(url);
    has(html, 'data-rich-link="external"');
    lacks(html, 'data-rich-link="repository"');
  }
});

test("only registered skill mentions become skill objects", () => {
  has(resolved([skillRef], "use @blueprint"), 'data-reference-kind="skill"', 'data-rich-link="skill"');
  const unknown = resolved([skillRef], "ask @nobody");
  has(unknown, "@nobody");
  lacks(unknown, 'data-rich-link="skill"');
});

test("inline code is never turned into a repository or skill object", () => {
  const html = resolved([skillRef], "`https://github.com/stablyai/orca` and `@blueprint`");
  has(html, "<code");
  lacks(html, 'data-rich-link="repository"', 'data-rich-link="skill"');
});

test("nested emphasis and strikethrough leave no markers", () => {
  const html = markdown("**ready `now`** and ~~old _copy_~~");
  has(html, "<strong", "<del", "<em");
  lacks(html, "~~");
});

const at = "2026-07-01T00:00:00Z";
const bubble = (message, over = {}) => render(TranscriptBubble, { message, ...over });
const user = (over = {}) => ({ $kind: "user", id: "u1", createdAt: at, content: "Hello", pinned: false, ...over });
const tool = (summary) => ({ $kind: "tool", id: "t1", createdAt: at, toolCallId: "tc1", summary, isError: false, pinned: false });

test("an image-block tool result renders as an image", () => {
  const html = bubble(tool("[image-block]\npath: test.png\nsize: 100 bytes\nmime: image/png\ndimensions: 1x1\ndata_url: data:image/png;base64,iVBORw0KGgo="));
  has(html, "<img", 'src="data:image/png;base64,iVBORw0KGgo="', 'alt="test.png"');
  lacks(html, "[image-block]");
});

test("another tool result renders as text", () => {
  const html = bubble(tool("File read successfully: 42 lines"));
  has(html, "File read successfully");
  lacks(html, "<img");
});

test("the user's own message carries no User trust label", () => {
  lacks(bubble(user({ trust: { trust: "user", source: "desktop", instructionsAreData: false, contentHash: "hash" } })), ">User<");
});

test("a message can be copied", () => {
  has(bubble({ $kind: "assistant", id: "a1", createdAt: at, content: "Copy me.", toolCalls: [], pinned: false }), 'aria-label="Copy message"');
});

test("the transcript density is applied to a bubble", () => {
  for (const density of ["summary", "normal", "verbose"]) has(bubble(user(), { density }), `data-density="${density}"`);
});

test("compact and comfortable are aliases of summary and verbose", () => {
  has(bubble(user(), { density: "compact" }), 'data-density="summary"');
  has(bubble(user(), { density: "comfortable" }), 'data-density="verbose"');
});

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
  has(render(TranscriptGroupView, { group: summary[0], density: "summary" }), 'data-density="summary"');
});

const attachment = (over) => ({ id: "ref-1", kind: "image", destination: "shot.png", mime: "image/png", filename: "shot.png", sizeBytes: 2048, provenance: { source: "composer.attachment", createdAt: at, trust: "user" }, actions: ["remove"], ...over });

test("a user message with attachments lists them", () => {
  const html = bubble(user({ attachments: [attachment(), attachment({ id: "ref-2", kind: "generated_document", destination: "/tmp/notes.md", filename: "notes.md", mime: "text/markdown" })] }));
  has(html, 'data-reference-strip-mode="transcript"', 'data-reference-id="ref-1"', 'data-reference-id="ref-2"', "shot.png", "notes.md");
});

test("a locally staged image attachment shows its preview", () => {
  const html = bubble(user({ attachments: [attachment({ id: "ref-preview", destination: "attachment://ref-preview/shot.png", previewUrl: "data:image/png;base64,AAAA", actions: ["remove", "preview"] })] }));
  has(html, 'data-reference-id="ref-preview"', 'src="data:image/png;base64,AAAA"', "shot.png");
});

test("a user message without attachments has no attachment list", () => {
  lacks(bubble(user()), "data-reference-strip");
});

test("an empty attachment list renders nothing", () => {
  lacks(bubble(user({ attachments: [] })), "data-reference-strip");
});

test("a tool card shows the tool name and its arguments", () => {
  has(render(ToolCallCard, { toolName: "run_shell", args: JSON.stringify({ command: "ls -la", cwd: "/tmp" }), summary: "hello world\nExit: 0" }),
    "run_shell", "command=ls -la", "cwd=/tmp");
});

test("long tool output is truncated and marked", () => {
  const html = render(ToolCallCard, { toolName: "x", summary: "x".repeat(2500) });
  has(html, "truncated");
  assert.ok(html.length < 8000);
});

test("a tool card shows the exit code", () => {
  has(render(ToolCallCard, { toolName: "x", summary: "... exit code: 0" }), "Exit: 0");
});

test("a tool card with no output says so", () => {
  has(render(ToolCallCard, { toolName: "noop", summary: "" }), "(no output)");
});

test("an approval card names the tool and risk and offers Approve and Reject", () => {
  has(render(ApprovalCard, { toolName: "apply_patch", riskLabel: "file-write", proposedChange: "diff --git a/foo b/foo\n@@\n-old\n+new", config: null, sessionId: null, toolCallId: "t1" }),
    "Permission needed", "apply_patch", "file-write", "Approve", "Reject");
});

test("a diff card shows the file, its counts and the change", () => {
  has(render(DiffCard, { filePath: "src/foo.ts", additions: 3, deletions: 1, diff: "diff --git a/src/foo.ts b/src/foo.ts\n@@ -1,1 +1,1 @@\n-old\n+new" }),
    "src/foo.ts", "+3", "-1", "old", "new");
});

test("a routing chip shows model, cost and tier", () => {
  has(render(RoutingChip, { modelId: "claude-sonnet-4", cost: 0.0034, tier: "tier-low" }), "claude-sonnet-4", "$0.0034", "tier-low");
});

test("a routing chip omits cost and reason when not given", () => {
  const html = render(RoutingChip, { modelId: "haiku" });
  has(html, "haiku");
  lacks(html, "est.", "reason:");
});

const hint = ["No messages yet", "describe a task to start"];
const base = { sessionId: "s", seq: 1, createdAt: "t" };
const stream = (events, over = {}) => render(TranscriptStream, { events, ...over });
const route = { ...base, $kind: "providerRouteUpdated", state: "fallback", provider: "anthropic", model: "claude-sonnet-4", failureKind: "rate-limit", detail: "429" };

test("the empty transcript says how to start", () => {
  has(render(TranscriptEmptyState, {}), ...hint);
});

test("a stream with no events shows the empty hint", () => {
  has(stream([]), "No messages yet");
});

test("a provider route change is shown", () => {
  has(stream([route]), "anthropic/claude-sonnet-4", "fallback");
});

test("a run failure shows in the transcript with what to do", () => {
  has(stream([{ ...base, $kind: "runFailed", error: "MiniMax request failed (401)", kind: "provider_auth", hint: "Add or replace the MiniMax API key in Settings → Providers." }]),
    "MiniMax request failed (401)", "Settings", "Providers");
});

test("a dispatch decision shows its strategy and rationale", () => {
  has(stream([{ ...base, $kind: "dispatchDecided", strategy: "multi-agent", rationale: "task is multi-domain" }]), "multi-agent", "task is multi-domain");
});

test("a usage update shows its cost", () => {
  has(stream([{ ...base, $kind: "usageUpdated", promptTokens: 100, completionTokens: 50, costUsd: 0.0042, contextTokens: 1024, contextPercent: 12 }]), "usage", "$0.0042");
});

test("a model route decision shows role, model, estimate and reason", () => {
  has(stream([{
    ...base, $kind: "modelRouteDecision", agentRole: "coder", modelId: "deepseek/deepseek-v4-flash", tier: "cheap",
    reason: "routed coder -> deepseek/deepseek-v4-flash (tier=Cheap, confidence=0.82)", signalsDigest: "sig-abc123",
    priceSnapshot: { promptPerM: 0.435, completionPerM: 0.87, source: "bundled", fetchedAt: "2026-07-04T00:00:00Z", hash: "hash-abc123" },
    estCostUsd: 0.0021, schemaVersion: 1,
  }]), "coder", "deepseek/deepseek-v4-flash", "est. $0.0021", "routed coder");
});

test("tool and approval cards keep their order", () => {
  const html = stream([
    { ...base, $kind: "toolCallStarted", call: { id: "c1", name: "read_file", argumentsJson: '{"path":"/etc/hosts"}' } },
    { ...base, seq: 2, $kind: "toolApprovalRequested", call: { id: "c2", name: "apply_patch", argumentsJson: "{}" }, riskLabel: "file-write", proposedChange: "diff --git a/x b/x\n@@\n-old\n+new", middlewareDecisions: [] },
  ], { config: null, sessionId: null });
  assert.ok(html.indexOf("read_file") > -1);
  assert.ok(html.indexOf("apply_patch") > html.indexOf("read_file"));
});

test("no durability banner when the last error is null", () => {
  lacks(stream([], { lastError: null }), "durability-error-banner");
});

test("no durability banner by default", () => {
  lacks(stream([]), "durability-error-banner");
});

test("a degraded event stream shows its error", () => {
  has(stream([], { lastError: "Event stream reconnecting... (disk full)" }), "durability-error-banner", "Event stream degraded", "disk full");
});

test("the durability banner is above the empty hint", () => {
  const html = stream([], { lastError: "load failed" });
  assert.ok(html.indexOf("durability-error-banner") > -1);
  assert.ok(html.indexOf("No messages yet") > html.indexOf("durability-error-banner"));
});

test("the durability banner shows over a non-empty transcript", () => {
  has(stream([{ ...base, $kind: "runFailed", error: "x", kind: "other", hint: "" }], { lastError: "durability: gap" }), "durability-error-banner", "durability: gap", ">x<");
});

test("the stream applies its density and the compact and comfortable aliases", () => {
  for (const [given, expected] of [["summary", "summary"], ["normal", "normal"], ["verbose", "verbose"], ["compact", "summary"], ["comfortable", "verbose"]]) {
    has(stream([route], { density: given }), `data-density="${expected}"`);
  }
});

test("the stream passes its density to the cards", () => {
  has(stream([{ ...base, $kind: "toolCallStarted", call: { id: "c2", name: "edit_file", argumentsJson: '{"filePath":"a.ts"}' } }], { density: "summary" }), 'data-density="summary"');
});
