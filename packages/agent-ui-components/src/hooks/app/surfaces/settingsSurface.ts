// Settings surface — the settings pane prop assembly.
// Pure forwarding into the host's settings pane builder; no effects.

import { downloadSupportBundle } from "@rightkit/agent-ui-hooks/hooks/app/useAppSessionActions";
import type { RuntimeTab } from "@rightkit/agent-ui-workbench/components/runtime/runtimePaneTypes";
import type { SettingsTab } from "../../../components/settings/types.js";
import type { AppSurfaceInputs } from "./types.js";

function settingsSurfaceParams<Runtime extends RuntimeTab, Settings extends string>(
  a: AppSurfaceInputs<Runtime, Settings>,
) {
  const {
    config,
    workspaceRoot,
    engineReady,
    settingsTab,
    setSettingsTab,
    selected,
    permissionMode,
    selectPermissionMode,
    settings,
    settingsDraft,
    settingsDirty,
    settingsConfigStatus,
    settingsConfigPending,
    setSettingsDraft,
    reloadSettingsConfigNow,
    saveSettings,
    discardSettings,
    skillsRuntime,
    pluginsRuntime,
    mcp,
    lsp,
    permissions,
    localModel,
    diagnosticsState,
    execution,
    telegram,
    licenseView,
    licenseActionPending,
    licenseLatestVersion,
    licenseUpdateState,
    licenseError,
    checkLicenseUpdate,
    downloadLicenseUpdate,
    installLicenseUpdate,
    settingsToolsets,
    toolsetDraft,
    toolsetActionPending,
    toolsetError,
    toolGatewaySnapshot,
    runtime,
    runtimeMiddlewarePending,
    runtimeMiddlewareError,
    coreSandboxSettings,
    setCoreSandboxSettings,
    loadDiagnostics,
    loadSettingsToolsets,
    submitSettingsToolset,
    removeSettingsToolset,
    refreshRuntimeMiddleware,
    toggleRuntimeMiddleware,
    pickWorkspace,
    setStatus,
    setToolsetDraft,
  } = a;


  return {
    config,
    workspaceRoot,
    engineReady,
    settingsTab,
    setSettingsTab,
    selected,
    permissionMode,
    selectPermissionMode,
    orchestration: {
      settings,
      settingsDraft,
      settingsDirty,
      settingsConfigStatus,
      settingsConfigPending,
      setSettingsDraft,
      reloadSettingsConfigNow,
      saveSettings,
      discardSettings,
    },
    skills: skillsRuntime,
    pluginsRuntime,
    mcp,
    lsp,
    permissions,
    localModel,
    diagnosticsState,
    execution,
    telegram,
    license: {
      licenseView,
      licenseActionPending,
      licenseLatestVersion,
      licenseUpdateState,
      licenseError,
      checkLicenseUpdate,
      downloadLicenseUpdate,
      installLicenseUpdate,
    },
    settingsToolsets,
    toolsetDraft,
    toolsetActionPending,
    toolsetError,
    toolGatewaySnapshot,
    runtimeMiddlewareSnapshot: runtime.runtimeMiddlewareSnapshot,
    runtimeMiddlewarePending,
    runtimeMiddlewareError,
    coreSandboxSettings,
    setCoreSandboxSettings,
    loadDiagnostics: () => loadDiagnostics(),
    loadSettingsToolsets: () => loadSettingsToolsets(),
    submitSettingsToolset: () => submitSettingsToolset(),
    removeSettingsToolset: (id: string) => removeSettingsToolset(id),
    refreshRuntimeMiddleware: () => refreshRuntimeMiddleware(),
    toggleRuntimeMiddleware: (id: string, enabled: boolean) => toggleRuntimeMiddleware(id, enabled),
    pickWorkspace: async () => {
      await pickWorkspace();
    },
    downloadSupportBundle: () =>
      diagnosticsState.downloadBundle(config, setStatus, downloadSupportBundle),
    setStatus,
    setToolsetDraft,
    newSessionControls: a.newSessionControls,
    setNewSessionControls: a.setNewSessionControls,
    modelOptions: a.conductorRuntimeModels,
    newSessionBackendRegistry: execution.backendRegistry,
    newSessionWorkspaces: execution.workspaces,
    newSessionWorkspacePending: execution.workspacePending,
    createNewSessionWorkspace: execution.createWorkspace,
    newSessionWorkspaceRoot: workspaceRoot,
  };
}

export type SettingsSurfaceParams<
  Runtime extends RuntimeTab = RuntimeTab,
  Settings extends string = SettingsTab,
> = ReturnType<typeof settingsSurfaceParams<Runtime, Settings>>;

export function buildSettingsSurface<Runtime extends RuntimeTab, Settings extends string, PaneProps>(
  a: AppSurfaceInputs<Runtime, Settings>,
  buildPaneProps: (params: SettingsSurfaceParams<Runtime, Settings>) => PaneProps,
): PaneProps {
  return buildPaneProps(settingsSurfaceParams(a));
}
