import { useState } from "react";
import type { CommandInfo, PermissionMode } from "@rightkit/agent-ui-core/lib/daemon";
import type { CoreSandboxSettings } from "@rightkit/agent-ui-core/lib/types";

/** What an agent shell remembers about the open session between its hooks. No permission mode is shown until one is read. */
export function useSessionViewState() {
  const [isWorking, setIsWorking] = useState(false);
  const [permissionMode, setPermissionModeState] = useState<PermissionMode | null>(null);
  const [coreSandboxSettings, setCoreSandboxSettings] = useState<CoreSandboxSettings | null>(null);
  const [commands, setCommands] = useState<CommandInfo[]>([]);
  const [runtimeMiddlewarePending, setRuntimeMiddlewarePending] = useState<string | null>(null);
  const [runtimeMiddlewareError, setRuntimeMiddlewareError] = useState<string | null>(null);
  const [systemUser, setSystemUser] = useState<string | null>(null);
  const [gitInfo, setGitInfo] = useState<{
    current: string;
    branches: string[];
  } | null>(null);
  const [branchSwitchPending, setBranchSwitchPending] = useState<string | null>(null);
  const [sessionExportPending, setSessionExportPending] = useState(false);
  return {
    isWorking,
    setIsWorking,
    permissionMode,
    setPermissionModeState,
    coreSandboxSettings,
    setCoreSandboxSettings,
    commands,
    setCommands,
    runtimeMiddlewarePending,
    setRuntimeMiddlewarePending,
    runtimeMiddlewareError,
    setRuntimeMiddlewareError,
    systemUser,
    setSystemUser,
    gitInfo,
    setGitInfo,
    branchSwitchPending,
    setBranchSwitchPending,
    sessionExportPending,
    setSessionExportPending,
  };
}
