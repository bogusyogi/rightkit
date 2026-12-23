// useAppSurfaces — pure surface assembly for the app shell.
//
// Contract: no async work, no effects, no domain mutations, no daemon or
// session side effects, no canonical state ownership.
// It receives the values App.tsx already holds and returns the eight surface
// prop bundles AppBody renders, delegating to the section helpers under
// ./surfaces so this coordinator stays a thin composition root. The host supplies
// the builders for the settings pane and the composer.

import { useRef } from "react";
import { buildShellSurfaces } from "./surfaces/shellSurfaces.js";
import { buildSettingsSurface, type SettingsSurfaceParams } from "./surfaces/settingsSurface.js";
import { buildSessionSurfaces, type ComposerSurfaceParams } from "./surfaces/sessionSurfaces.js";
import type { AppSurfaceInputs } from "./surfaces/types.js";
import type { ShellSurfaces } from "./surfaces/shellSurfaces.js";
import type { SessionSurfaces } from "./surfaces/sessionSurfaces.js";
import type { buildComposerProps, buildSettingsPaneProps } from "../../lib/appSurfaceProps/index.js";
import type { RuntimeTab } from "@rightkit/agent-ui-workbench/components/runtime/runtimePaneTypes";
import type { SettingsTab } from "../../components/settings/types.js";

export type { AppSurfaceInputs } from "./surfaces/types.js";

export interface SurfaceBuilders<
  Runtime extends RuntimeTab,
  Settings extends string,
  PaneProps,
  ComposerProps,
> {
  settingsPane: (params: SettingsSurfaceParams<Runtime, Settings>) => PaneProps;
  composer: (params: ComposerSurfaceParams) => ComposerProps;
}

export interface UseAppSurfaces<
  PaneProps = ReturnType<typeof buildSettingsPaneProps>,
  ComposerProps = ReturnType<typeof buildComposerProps>,
  Runtime extends RuntimeTab = RuntimeTab,
> extends ShellSurfaces, SessionSurfaces<ComposerProps, Runtime> {
  settingsPaneProps: PaneProps;
}

// App.tsx passes a fresh args object every render. We compute
// a shallow key over the fields the surfaces read and re-build only when one
// of those fields changes by identity. The shallow-stable object refs come
// from the per-slice Zustand selectors in src/state/storeSelectors.
function surfaceInputsKey<Runtime extends RuntimeTab, Settings extends string>(
  args: AppSurfaceInputs<Runtime, Settings>,
): unknown[] {
  return [
    args.goalState,
    args.runtimePanels.tasks,
    args.runtimePanels.artifacts,
    args.runtimePanels.memoryEntries,
    args.teamsRuntime.teams,
    args.runtime,
    args.skillsRuntime.skills,
    args.pluginsRuntime.plugins,
    args.pluginsRuntime.pluginMarketplaceEntries,
    args.lsp.lspStatus,
    args.composerState.composer,
    args.composerState.attachments,
    args.composerState.promptHistoryIndex,
    args.diagnosticsState,
    args.telegram.status,
    args.telegram.users,
    args.localModel,
    args.execution.backendRegistry,
    args.execution.workspaces,
    args.execution.workspacePending,
    args.mcp,
    args.permissions.rules,
    args.permissions.workspaceTrust,
    args.permissions.workspaceTrustPending,
    args.permissions.denials,
    args.config,
    args.health,
    args.status,
    args.engineReady,
    args.workspaceRoot,
    args.isWorking,
    args.pane,
    args.openSettings,
    args.runTarget,
    args.settingsTab,
    args.showWorkspaceMenu,
    args.showRunMenu,
    args.showBranchMenu,
    args.urlDraft,
    args.tokenDraft,
    args.showAdvancedConnect,
    args.licenseActionPending,
    args.licenseLatestVersion,
    args.licenseUpdateState,
    args.licenseError,
    args.selected,
    args.sessionSearch,
    args.sessionSearchPending,
    args.sessionSearchSnippets,
    args.sidebarSessions,
    args.uniqueWorkspaces,
    args.newSessionControls,
    args.settings,
    args.settingsDraft,
    args.settingsDirty,
    args.settingsConfigStatus,
    args.settingsConfigPending,
    args.enabledModelOptions,
    args.primaryModelLabel,
    args.modelUnavailable,
    args.conductorRuntimeModels,
    args.conductorModelPending,
    args.subAgents,
    args.messages,
    args.dispatchDecision,
    args.pendingQuestion,
    args.pendingPlan,
    args.streamingToolName,
    args.queuedMessages,
    args.pendingApproval,
    args.permissionMode,
    args.commands,
    args.runtimeTab,
    args.systemUser,
    args.gitInfo,
    args.branchSwitchPending,
    args.sessionCostUsd,
    args.sessionExportPending,
    args.contextPercent,
    args.usagePromptTokens,
    args.usageCompletionTokens,
    args.usageContextTokens,
    args.cacheReadTokens,
    args.usageCacheCreationTokens,
    args.usageNote,
    args.awaySummary,
    args.awaySummaryPending,
    args.awaySummaryCursor,
    args.coreSandboxSettings,
    args.settingsToolsets,
    args.toolGatewaySnapshot,
    args.toolsetDraft,
    args.toolsetActionPending,
    args.toolsetError,
    args.runtimeMiddlewarePending,
    args.runtimeMiddlewareError,
    args.terminalProcesses,
    args.selectedTerminalProcessId,
    args.terminalLogs,
    args.terminalInput,
    args.terminalLoading,
    args.terminalError,
    args.terminalActionPending,
  ];
}

function sameInputs(previous: readonly unknown[], next: readonly unknown[]): boolean {
  return previous.length === next.length && previous.every((value, index) => Object.is(value, next[index]));
}

export function useAppSurfaces<
  Runtime extends RuntimeTab,
  Settings extends string,
  PaneProps,
  ComposerProps,
>(
  args: AppSurfaceInputs<Runtime, Settings>,
  builders: SurfaceBuilders<Runtime, Settings, PaneProps, ComposerProps>,
): UseAppSurfaces<PaneProps, ComposerProps, Runtime> {
  // A ref, not useMemo: the surfaces object keeps its identity until a surface-reading field changes.
  const cache = useRef<{
    inputs: readonly unknown[];
    surfaces: UseAppSurfaces<PaneProps, ComposerProps, Runtime>;
  } | null>(null);
  const inputs = surfaceInputsKey(args);
  if (!cache.current || !sameInputs(cache.current.inputs, inputs)) {
    const shell = buildShellSurfaces(args);
    const settingsPaneProps = buildSettingsSurface(args, builders.settingsPane);
    const session = buildSessionSurfaces(args, builders.composer);
    cache.current = { inputs, surfaces: { ...shell, settingsPaneProps, ...session } };
  }
  return cache.current.surfaces;
}
