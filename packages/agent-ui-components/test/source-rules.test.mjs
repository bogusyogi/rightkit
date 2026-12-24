import { test } from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";

const read = (file) => fs.readFileSync(new URL(`../src/${file}`, import.meta.url), "utf8").replace(/\r\n/g, "\n");

// How the host's screens reach the runtime and the daemon through this package: [rule, file under src/, patterns].
const RULES = [
  ["recipes", "hooks/app/surfaces/sessionSurfaces.ts", [
    /selectRecipe: \(id: string\) => runtime\.selectRecipe\(id\)/,
    /openRecipeSchedule: \(\) => runtime\.openRecipeSchedule\(\)/,
    /scheduleSelectedRecipe: \(\) => runtime\.scheduleSelectedRecipe\(\)/,
  ]],
  ["recipes", "hooks/app/useAppEffects.ts", [/opened_urls/, /-opened-urls/, /openRecipeDeeplink/]],

  ["specs", "hooks/app/surfaces/sessionSurfaces.ts", [
    /selectedSpecId: runtime\.selectedSpecId/,
    /sessionSpecCompletion: runtime\.sessionSpecCompletion/,
  ]],
  ["specs", "lib/appSurfaceProps/buildWorkbenchProps.ts", [
    /specs: params\.specs/,
    /activeSessionSpecId: params\.selected\?\.specId \?\? null/,
    /sessionSpecCompletion: params\.sessionSpecCompletion/,
    /onCreateSpec: params\.createRuntimeSpec/,
    /onAddSpecTask: params\.addTaskToSelectedSpec/,
    /onAnalyzeSpec: params\.analyzeSelectedSpec/,
    /onClarifySpec: params\.clarifySelectedSpec/,
    /onPlanSpec: params\.planSelectedSpec/,
    /onChecklistSpec: params\.checklistSelectedSpec/,
    /onImplementSpec: params\.implementSelectedSpec/,
  ]],

  ["settings tabs", "components/settings/types.ts", [
    /export type SettingsTab =[\s\S]*\|\s+"execution"/,
    /\{\s*tab:\s*"execution",\s*label:\s*"Execution"/,
    /\|\s+"tools"/,
    /\{\s*tab:\s*"tools",\s*label:\s*"Tools"/,
    /\|\s*"runtime"/,
    /\{ tab: "runtime", label: "Runtime", icon: "activity" \}/,
  ]],
  ["settings props", "components/settings/SettingsPaneProps.ts", [
    /executionBackendRegistry/,
    /executionDoctorReports/,
    /coreSandboxSettings/,
    /onSetDefaultExecutionBackend/,
    /onSetExecutionBackendEnabled/,
    /onSaveExecutionBackendResourceLimits/,
    /onSaveExecutionBackendNetworkProfile/,
    /onSaveCoreSandboxTier/,
    /onSaveExecutionNetworkProfileDefinition/,
    /onDeleteExecutionNetworkProfileDefinition/,
    /onSaveToolset/,
    /onDeleteToolset/,
    /settingsConfigStatus/,
    /remoteChannels: RemoteChannelsSnapshot \| null/,
  ]],

  ["execution settings", "hooks/app/useAppEffects.ts", [
    /settingsTab === "execution"[\s\S]{0,160}loadExecutionBackends\(\)[\s\S]{0,160}void loadDiagnostics\(\)/,
  ]],

  ["skill proposals", "hooks/useSkillsRuntime.ts", [
    /skillGovernance/,
    /selectedSkillProposalId/,
    /quarantineSelectedSkillProposal/,
    /runSelectedSkillProposalBenchmark/,
    /reviewSkillDraftProvenance/,
    /skillDraftProvenanceReview/,
    /skillOptimizationRuns/,
    /createSkillTrainingRun/,
    /executeSelectedSkillOptimizationEpoch/,
    /proposeCandidateForSelectedSkillOptimizationRun/,
  ]],

  ["toolsets editor", "hooks/app/useAppAdminActions.ts", [/loadSettingsToolsets/, /submitSettingsToolset/, /removeSettingsToolset/]],
  ["toolsets editor", "lib/appSurfaceProps/buildSettingsPaneProps.ts", [
    /onRefreshToolsets:\s*\(\) => void loadSettingsToolsets\(\)/,
    /onSaveToolset:\s*\(\) => void submitSettingsToolset\(\)/,
    /onDeleteToolset:\s*\(id(?:: string)?\) => void removeSettingsToolset\(id\)/,
  ]],
  ["toolset gateways", "lib/appSurfaceProps/buildSettingsPaneProps.ts", [/gatewaySnapshot:\s*toolGatewaySnapshot/]],

  ["settings hot reload", "hooks/useOrchestrationSettings.ts", [
    /settingsConfigStatus/,
    /settingsConfigFingerprintRef/,
    /setVisibleInterval|window\.setInterval/,
    /reloadSettingsConfig/,
  ]],
  ["settings hot reload", "lib/appSurfaceProps/buildSettingsPaneProps.ts", [
    /settingsConfigStatus:\s*orchestration\.settingsConfigStatus/,
    /onReloadSettingsConfig:\s*\(\) => void orchestration\.reloadSettingsConfigNow\(\)/,
  ]],

  ["runtime middleware", "hooks/app/useAppAdminActions.ts", [/toggleRuntimeMiddleware/, /setRuntimeMiddlewareEnabled/]],
  ["runtime middleware", "hooks/app/surfaces/settingsSurface.ts", [
    /runtimeMiddlewareSnapshot: runtime\.runtimeMiddlewareSnapshot/,
    /toggleRuntimeMiddleware: \(id: string, enabled: boolean\) => toggleRuntimeMiddleware\(id, enabled\)/,
  ]],
  ["runtime middleware", "lib/appSurfaceProps/buildSettingsPaneProps.ts", [
    /middlewareSnapshot: runtimeMiddlewareSnapshot/,
    /onToggleRuntimeMiddleware: \(id(?:: string)?, enabled(?:: boolean)?\) =>\s*void toggleRuntimeMiddleware\(id, enabled\)/,
  ]],

  ["session backend", "hooks/useSessionLifecycle.ts", [
    /executionBackend:\s*""/,
    /executionWorkspaceId:\s*""/,
    /executionBackend:\s*(?:newSessionControls|controls)\.executionBackend\.trim\(\) \|\| undefined/,
    /executionWorkspaceId:\s*(?:newSessionControls|controls)\.executionWorkspaceId\.trim\(\) \|\| undefined/,
  ]],
  ["session backend", "lib/appSurfaceProps/buildSidebarProps.ts", [
    /executionBackendRegistry:\s*params\.execution\.backendRegistry/,
    /executionWorkspaces:\s*params\.execution\.workspaces/,
  ]],
  ["thinking controls", "hooks/useSessionLifecycle.ts", [
    /thinkingBudgetTokens:\s*parseThinkingBudget/,
    /disableThinking:\s*(?:newSessionControls|controls)\.disableThinking/,
    /function parseThinkingBudget/,
  ]],

  ["session export", "lib/appSurfaceProps/buildWorkbenchProps.ts", [/onExportSessionMarkdown:\s*params\.exportSessionMarkdown/]],

  ["shell state", "hooks/useShellUiState.ts", [
    /export type RunTarget = "local" \| "worktree"/,
    /export function useShellUiState/,
    /toPane\(query\.get\("pane"\)\) \?\? "session"/,
    /setShowWorkspaceMenu/,
    /setShowRunMenu/,
    /setShowBranchMenu/,
  ]],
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

const holdsNoSshSetup = (text) => assert.doesNotMatch(text, /setShowSshSetup/);

test("shell state holds no SSH setup switch", () => {
  holdsNoSshSetup(read("hooks/useShellUiState.ts"));
  assert.throws(() => holdsNoSshSetup("const [open, setShowSshSetup] = useState(false);"), assert.AssertionError);
});
