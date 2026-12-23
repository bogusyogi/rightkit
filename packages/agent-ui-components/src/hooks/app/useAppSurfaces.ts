// useAppSurfaces — pure surface assembly for the app shell.
//
// Contract: no async work, no effects, no domain mutations, no daemon or
// session side effects, no canonical state ownership.
// It receives the values App.tsx already holds and returns the eight surface
// prop bundles AppBody renders, delegating to the section helpers under
// ./surfaces so this coordinator stays a thin composition root.

import { useMemo } from "react";
import { buildShellSurfaces } from "./surfaces/shellSurfaces.js";
import { buildSettingsSurface } from "./surfaces/settingsSurface.js";
import { buildSessionSurfaces } from "./surfaces/sessionSurfaces.js";
import type { AppSurfaceInputs } from "./surfaces/types.js";
import type { ShellSurfaces } from "./surfaces/shellSurfaces.js";
import type { SessionSurfaces } from "./surfaces/sessionSurfaces.js";

export type { AppSurfaceInputs } from "./surfaces/types.js";

export interface UseAppSurfaces extends ShellSurfaces, SessionSurfaces {
  settingsPaneProps: ReturnType<typeof buildSettingsSurface>;
}

// App.tsx passes a fresh args object every render. We compute
// a shallow key over the fields the surfaces read and re-build only when one
// of those fields changes by identity. The shallow-stable object refs come
// from the per-slice Zustand selectors in src/state/storeSelectors.
function surfaceInputsKey(args: AppSurfaceInputs): unknown[] {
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

export function useAppSurfaces(args: AppSurfaceInputs): UseAppSurfaces {
  // useMemo over the per-field key list keeps the surfaces object identity
  // stable across renders that don't change any surface-reading field.
  return useMemo(() => {
    const shell = buildShellSurfaces(args);
    const settingsPaneProps = buildSettingsSurface(args);
    const session = buildSessionSurfaces(args);
    return { ...shell, settingsPaneProps, ...session };
    // biome-ignore lint/correctness/useExhaustiveDependencies: deps are the explicit per-field surfaceInputsKey(args); a full-args dep would defeat the identity-stability memo.
  }, surfaceInputsKey(args));
}
