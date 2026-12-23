import { test, mock } from "node:test";
import assert from "node:assert/strict";
import { createElement as h } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { CLAUDE_MODELS } from "@rightkit/agent-ui-core/lib/claudeModels";
import { sanitizeError, isNetworkFailureMessage } from "@rightkit/agent-ui-hooks/components/sanitizeError";
import {
  detectComposerMention,
  goalStatusLabel,
  runLabel,
  skillScopeLabel,
  skillStatusLabel,
  skillToolLabel,
  skillTriggerLabel,
} from "../dist/components/app/composerBarHelpers.js";
import { THINKING_INDICATOR_FORMATTERS } from "../dist/components/chat/ThinkingIndicator.js";
import { debounce, formatResultCount, highlightMatch } from "../dist/components/panels/SearchPanel.js";
import PluginsTab from "../dist/components/settings/tabs/PluginsTab.js";
import ModelsTab from "../dist/components/settings/tabs/ModelsTab.js";
import SettingsPaneContent from "../dist/components/settings/SettingsPaneContent.js";
import BackgroundTasksPanel from "../dist/components/BackgroundTasksPanel.js";
import { ComputerUsePanel } from "../dist/components/ComputerUsePanel.js";

const has = (html, ...texts) => texts.forEach((text) => assert.ok(html.includes(text), text));
const lacks = (html, ...texts) => texts.forEach((text) => assert.ok(!html.includes(text), text));
const render = (component, props) => renderToStaticMarkup(h(component, props));
const noop = () => {};

test("a raw network failure becomes the caller's fallback", () => {
  const { summary, details } = sanitizeError(new TypeError("Load failed"), "Memory store unavailable.");
  assert.equal(summary, "Memory store unavailable.");
  assert.ok(details.includes("Load failed"));
  assert.ok(details.includes("did not reach the engine"));
});

test("every browser's wording of a network failure is recognised", () => {
  for (const message of ["Load failed", "Failed to fetch", "NetworkError when attempting to fetch resource.", "Network request failed"]) {
    assert.equal(isNetworkFailureMessage(message), true, message);
  }
  assert.equal(isNetworkFailureMessage("load failed while parsing plugin manifest"), false);
  assert.equal(isNetworkFailureMessage("workspace tree unavailable"), false);
});

test("a real engine message stays the summary", () => {
  assert.equal(sanitizeError(new Error("memory store rejected the query: invalid tier"), "Memory store unavailable.").summary, "memory store rejected the query: invalid tier");
});

test("an empty error gives the fallback and no details", () => {
  assert.deepEqual(sanitizeError(null, "Memory store unavailable."), { summary: "Memory store unavailable.", details: null });
});

test("a multi-line error is summarised and its stack kept in the details", () => {
  const error = new Error("first line: cannot reach daemon\n    at fetch (engine/src/foo.rs:12:5)\n    at run (engine/src/bar.rs:30:1)");
  const { summary, details } = sanitizeError(error, "Memory store unavailable.");
  assert.ok(summary.length < 180);
  assert.ok(summary.startsWith("first line: cannot reach daemon"));
  assert.ok(details.includes("at fetch"));
});

test("a runaway summary is cut to 180 characters with an ellipsis", () => {
  const { summary } = sanitizeError(new Error("x".repeat(500)), "Memory store unavailable.");
  assert.ok(summary.length <= 180);
  assert.equal(summary.charCodeAt(summary.length - 1), 0x2026);
});

test("a short message with no stack has no details", () => {
  assert.deepEqual(sanitizeError("Network unreachable", "Memory store unavailable."), { summary: "Network unreachable", details: null });
});

const skill = (over = {}) => ({
  slug: "audit", name: "Audit", description: "Audit the workspace", trigger: "", enabled: true, category: "tool", priority: 0,
  tags: [], pathAffinity: [], path: "/skills/audit/SKILL.md", directory: "/skills/audit", kind: "local", valid: true, ...over,
});

test("run targets and goal states have readable labels", () => {
  assert.equal(runLabel("worktree"), "Worktree");
  assert.equal(runLabel("local"), "Local");
  assert.equal(goalStatusLabel("blocked"), "Goal blocked");
  assert.equal(goalStatusLabel(null), "Goal active");
});

test("invalid, quarantined, retired and disabled skills are labelled as such", () => {
  assert.equal(skillStatusLabel(skill({ valid: false })), "Invalid");
  assert.equal(skillStatusLabel(skill({ lifecycle: "quarantined" })), "Quarantined");
  assert.equal(skillStatusLabel(skill({ lifecycle: "retired" })), "Retired");
  assert.equal(skillStatusLabel(skill({ active: false })), "Disabled");
  assert.equal(skillStatusLabel(skill({ enabled: false })), "Disabled");
  assert.equal(skillStatusLabel(skill()), "Active");
});

test("the skills picker states trigger, scope and tool limits", () => {
  assert.equal(skillTriggerLabel(skill({ disableModelInvocation: true })), "User-only");
  assert.equal(skillTriggerLabel(skill({ trigger: "run a repo audit" })), "run a repo audit");
  assert.equal(skillTriggerLabel(skill({ trigger: "  " })), "Model-invoked");
  assert.equal(skillScopeLabel(skill({ kind: "builtin", effects: { executionMode: "read-only" } })), "tool · builtin · mode read-only");
  assert.equal(skillToolLabel(skill({ effects: { allowedTools: ["read_file", "search", "git_diff", "shell"] } })), "Allows read_file, search, git_diff");
  assert.equal(skillToolLabel(skill({ effects: { disallowedTools: ["shell", "apply_patch"] } })), "Blocks shell, apply_patch");
  assert.equal(skillToolLabel(skill()), "No tool constraints");
});

test("quoted paths in a mention are searched without their delimiters", () => {
  const file = detectComposerMention("inspect @file:`src/feature flags.ts");
  assert.deepEqual([file.kind, file.query, file.start, file.end], ["file", "src/feature flags.ts", 8, 35]);
  const symbol = detectComposerMention("find @symbol:renderRow");
  assert.deepEqual([symbol.kind, symbol.query], ["symbol", "renderRow"]);
});

test("Claude's model list has the current default and no deprecated model", () => {
  assert.ok(CLAUDE_MODELS.some((model) => model.id === "claude-opus-5"));
  assert.ok(!CLAUDE_MODELS.some((model) => model.id === "claude-opus-4-1-20250805"));
});

test("token counts use k and M suffixes", () => {
  assert.equal(THINKING_INDICATOR_FORMATTERS.formatTokens(299), "299");
  assert.equal(THINKING_INDICATOR_FORMATTERS.formatTokens(1500), "1.5k");
  assert.equal(THINKING_INDICATOR_FORMATTERS.formatTokens(2_500_000), "2.5M");
});

test("elapsed time uses minutes and seconds", () => {
  assert.equal(THINKING_INDICATOR_FORMATTERS.formatElapsed(5), "5s");
  assert.equal(THINKING_INDICATOR_FORMATTERS.formatElapsed(108), "1m 48s");
});

test("a search match in the middle of a line is split out", () => {
  assert.deepEqual(highlightMatch("hello world foo", 6, 11), { before: "hello ", match: "world", after: " foo" });
});

test("a search match at the start, end or full line is split out", () => {
  assert.deepEqual(highlightMatch("hello world", 0, 5), { before: "", match: "hello", after: " world" });
  assert.deepEqual(highlightMatch("hello world", 6, 11), { before: "hello ", match: "world", after: "" });
  assert.deepEqual(highlightMatch("hello", 0, 5), { before: "", match: "hello", after: "" });
});

test("an empty line has an empty match", () => {
  assert.deepEqual(highlightMatch("", 0, 0), { before: "", match: "", after: "" });
});

test("result counts are singular or plural", () => {
  assert.equal(formatResultCount(42, 7), "42 results in 7 files");
  assert.equal(formatResultCount(1, 1), "1 result in 1 file");
  assert.equal(formatResultCount(0, 0), "0 results in 0 files");
});

test("search is debounced and keeps the latest arguments", () => {
  mock.timers.enable({ apis: ["setTimeout"] });
  try {
    const calls = [];
    const delayed = debounce((...args) => calls.push(args), 100);
    delayed("a", "b");
    assert.equal(calls.length, 0);
    mock.timers.tick(100);
    assert.deepEqual(calls, [["a", "b"]]);
  } finally {
    mock.timers.reset();
  }
});

test("a rapid second call restarts the debounce timer", () => {
  mock.timers.enable({ apis: ["setTimeout"] });
  try {
    let calls = 0;
    const delayed = debounce(() => { calls += 1; }, 100);
    delayed();
    mock.timers.tick(50);
    delayed();
    mock.timers.tick(50);
    assert.equal(calls, 0);
    mock.timers.tick(50);
    assert.equal(calls, 1);
  } finally {
    mock.timers.reset();
  }
});

const plugin = (over = {}) => ({ id: "sample", name: "Sample plugin", version: "1.0.0", description: "", entry: "index.js", providesTools: [], providesCommands: [], enabled: true, ...over });
const pluginsTab = (plugins = [], marketplaceEntries = [], requireSigned = false) => render(PluginsTab, {
  pluginDir: "/plugins", plugins, pendingId: null, installDraft: { sourcePath: "", trustAccepted: false, overwrite: false },
  marketplacePath: "", marketplaceEntries, marketplaceQuery: "",
  marketplaceSyncDraft: { catalogUrl: "", expectedSha256: "", trustAccepted: false, requireSigned, allowFileUrls: false },
  marketplaceInstallDraft: { expectedSha256: "", trustAccepted: false, overwrite: false, allowFileUrls: false },
  marketplaceError: null, onRefresh: noop, onToggle: noop, onInstallDraft: noop, onPickSource: noop, onInstall: noop,
  onMarketplaceQuery: noop, onRefreshMarketplace: noop, onMarketplaceSyncDraft: noop, onSyncMarketplace: noop,
  onMarketplaceInstallDraft: noop, onInstallMarketplace: noop,
});
const entry = (over) => ({ ...plugin(), category: "general", tags: [], downloads: 0, rating: 0, sourceUrl: "", sourcePath: "", checksumSha256: "abc", signedBy: "", ...over });

test("an older catalog version is not counted as an update", () => {
  has(pluginsTab([plugin({ version: "2.0.0" })], [entry({ version: "1.0.0" })]), "1 installed · 1 enabled");
  lacks(pluginsTab([plugin({ version: "2.0.0" })], [entry({ version: "1.0.0" })]), "update available");
});

test("the plugin summary counts installed, enabled, updates and the signing rule", () => {
  const plugins = [plugin({ id: "a" }), plugin({ id: "b", enabled: false }), plugin({ id: "c" })];
  has(pluginsTab(plugins, [entry({ id: "a", version: "2.0.0" })], true), "3 installed · 2 enabled · 1 update available · signing required");
});

test("the plugin tab says when nothing is installed", () => {
  has(pluginsTab(), "No plugins installed");
});

const settings = () => ({
  workspaceRoot: "/workspace", defaultModel: "coder", primaryOrchestratorModelId: "coder", roleModelMode: "single",
  roleModelSplitAvailable: false, models: [], agents: [],
  budget: { perTaskMaxUsd: 1, perGoalMaxUsd: 2, perSessionMaxUsd: 3, perAgentCallMaxUsd: 0.5, globalMonthlyMaxUsd: 100, warningAt: 0.8, maxJuryCallsPerRun: 3, maxEscalationDepth: 2, maxRetriesPerRole: 2, maxWallClockMinutes: 60, maxIterations: 50, maxWorkers: 4 },
  benchmarks: { dailyHealthChecksEnabled: false, promotionMinQualityDelta: 0.05 },
  remote: { telegramTokenConfigured: false, telegramAllowedUsers: [], webEnabled: false },
  routing: { capabilityRouter: false, aggressiveness: "conservative" },
  keepDaemonResident: false,
});
const modelDraft = (over = {}) => ({
  primaryOrchestratorModelId: "coder", modelOverrides: {}, roleModelMode: "single", roleModelSplitAvailable: false,
  budget: settings().budget, benchmarks: settings().benchmarks,
  remote: { telegramToken: "", clearTelegramToken: false, telegramAllowedUsersText: "", webEnabled: false, telegramTokenConfigured: false },
  routing: { capabilityRouter: false, aggressiveness: "conservative" }, keepDaemonResident: false, ...over,
});
const modelsTab = (over = {}) => render(ModelsTab, {
  settings: settings(), settingsDraft: modelDraft(), workspaceRoot: "/workspace", localModelCatalog: null, localModelProbeBaseUrl: "",
  localModelProbeResult: null, localModelChatSmokeResult: null, localProviderSuggestion: null, localModelActionPending: null,
  localModelError: null, onSettingsDraft: noop, onRefreshLocalModels: noop, onLocalModelProbeBaseUrl: noop,
  onProbeLocalModelEndpoint: noop, onSmokeLocalModelEndpoint: noop, onSuggestLocalProvider: noop, onOpenWorkspace: noop, ...over,
});
const lastSelect = (html) => (html.match(/<select[^>]*>/g) ?? []).at(-1);

test("with routing off the capability router is unchecked and aggressiveness is disabled", () => {
  const html = modelsTab();
  has(html, "Capability router", "Routes tasks by capability inside the selected role model policy");
  lacks(html, 'checked=""');
  assert.match(lastSelect(html), /\sdisabled=""/);
});

test("with routing on the router is checked and aggressiveness can be chosen", () => {
  const html = modelsTab({ settingsDraft: modelDraft({ routing: { capabilityRouter: true, aggressiveness: "aggressive" } }) });
  has(html, 'checked=""', "Aggressive");
  assert.doesNotMatch(lastSelect(html), /\sdisabled=""/);
});

const conductor = { id: "conductor", displayName: "MiniMax M3", provider: "minimax", modelSlug: "minimax/minimax-m3", contextWindow: 204800, supportsVision: false, supportsTools: true, enabled: true };
const roles = () => ({ ...settings(), models: [conductor], agents: [{ id: "coder", name: "Coder", role: "implementation", modelId: "conductor", enabled: true }] });

test("without role splitting every role uses the conductor model", () => {
  const html = modelsTab({ settings: roles() });
  has(html, "Every role uses the conductor model", "Pro");
  lacks(html, "Override the model any specialist role uses");
  assert.equal((html.match(/<select[^>]*>/g) ?? []).length, 1);
});

test("per-role models show when splitting is available and selected", () => {
  const html = modelsTab({
    settings: { ...roles(), roleModelMode: "split", roleModelSplitAvailable: true },
    settingsDraft: modelDraft({ roleModelMode: "split", roleModelSplitAvailable: true }),
  });
  has(html, "Per-role models", "Coder", "<select");
});

for (const [activeTab, heading] of [["runtime", "Runtime"], ["terminal", "Terminal"], ["tasks", "Tasks"]]) {
  test(`the ${activeTab} settings pane explains that it is unavailable without data`, () => {
    has(render(SettingsPaneContent, { activeTab, settingsDraft: null, selectedSession: null, config: null }), heading, "is unavailable for this session");
  });
}

const agents = [
  { subSessionId: "running-1", role: "security", taskTitle: "Audit trust boundaries", status: "running", startedAt: 1, tokensIn: 12000, tokensOut: 500, toolUses: 7, elapsedMs: 44000 },
  { subSessionId: "done-1", role: "qa", taskTitle: "Verify installed UI", status: "completed", startedAt: 1, success: true },
];
const tasks = (list) => render(BackgroundTasksPanel, { agents: list, onClose: noop, onStop: noop, onOpenAgentSession: noop });

test("the agents panel lists running agents with a stop control and a Recent section", () => {
  const html = tasks(agents);
  has(html, 'aria-label="Agents"', "Running", "Audit trust boundaries", 'aria-label="Stop Audit trust boundaries"', "Recent");
  lacks(html, "Run stages", "Parallel work", "Synthesis", "Cost");
});

test("an empty agents panel says that nothing is running", () => {
  has(tasks([]), "No agents running.", "Agents appear here when work is delegated.");
});

const status = {
  platform: "darwin", platformSupported: true, installed: true, version: "computer-use 0.5.1", ready: false, canGrant: true,
  checks: [{ label: "Driver", status: "error", message: "Screen Recording is missing" }],
  accessibility: true, screenRecording: false, source: { attribution: "computer-use driver" }, error: null,
};

test("computer use shows each permission and the failing check", () => {
  has(render(ComputerUsePanel, { status, loading: false }),
    "Computer Use readiness", "Accessibility", "Granted", "Not granted", "Screen Recording is missing", "Grant permissions");
});

test("a missing or unsupported computer use host is not shown as ready", () => {
  has(render(ComputerUsePanel, { status: { ...status, installed: false }, loading: false }), "Install the computer-use backend");
  has(render(ComputerUsePanel, { status: { ...status, platformSupported: false }, loading: false }), "not supported on this platform");
});
