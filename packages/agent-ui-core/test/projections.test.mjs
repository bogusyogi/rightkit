import { test, beforeEach, after } from "node:test";
import assert from "node:assert/strict";
import {
  ANALYTICS_QUEUE_CAPACITY,
  analyticsStorageKey,
  createAnalyticsProjection,
  projectAnalyticsEvent,
  readAnalyticsConsent,
  writeAnalyticsConsent,
} from "@rightkit/agent-ui-core/lib/analytics/analyticsProjection";
import { compareCliVersions, projectCliUpdate, projectCliUpdates } from "@rightkit/agent-ui-core/lib/cliUpdate/updateProjection";
import { managedToolErrorMessage, managedToolStatusLabel, projectManagedToolHealth } from "@rightkit/agent-ui-core/lib/tools/managedToolHealth";
import { buildUsageWeekGrid, formatCost, formatTokenCount, getDailyValue, getMaxDailyValue, sortUsageRuns } from "@rightkit/agent-ui-core/lib/usage/usageProjection";
import { projectLastTurnUsage, projectTurnUsage, usageUpdatedEvents } from "@rightkit/agent-ui-core/lib/usage/turnUsageProjection";
import { checkKeyFormat, HOSTED_PROVIDER_PRESETS, SETTINGS_PROVIDER_PRESETS } from "@rightkit/agent-ui-core/lib/providerPresets";
import {
  CONDUCTOR_RUNTIME_MODELS,
  conductorRuntimeModelLabel,
  conductorRuntimeModelsFromCatalog,
  enabledConductorRuntimeModelLabel,
  resolveConductorRuntimeModelId,
} from "@rightkit/agent-ui-core/lib/conductorModels";
import { projectActivePluginContributions, projectPluginContributions, projectPluginPermissions } from "@rightkit/agent-ui-core/lib/pluginContributionProjection";
import { isPluginPermission, PLUGIN_PERMISSIONS } from "@rightkit/agent-ui-core/lib/pluginContributionTypes";

const values = new Map();
const storage = {
  getItem: (key) => values.get(key) ?? null,
  setItem: (key, value) => values.set(key, String(value)),
  removeItem: (key) => values.delete(key),
};
globalThis.localStorage = storage;
beforeEach(() => values.clear());
after(() => {
  delete globalThis.localStorage;
});

const context = { version: "0.1.79", platform: "windows", arch: "x64", build: "debug" };
const added = () => projectAnalyticsEvent({ name: "project.added", data: {} }, context);
const settle = () => new Promise((resolve) => setImmediate(resolve));

test("analytics sharing is off until the user turns it on, and the choice persists", () => {
  assert.equal(readAnalyticsConsent(storage), false);
  writeAnalyticsConsent(true, storage);
  assert.equal(storage.getItem(analyticsStorageKey()), "1");
  assert.equal(readAnalyticsConsent(storage), true);
});

test("an analytics event carries only the coarse client metadata", () => {
  const projected = projectAnalyticsEvent(
    { name: "project.added", data: {} },
    { ...context, projectPath: "/work/secret", userId: "u-1" },
  );
  assert.equal(projected.name, "project.added");
  assert.deepEqual(projected.data, { clientType: "desktop", ...context });
});

test("withdrawing analytics consent drops the events still queued", async () => {
  const sent = [];
  let release;
  const gate = new Promise((resolve) => (release = resolve));
  const projection = createAnalyticsProjection({ track: (event) => (sent.push(event.data.version), gate) }, true);
  projection.track(added());
  projection.track(projectAnalyticsEvent({ name: "project.added", data: {} }, { ...context, version: "queued" }));
  projection.setEnabled(false);
  projection.setEnabled(true);
  release();
  await settle();
  assert.deepEqual(sent, ["0.1.79"]);
});

test("nothing is accepted while analytics is off", async () => {
  const sent = [];
  const projection = createAnalyticsProjection({ track: (event) => void sent.push(event) }, false);
  projection.track(added());
  projection.setEnabled(true);
  await settle();
  assert.deepEqual(sent, []);
});

test("the analytics queue is bounded", async () => {
  let calls = 0;
  const projection = createAnalyticsProjection({ track: async () => void (calls += 1) }, true);
  for (let index = 0; index < ANALYTICS_QUEUE_CAPACITY + 4; index += 1) projection.track(added());
  await new Promise((resolve) => setTimeout(resolve, 20));
  assert.equal(calls, ANALYTICS_QUEUE_CAPACITY);
});

test("a failed analytics send does not stop the next one", async () => {
  let calls = 0;
  const projection = createAnalyticsProjection(
    {
      track: async () => {
        calls += 1;
        if (calls === 1) throw new Error("offline");
      },
    },
    true,
  );
  projection.track(added());
  projection.track(added());
  await settle();
  assert.equal(calls, 2);
});

const cli = { providerId: "codex", displayName: "Codex CLI", installed: true, binaryVersion: "v1.2.3" };

test("CLI versions compare by numbers and ambiguous ones do not compare", () => {
  assert.equal(compareCliVersions("1.10.0", "1.9.0"), 1);
  assert.equal(compareCliVersions("1.2", "1.2.0"), 0);
  assert.equal(compareCliVersions("nightly", "1.2.0"), null);
});

test("no latest CLI version is invented when the daemon reports inventory only", () => {
  const update = projectCliUpdate(cli);
  assert.equal(update.state, "unavailable");
  assert.equal(update.installedVersion, "v1.2.3");
  assert.equal(update.latestVersion, null);
  assert.equal(update.canInstall, false);
});

test("current, newer and missing CLI binaries are told apart", () => {
  assert.equal(projectCliUpdate(cli, "1.2.3").state, "current");
  assert.equal(projectCliUpdate(cli, "1.3.0").state, "update-available");
  assert.equal(projectCliUpdate({ ...cli, installed: false }, "1.3.0").state, "not-installed");
  assert.equal(projectCliUpdates([cli], { codex: "1.3.0" })[0].latestVersion, "1.3.0");
});

test("an installed managed tool keeps its probed version and executable", () => {
  const health = projectManagedToolHealth(
    "claude-code",
    { installed: true, version: "1.2.3", output: "tool 1.2.3", executable: "/bin/claude" },
    "2026-08-29T00:00:00.000Z",
  );
  assert.deepEqual(health, {
    toolId: "claude-code",
    installed: true,
    version: "1.2.3",
    output: "tool 1.2.3",
    executable: "/bin/claude",
    checkedAt: "2026-08-29T00:00:00.000Z",
  });
  assert.equal(managedToolStatusLabel(health), "Installed");
});

test("a missing managed tool keeps the probe output and invents no version", () => {
  const health = projectManagedToolHealth("claude-code", { installed: false, output: "No such file or directory" });
  assert.equal(health.version, null);
  assert.equal(health.output, "No such file or directory");
  assert.equal(managedToolStatusLabel(health), "Not installed");
});

test("an unknown managed tool error still has a readable message", () => {
  assert.equal(managedToolErrorMessage(new Error("probe failed")), "probe failed");
  assert.equal(managedToolErrorMessage(null), "Could not check the managed tool");
});

test("token and cost figures are compact", () => {
  assert.equal(formatTokenCount(1_250), "1.3k");
  assert.equal(formatTokenCount(2_000_000), "2.0m");
  assert.equal(formatCost(0.1234), "$0.1234");
  assert.equal(formatCost(1.2), "$1.20");
});

const day = (date, inputTokens, outputTokens = 0) => ({ date, costUsd: 1, costComplete: true, runs: 1, inputTokens, outputTokens });

test("chart values sum tokens, hide incomplete cost and take the largest day", () => {
  const days = [day("2026-08-01", 100, 20), day("2026-08-02", 500, 50)];
  assert.equal(getDailyValue(days[0], "tokens"), 120);
  assert.equal(getDailyValue({ ...days[0], costComplete: false }, "cost"), 0);
  assert.equal(getMaxDailyValue([days[1], days[0]], "tokens"), 550);
});

const run = (runId, startedAt, tokens) => ({ runId, startedAt, totalCostUsd: 0, inputTokens: tokens, outputTokens: 0, numTurns: 1 });

test("usage runs sort by the chosen column and direction", () => {
  const runs = [run("early-big", "2026-08-01T00:00:00Z", 300), run("late-small", "2026-08-02T00:00:00Z", 100)];
  assert.deepEqual(sortUsageRuns(runs, "date", false).map((item) => item.runId), ["late-small", "early-big"]);
  assert.deepEqual(sortUsageRuns(runs, "tokens", true).map((item) => item.runId), ["late-small", "early-big"]);
});

test("the usage heatmap is seven UTC rows that end on today in the last column", () => {
  const grid = buildUsageWeekGrid([day("2026-08-24", 100)], "tokens", 2, new Date("2026-08-25T12:00:00Z"));
  assert.equal(grid.weeks, 2);
  assert.equal(grid.cells.length, 7);
  assert.equal(grid.cells[0][1].date, "2026-08-24");
  assert.equal(grid.cells[1][1].date, "2026-08-25");
  assert.equal(grid.cells[2][1], null);
});

const usage = (seq, extra = {}) => ({
  $kind: "usageUpdated",
  sessionId: "session-1",
  seq,
  createdAt: "2026-08-29T00:00:00Z",
  promptTokens: 100,
  completionTokens: 20,
  costUsd: 0.01,
  contextTokens: 120,
  contextPercent: 0.2,
  cacheReadTokens: 5,
  cacheCreationTokens: 2,
  ...extra,
});

test("only usage events are taken from a protocol stream", () => {
  const other = { $kind: "sessionCompacted", sessionId: "session-1", seq: 2, summary: "s", droppedCount: 1 };
  assert.deepEqual(usageUpdatedEvents([usage(1), other]).map((event) => event.seq), [1]);
});

test("cumulative counters are differenced into the last turn and context is not", () => {
  const current = usage(2, {
    promptTokens: 350,
    completionTokens: 80,
    costUsd: 0.035,
    contextTokens: 430,
    contextPercent: 0.43,
    cacheReadTokens: 15,
    cacheCreationTokens: 6,
  });
  const { costUsd, ...counts } = projectTurnUsage(current, usage(1));
  assert.deepEqual(counts, {
    inputTokens: 250,
    outputTokens: 60,
    cacheReadTokens: 10,
    cacheCreationTokens: 4,
    contextTokens: 430,
    contextPercent: 0.43,
  });
  assert.ok(Math.abs(costUsd - 0.025) < 1e-9);
});

test("a counter reset never shows negative usage", () => {
  const result = projectLastTurnUsage([usage(1, { promptTokens: 90 }), usage(2, { promptTokens: 4 })]);
  assert.equal(result.inputTokens, 4);
});

test("a session with no usage event has no last turn", () => {
  assert.equal(projectLastTurnUsage([]), null);
});

test("MiniMax is offered as a persisted hosted provider", () => {
  const minimax = HOSTED_PROVIDER_PRESETS.find((preset) => preset.id === "minimax");
  assert.equal(minimax.label, "MiniMax");
  assert.equal(minimax.env, "MINIMAX_API_KEY");
  assert.equal(minimax.requiresApiKey, true);
  assert.ok(minimax.models.some((model) => model.id === "minimax/minimax-m3"));
});

test("TinyFish is a settings-only search provider", () => {
  const tinyfish = SETTINGS_PROVIDER_PRESETS.find((preset) => preset.id === "tinyfish");
  assert.equal(tinyfish.label, "TinyFish Search");
  assert.equal(tinyfish.env, "TINYFISH_API_KEY");
  assert.equal(tinyfish.requiresApiKey, true);
  assert.equal(HOSTED_PROVIDER_PRESETS.some((preset) => preset.id === "tinyfish"), false);
});

const openrouter = HOSTED_PROVIDER_PRESETS.find((preset) => preset.id === "openrouter");

test("an empty key draft is empty, not invalid", () => {
  assert.deepEqual(checkKeyFormat(openrouter, "   "), { status: "empty", message: "" });
});

test("a key without the provider prefix is flagged", () => {
  const result = checkKeyFormat(openrouter, "abcdefghijklmnopqrstuvwxyz");
  assert.equal(result.status, "invalid");
  assert.match(result.message, /sk-or-/);
});

test("a too short key is flagged", () => {
  assert.equal(checkKeyFormat(openrouter, "sk-or-123").status, "invalid");
});

test("a key containing whitespace is flagged", () => {
  const result = checkKeyFormat(openrouter, "sk-or-v1-abc defghijklmnopqrstuvwxyz");
  assert.equal(result.status, "invalid");
  assert.match(result.message, /spaces/);
});

test("a well formed key is accepted", () => {
  assert.deepEqual(checkKeyFormat(openrouter, "sk-or-v1-abcdefghijklmnopqrstuvwxyz0123456789"), {
    status: "valid",
    message: "Looks valid",
  });
});

const entry = (slug, displayName, enabled) => ({ id: `row-${slug}`, modelSlug: slug, displayName, enabled, provider: "openrouter" });

test("MiniMax M3 is a conductor model, reachable by its short alias", () => {
  assert.ok(CONDUCTOR_RUNTIME_MODELS.some((model) => model.id === "minimax/minimax-m3"));
  assert.equal(resolveConductorRuntimeModelId("minimax-m3"), "minimax/minimax-m3");
  assert.equal(conductorRuntimeModelLabel("minimax/minimax-m3"), "MiniMax M3");
});

test("the conductor chooser lists only enabled models it can run", () => {
  const options = conductorRuntimeModelsFromCatalog([
    entry("z-ai/glm-5.2", "GLM 5.2", true),
    entry("openai/gpt-5.1", "GPT 5.1", true),
    entry("minimax/minimax-m3", "MiniMax M3", false),
  ]);
  assert.deepEqual(options.map((model) => [model.id, model.label]), [["z-ai/glm-5.2", "GLM 5.2"]]);
});

test("a session model that is no longer offered has no label", () => {
  const offered = CONDUCTOR_RUNTIME_MODELS.filter((model) => model.id === "minimax/minimax-m3");
  assert.equal(enabledConductorRuntimeModelLabel("glm-5.2", offered), null);
  assert.equal(enabledConductorRuntimeModelLabel("minimax-m3", offered), "MiniMax M3");
});

const manifest = (extra = {}) => ({
  id: "demo.plugin",
  name: "Demo Plugin",
  version: "1.0.0",
  description: "A demo",
  contributes: {
    commands: [{ command: "demo.run", title: "Run" }],
    panels: [{ id: "demo.panel", name: "Demo", side: "left", icon: "panel" }],
    statusBarItems: [{ id: "demo.status", text: "Ready", alignment: "right" }],
    sessionActions: [{ id: "demo.action", panelId: "demo.panel", name: "Open", icon: "panel" }],
  },
  permissions: ["network", "network", "sessions.read"],
  ...extra,
});

test("plugin contributions are flattened with their owner and runtime overrides", () => {
  const panel = () => null;
  const projection = projectPluginContributions(manifest(), {
    panelComponents: new Map([["demo.panel", panel]]),
    statusBarOverrides: new Map([["demo.status", { text: "Busy", visible: false }]]),
    sessionActionBadges: new Map([["demo.action", { count: 2 }]]),
  });
  assert.equal(projection.commands[0].pluginId, "demo.plugin");
  assert.equal(projection.commands[0].pluginName, "Demo Plugin");
  assert.equal(projection.panels[0].component, panel);
  assert.equal(projection.statusBarItems[0].text, "Busy");
  assert.equal(projection.statusBarItems[0].visible, false);
  assert.deepEqual(projection.sessionActions[0].badge, { count: 2 });
  assert.deepEqual(projection.permissions, ["network", "sessions.read"]);
});

test("contributing settings implies the storage permission", () => {
  const projection = projectPluginContributions(
    manifest({ contributes: { settings: { theme: { type: "string", title: "Theme", default: "dark" } } }, permissions: [] }),
  );
  assert.deepEqual(projection.permissions, ["storage"]);
});

test("an unsupported permission is set apart, once", () => {
  assert.deepEqual(projectPluginPermissions(["network", "filesystem.write", "filesystem.write"]), {
    permissions: ["network"],
    unsupportedPermissions: ["filesystem.write"],
  });
});

test("inactive plugins are left out", () => {
  const rows = projectActivePluginContributions(
    [manifest(), manifest({ id: "second.plugin" })],
    new Set(["second.plugin"]),
  );
  assert.deepEqual(rows.map((row) => row.pluginId), ["second.plugin"]);
});

test("the plugin permission vocabulary is closed", () => {
  assert.deepEqual([...PLUGIN_PERMISSIONS], [
    "clipboard.read",
    "clipboard.write",
    "storage",
    "terminal.read",
    "terminal.write",
    "sessions.read",
    "notifications",
    "network",
    "shell.exec",
  ]);
  assert.equal(isPluginPermission("network"), true);
  assert.equal(isPluginPermission("filesystem.write"), false);
});
