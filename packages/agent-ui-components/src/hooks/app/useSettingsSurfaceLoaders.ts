import { useCallback, useEffect } from "react";
import type { CoreSandboxSettings, DaemonConfig } from "@rightkit/agent-ui-core/lib/types";
import { useExecutionStore } from "@rightkit/agent-ui-core/state/executionStore";
import { useLocalModelStore } from "@rightkit/agent-ui-core/state/localModelStore";
import { useTelegramStore } from "@rightkit/agent-ui-core/state/telegramStore";
import { useMcpStore } from "../../state/mcpStore.js";
import { usePermissionsStore } from "../../state/permissionsStore.js";

/** Loaders the settings and runtime surfaces call to fill their stores. */
export function useSettingsSurfaceLoaders({
  config,
  workspaceRoot,
  sessionId,
  sessionWorkspaceRoot,
  setStatus,
  setCoreSandboxSettings,
}: {
  config: DaemonConfig | null;
  workspaceRoot: string;
  sessionId: string | null;
  sessionWorkspaceRoot: string | null | undefined;
  setStatus: (value: string) => void;
  setCoreSandboxSettings: (value: CoreSandboxSettings | null) => void;
}) {
  const loadMcp = useCallback(
    async () => useMcpStore.getState().load(config, workspaceRoot, setStatus),
    [config, setStatus, workspaceRoot],
  );
  const loadAllPermissions = useCallback(
    async () =>
      usePermissionsStore
        .getState()
        .loadAll(config, sessionId, sessionWorkspaceRoot || workspaceRoot, setStatus),
    [config, sessionId, sessionWorkspaceRoot, setStatus, workspaceRoot],
  );
  const loadLocalModels = useCallback(
    async () => useLocalModelStore.getState().loadCatalog(config, setStatus),
    [config, setStatus],
  );
  const loadExecutionBackends = useCallback(
    async () =>
      useExecutionStore.getState().loadBackends(config, workspaceRoot, setCoreSandboxSettings),
    [config, workspaceRoot, setCoreSandboxSettings],
  );
  const loadTelegramStatus = useCallback(
    async () => useTelegramStore.getState().loadStatus(config),
    [config],
  );
  return { loadMcp, loadAllPermissions, loadLocalModels, loadExecutionBackends, loadTelegramStatus };
}

/** Reloads toolsets, execution backends and workspaces when the engine or workspace changes. */
export function useWorkspaceExecutionSync({
  config,
  workspaceRoot,
  loadSettingsToolsets,
  clearToolsets,
  setCoreSandboxSettings,
}: {
  config: DaemonConfig | null;
  workspaceRoot: string;
  loadSettingsToolsets: () => Promise<unknown>;
  /** Stable callback that drops the toolset views. */
  clearToolsets: () => void;
  setCoreSandboxSettings: (value: CoreSandboxSettings | null) => void;
}) {
  useEffect(() => {
    if (!config || !workspaceRoot.trim()) {
      clearToolsets();
      useExecutionStore.getState().reset();
      return;
    }
    void loadSettingsToolsets();
    void useExecutionStore.getState().loadBackends(config, workspaceRoot, setCoreSandboxSettings);
    void useExecutionStore.getState().loadWorkspaces(config, workspaceRoot);
  }, [config, workspaceRoot, loadSettingsToolsets, clearToolsets, setCoreSandboxSettings]);
}
