import { test } from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";

const read = (file) => fs.readFileSync(new URL(`../src/${file}`, import.meta.url), "utf8").replace(/\r\n/g, "\n");
const contract = read("lib/generated/daemon-openapi.ts").replace(/\{([A-Za-z_][A-Za-z0-9_]*)\}/g, ":$1");
const exportedInterfaces = (...names) => names.map((name) => new RegExp(`export interface ${name}`));
const exportedHelpers = (...names) => names.map((name) => new RegExp(`export async function ${name}`));
const names = (...values) => values.map((value) => new RegExp(value));

// What the host's screens and settings rely on in this package: [rule, file under src/, patterns].
const RULES = [
  ["readiness", "lib/daemon.ts", [/export \* from "\.\/daemon\/messages-stream-readiness\.js"/]],
  ["readiness", "lib/daemon/messages-stream-readiness.ts", [
    ...["ENABLE_READINESS_PANEL", "ReadinessState", "ReadinessRow", "ReadinessSnapshot", "getReadiness"].map(
      (name) => new RegExp(`^export (?:async )?(?:function|interface|type|const) ${name}\\b`, "m"),
    ),
    /"getHealthReadiness"/,
  ]],

  ["recipes", "lib/types/recipes-local.ts", exportedInterfaces("Recipe", "InstalledRecipe", "RenderedRecipe", "RecipeRun", "RecipeDeeplink")],
  ["recipes", "lib/daemon/execution-recipes-local.ts", names(
    "listRecipes", "installRecipe", "installRecipeFile", "installRecipeUrl", "validateRecipe", "renderRecipe",
    "createRecipeDeeplink", "parseRecipeDeeplink", "runRecipe", "scheduleRecipe", "listRecipeRuns",
  )],

  ["local models", "lib/types/recipes-local.ts", [
    ...exportedInterfaces(
      "LocalModelHardwareReport", "LocalGpuInfo", "LocalModelCatalog", "LocalModelProbeResult",
      "LocalModelChatSmokeResult", "LocalProviderRouteSuggestion",
    ),
    ...names("gpuDevices", "fitConfidence", "quantizationNotes"),
  ]],
  ["local models", "lib/daemon/execution-recipes-local.ts", names(
    "getLocalModelCatalog", "probeLocalModelEndpoint", "smokeLocalModelChat", "suggestLocalModelProvider",
    '"getLocalModelsCatalog"', '"postLocalModelsProbe"', '"postLocalModelsChatSmoke"', '"postLocalModelsAddProvider"',
  )],
  ["local models", "state/localModelStore.ts", names("loadCatalog:", "probe:", "chatSmoke:", "suggestRoute:", "probeBaseUrl:", "providerSuggestion:")],

  ["specs", "lib/types/specs.ts", [
    ...exportedInterfaces(
      "FeatureSpec", "FeatureTask", "SpecAnalysisRun", "SpecTrace", "SpecEnvelope", "SessionSpecCompletion",
      "SpecClarifyResponse", "SpecPlanResponse", "SpecChecklistResponse", "SpecImplementResponse", "ConstitutionDecision",
    ),
    /export type ConstitutionDecisionVerdict/,
    /specId\?: string \| null/,
  ]],
  ["specs", "lib/daemon/specs.ts", exportedHelpers(
    "listSpecs", "createSpec", "getSpec", "addSpecTasks", "analyzeSpec", "getSpecTrace", "clarifySpec", "planSpec",
    "checklistSpec", "implementSpec", "listSpecConstitutionDecisions", "recordSpecConstitutionDecision",
  )],
  ["specs", "lib/daemon/sessions-permissions.ts", exportedHelpers("bindSessionSpec", "clearSessionSpec", "getSessionSpecCompletion")],

  ["execution settings", "state/executionStore.ts", names(
    "listExecutionBackends", "getCoreSandboxSettings", "saveCoreSandboxSettings", "doctorExecutionBackend",
    "setDefaultExecutionBackend", "updateExecutionBackend", "saveExecutionNetworkProfile", "deleteExecutionNetworkProfile",
    "loadBackends:", "doctorBackend:", "setDefaultBackend:", "setBackendEnabled:", "saveResourceLimits:",
    "saveCoreSandboxTier:", "saveNetworkProfile:", "saveNetworkProfileDefinition:", "deleteNetworkProfileDefinition:",
  )],

  ["sandbox settings", "lib/daemon/workspace-health.ts", [
    /requestDaemonApi<CoreSandboxSettings>\(config, "getSandboxSettings"/,
    /function getCoreSandboxSettings\([^;{]*\): Promise<CoreSandboxSettings> \{/,
    /requestDaemonApi<CoreSandboxSettings>\(config, "putSandboxSettings"/,
    /function saveCoreSandboxSettings\([^;{]*\): Promise<CoreSandboxSettings> \{/,
  ]],
  ["sandbox settings", "lib/types/health-support.ts", names("CoreSandboxSettings", "CoreSandboxTier")],

  ["skill proposals", "lib/types/skills-learning.ts", [
    ...names(
      "interface SkillGovernanceResponse", "interface SkillProposalRecord", "interface SkillOptMetaSkill",
      "metaSkill: SkillOptMetaSkill", "interface SkillOptimizationCandidateProposal",
    ),
  ]],
  ["skill proposals", "lib/daemon/schedules-mcp-skills.ts", names(
    "listSkillGovernance", "quarantineSkillProposal", "runSkillProposalBenchmark", "reviewSkillProvenance", "transitionSkillLifecycle",
  )],
  ["skill proposals", "lib/daemon/runtime-learning.ts", names(
    "listSkillOptimizationRuns", "createSkillOptimizationRun", "executeSkillOptimizationEpoch",
    "proposeSkillOptimizationCandidate", "postRuntimeSkilloptRunsByIdProposeCandidate",
  )],
  ["skill proposals", "lib/generated/daemon-openapi.ts", [
    /\/skills\/training-runs\/\{id\}\/propose-candidate/,
    /postRuntimeSkilloptRunsByIdProposeCandidate/,
  ]],

  ["toolsets editor", "lib/types/sessions-tools.ts", exportedInterfaces("SettingsToolsetsResponse")],
  ["toolsets editor", "lib/daemon/settings-plugins-remote.ts", exportedHelpers("getSettingsToolsets", "saveSettingsToolset", "deleteSettingsToolset")],

  ["settings hot reload", "lib/types/settings-plugins.ts", exportedInterfaces("SettingsConfigStatus", "SettingsConfigFile", "SettingsReloadResponse")],
  ["settings hot reload", "lib/daemon/settings-plugins-remote.ts", [
    /requestDaemonApi<SettingsConfigStatus>\(config, "getSettingsConfigStatus"/,
    /function getSettingsConfigStatus\([^;{]*\): Promise<SettingsConfigStatus> \{/,
    /requestDaemonApi<SettingsReloadResponse>\(config, "postSettingsReload"/,
    /function reloadSettingsConfig\([^;{]*\): Promise<SettingsReloadResponse> \{/,
  ]],
  ["settings hot reload", "lib/generated/daemon-openapi.ts", [/"path":\s*"\/settings\/config-status"/, /"path":\s*"\/settings\/reload"/]],

  ["remote gateway", "lib/types/remote-core.ts", exportedInterfaces(
    "RemoteGatewayProfile", "RemoteChannelDeliverySummary", "RemoteChannelDescriptor", "RemoteChannelsSnapshot",
  )],
  ["remote gateway", "lib/daemon/settings-plugins-remote.ts", exportedHelpers("getRemoteChannels")],
  ["remote gateway", "state/telegramStore.ts", [/remoteChannels: RemoteChannelsSnapshot \| null/, /getRemoteChannels\(config\)/]],

  ["session backend", "lib/daemon/sessions-permissions.ts", [
    /executionBackend\?: string/,
    /executionWorkspaceId\?: string/,
    /executionBackend:\s*controls\?\.executionBackend/,
    /executionWorkspaceId:\s*controls\?\.executionWorkspaceId/,
  ]],
  ["session backend", "lib/types/sessions-tools.ts", [/executionBackend\?: string \| null/, /executionWorkspaceId\?: string \| null/]],
  ["session backend", "state/executionStore.ts", [
    /listExecutionBackends\(config, workspaceRoot \|\| undefined\)/,
    /listExecutionWorkspaces\(config, workspaceRoot\)/,
    /createExecutionWorkspace\(/,
  ]],

  ["thinking controls", "lib/daemon/sessions-permissions.ts", [
    /thinkingBudgetTokens\?: number/,
    /disableThinking\?: boolean/,
    /thinkingBudgetTokens:\s*controls\?\.thinkingBudgetTokens/,
    /disableThinking:\s*controls\?\.disableThinking/,
  ]],
  ["thinking controls", "lib/types/sessions-tools.ts", [/thinkingBudgetTokens\?: number \| null/, /disableThinking\?: boolean/]],

  ["toolset gateways", "lib/types/sessions-tools.ts", exportedInterfaces("ToolGatewayStatus", "ToolGatewaySnapshot")],
  ["toolset gateways", "lib/daemon/workspace-health.ts", [
    /export async function listToolsetGateways/,
    /requestDaemonApi<ToolGatewaySnapshot>\(config, "getToolsetsGateways"/,
    /function listToolsetGateways\([^;{]*\): Promise<ToolGatewaySnapshot> \{/,
  ]],

  ["deeplinks", "lib/sessionLinks.ts", [
    /sessionIdFromDeeplink\(url, sessionProtocol\)/,
    /parsed\.protocol !== protocol\)/,
    /parsed\.hostname !== "session"\)/,
    /decodeURIComponent\(parsed\.pathname/,
  ]],

  ["schedule admin audit", "hooks/runtime/useSchedulesRuntime.ts", names(
    "createSchedule", "listScheduleAdminAudit", "scheduleAdminAudit", "patchSchedule", "ScheduleDraft",
  )],
];

const holds = (text, patterns) => {
  for (const pattern of patterns) assert.match(text, pattern);
};

for (const [rule, file, patterns] of RULES) {
  test(`${rule}: ${file}`, () => holds(read(file), patterns));
}

test("every rule in the table fails on a file without what it asks for", () => {
  for (const [rule, file, patterns] of RULES) {
    assert.ok(patterns.length > 0, `${rule}: ${file} asks for nothing`);
    for (const pattern of patterns) assert.throws(() => holds("", [pattern]), assert.AssertionError, `${rule}: ${file} ${pattern}`);
  }
});

const carriesScreenRoutes = (text) => {
  for (const route of [
    "/recipes/install", "/recipes/install-file", "/recipes/install-url", "/recipes/validate", "/recipes/render",
    "/recipes/deeplink/parse", "/recipes/:id/run", "/recipes/:id/schedule", "/recipes/:id/deeplink",
    "/local-models/hardware", "/local-models/catalog", "/local-models/probe", "/local-models/chat-smoke",
    "/local-models/add-provider",
    "/specs", "/specs/:id/tasks", "/specs/:id/clarify", "/specs/:id/plan", "/specs/:id/checklist", "/specs/:id/analyze",
    "/specs/:id/implement", "/specs/:id/trace", "/sessions/:id/spec", "/sessions/:id/spec/completion",
  ]) assert.ok(text.includes(route), `missing ${route}`);
};

test("the published contract carries the routes of the recipe, local model and spec screens", () => {
  carriesScreenRoutes(contract);
  assert.throws(() => carriesScreenRoutes(contract.replaceAll("/sessions/:id/spec/completion", "/gone")), /missing/);
});

const carriesRunContext = (types) => {
  const body = (name) => types.match(new RegExp(`export interface ${name}[^{]*\\{[\\s\\S]*?\\n\\}`))?.[0] ?? "";
  for (const field of ["mode", "toolset", "executionBackend", "workdir", "skills", "deliveryKinds", "sourceRecipeId"]) {
    assert.match(body("ScheduleRunEvent"), new RegExp(`${field}\\??:`), `ScheduleRunEvent must expose ${field}`);
  }
  assert.match(body("ScheduleAdminAuditEvent"), /details\??:/);
};

test("schedule runs and admin audit events carry their run context and details", () => {
  const types = read("lib/types/schedules.ts");
  carriesRunContext(types);
  assert.throws(() => carriesRunContext(types.replaceAll("sourceRecipeId", "gone")), /sourceRecipeId/);
  assert.throws(() => carriesRunContext(""), assert.AssertionError);
});

const reachesTools = (module) => {
  assert.match(module("shell"), /sandbox_disabled_for_workspace/);
  assert.match(module("repl_tool"), /sandbox_required = true/);
  assert.match(module("background_shell"), /apply_local_sandbox/);
};

test("the host's sandbox switch reaches the shell, REPL and background tools", () => {
  const sources = {
    shell: "rightkit-agent-tools-fs-exec",
    background_shell: "rightkit-agent-tools-fs-exec",
    repl_tool: "rightkit-agent-tools-runtime-ext",
  };
  const module = (stem) => {
    const src = new URL(`../../../crates/${sources[stem]}/src/`, import.meta.url);
    const own = new URL(`${stem}.rs`, src);
    const dir = new URL(`${stem}/`, src);
    const files = fs.existsSync(dir)
      ? fs.readdirSync(dir, { recursive: true }).map(String).filter((name) => name.endsWith(".rs")).sort()
      : [];
    return [...(fs.existsSync(own) ? [own] : []), ...files.map((name) => new URL(name.replaceAll("\\", "/"), dir))]
      .map((file) => fs.readFileSync(file, "utf8"))
      .join("\n");
  };
  reachesTools(module);
  assert.throws(() => reachesTools(() => ""), assert.AssertionError);
});
