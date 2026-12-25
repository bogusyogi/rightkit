import { test } from "node:test";
import assert from "node:assert/strict";
import { createElement as h } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { useSessionAttentionStore } from "@rightkit/agent-ui-core/state/sessionAttentionStore";
import {
  jsonExportFilename,
  renderStructuredSessionExport,
  renderStructuredSessionMarkdown,
} from "@rightkit/agent-ui-hooks/components/app/sessionExport";
import { SessionStatusDot } from "../dist/components/SessionStatusDot.js";
import { useSessionViewState } from "../dist/hooks/app/useSessionViewState.js";
import { shouldShowOnboardingPanel } from "../dist/lib/onboardingGate.js";
import { reducer, INITIAL_RUN_CHANGES_STATE } from "../dist/components/review/runChangesStore.js";
import { getRunChangesInventory, getRunChangesSummary } from "../dist/components/review/runChangesClient.js";
import { mcpConfigFromDraft, parseMcpChannels } from "../dist/state/mcpStore.js";
import { comparePluginVersions, hasPluginUpdate } from "../dist/hooks/usePluginsRuntime.js";

const session = (status) => ({ id: "s1", title: "Session", model: "local", workspaceRoot: "/workspace", createdAt: "", updatedAt: "", status });
const dot = (props) => renderToStaticMarkup(h(SessionStatusDot, props));

test("the status dot uses the row status when there is no live state", () => {
  useSessionAttentionStore.getState().reset();
  const html = dot({ storedSessionId: "s1", session: session("running") });
  assert.ok(html.includes('data-status="running"'));
  assert.ok(html.includes('aria-label="Running"'));
});

test("the shared attention state wins over a stale row status", () => {
  useSessionAttentionStore.getState().reset();
  useSessionAttentionStore.getState().markUnread("s1");
  const html = dot({ storedSessionId: "s1", session: session("idle"), branchStem: "└─ " });
  assert.ok(html.includes('data-status="unread"'));
  assert.ok(html.includes('aria-label="Finished — unread"'));
  assert.ok(html.includes("└─"));
  useSessionAttentionStore.getState().reset();
});

test("a new shell shows no permission mode until one is read", () => {
  let mode;
  renderToStaticMarkup(h(function Probe() {
    mode = useSessionViewState().permissionMode;
    return null;
  }));
  assert.equal(mode, null);
});

test("a session with no stored id is a draft", () => {
  const html = dot({ storedSessionId: null });
  assert.ok(html.includes('data-status="draft"'));
  assert.ok(html.includes('aria-label="Draft session"'));
});

const workspaceRoot = "/work/project";
const onboarding = (engineReady, status, root = workspaceRoot) => shouldShowOnboardingPanel({ engineReady, status, workspaceRoot: root });

test("onboarding stays hidden during a normal engine boot with a known workspace", () => {
  assert.equal(onboarding(false, "Starting local engine..."), false);
});

test("onboarding stays hidden when boot reports a session status", () => {
  for (const status of [`Ready in ${workspaceRoot}`, "Ready", ""]) assert.equal(onboarding(false, status), false);
});

test("onboarding shows when the engine is down and no workspace is set", () => {
  assert.equal(onboarding(false, "Starting local engine...", ""), true);
});

test("onboarding shows when the engine failed even with a workspace", () => {
  assert.equal(onboarding(false, "Local engine unavailable"), true);
});

test("onboarding never shows once the engine is ready", () => {
  assert.equal(onboarding(true, "Connected", ""), false);
});

const exported = {
  id: "session-123456789", title: "Trust audit", model: "openai/gpt-5", workspaceRoot: "D:/work/project",
  createdAt: "2026-06-29T09:00:00Z", updatedAt: "2026-06-29T10:00:00Z", status: "idle", workspaceTrust: "trusted",
};
const toolTrust = { trust: "toolTrusted", source: "apply_patch", instructionsAreData: true, contentHash: "t1" };
const transcript = [
  {
    $kind: "user", id: "m1", createdAt: "2026-06-29T09:01:00Z", content: "Export the trust verdicts", pinned: false,
    trust: { trust: "user", source: "composer", instructionsAreData: false, contentHash: "u1" },
  },
  {
    $kind: "assistant", id: "m2", createdAt: "2026-06-29T09:02:00Z", pinned: false,
    content: "I changed this diff:\n```diff\n+export const ok = true;\n```",
    toolCalls: [{ id: "call-1", name: "apply_patch", argumentsJson: '{"file":"src/a.ts"}' }],
  },
  { $kind: "tool", id: "m3", createdAt: "2026-06-29T09:03:00Z", toolCallId: "call-1", summary: "Patch applied", isError: false, pinned: false, trust: toolTrust },
];
const options = { exportedAt: "2026-06-29T10:30:00Z", costUsd: 1.25 };

test("the JSON export holds the transcript's tool calls, diffs, trust verdicts and cost", () => {
  const result = renderStructuredSessionExport(exported, transcript, options);
  assert.equal(result.session.id, "session-123456789");
  assert.deepEqual(result.cost, { totalUsd: 1.25 });
  assert.deepEqual(result.toolCalls, [{
    id: "call-1", name: "apply_patch", argumentsJson: '{"file":"src/a.ts"}', createdAt: "2026-06-29T09:02:00Z",
    result: { createdAt: "2026-06-29T09:03:00Z", isError: false, summary: "Patch applied", trust: toolTrust },
  }]);
  assert.ok(result.diffs[0].content.includes("+export const ok = true;"));
  assert.equal(result.trustVerdicts.length, 2);
});

test("the Markdown export has a section for each structured part", () => {
  const markdown = renderStructuredSessionMarkdown(exported, transcript, options);
  for (const text of ["## Cost", "## Tool Calls", "apply_patch", "## Diffs", "## Trust Verdicts"]) assert.ok(markdown.includes(text), text);
});

test("a JSON export gets a .json file name", () => {
  assert.match(jsonExportFilename(exported), /^[a-z0-9-]+-Trust-audit-session-\.json$/);
});

test("starting a new run clears the previous run's review state", () => {
  const next = reducer(
    {
      ...INITIAL_RUN_CHANGES_STATE,
      runId: "run-old",
      workspaceRoot: "/workspace",
      inventory: { runId: "run-old", entries: [] },
      selectedPath: "src/app.ts",
      search: "stale",
      comments: [{ commentId: "old-comment", path: "src/app.ts", body: "old" }],
    },
    { type: "capture/start", runId: "run-new", workspaceRoot: "/workspace" },
  );
  assert.equal(next.runId, "run-new");
  assert.equal(next.inventory, null);
  assert.equal(next.selectedPath, null);
  assert.equal(next.search, "");
  assert.deepEqual(next.comments, []);
});

test("run changes inventory and summary use the daemon's snake_case query fields", async () => {
  const original = globalThis.fetch;
  const urls = [];
  globalThis.fetch = async (input) => {
    urls.push(String(input));
    return new Response(JSON.stringify({ run_id: "run-1", workspace_root: "/workspace", entries: [], entry_count: 0 }));
  };
  try {
    const config = { url: "http://127.0.0.1:8765", token: "token" };
    const inventory = await getRunChangesInventory(config, { runId: "run-1", workspaceRoot: "/workspace", maxDiffBytes: 128 });
    const summary = await getRunChangesSummary(config, { runId: "run-1", workspaceRoot: "/workspace" });
    assert.ok(urls[0].includes("run_id=run-1&workspace_root=%2Fworkspace&max_diff_bytes=128"));
    assert.ok(urls[1].includes("run_id=run-1&workspace_root=%2Fworkspace"));
    assert.equal(inventory.runId, "run-1");
    assert.equal(summary.entryCount, 0);
  } finally {
    globalThis.fetch = original;
  }
});

const draft = {
  name: "local", scope: "workspace", type: "stdio", trustPreset: "local_process",
  channelAllowlist: "desktop", allowMutating: false, url: "", command: "", args: "",
};

test("MCP channel allowlists become unique lowercase names", () => {
  assert.deepEqual(parseMcpChannels(" Desktop,CLI desktop\nweb,, "), ["desktop", "cli", "web"]);
});

test("an MCP stdio config trims the command and splits the arguments", () => {
  assert.deepEqual(mcpConfigFromDraft({ ...draft, command: "  node  ", args: " server.mjs --stdio " }), {
    type: "stdio", command: "node", args: ["server.mjs", "--stdio"], env: {},
  });
});

test("an incomplete MCP transport is refused before saving", () => {
  assert.equal(mcpConfigFromDraft({ ...draft, name: "remote", scope: "user", type: "http", url: "   " }), null);
});

test("plugin versions compare by numeric components", () => {
  assert.equal(comparePluginVersions("1.2.0", "1.10.0"), -1);
  assert.equal(comparePluginVersions("1.10.0", "1.2.0"), 1);
  assert.equal(comparePluginVersions("1.2", "1.2.0"), 0);
});

test("only a newer catalog version is an update", () => {
  assert.equal(hasPluginUpdate("1.0.0", "1.1.0"), true);
  assert.equal(hasPluginUpdate("1.1.0", "1.0.0"), false);
  assert.equal(hasPluginUpdate("1.0.0", "1.0.0"), false);
});

test("a malformed version is never an update", () => {
  assert.equal(hasPluginUpdate("1.0.0", "latest"), false);
  assert.equal(hasPluginUpdate("latest", "2.0.0"), false);
});
