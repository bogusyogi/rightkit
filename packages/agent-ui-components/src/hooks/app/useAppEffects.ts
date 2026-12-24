import { listen } from "@rightkit/agent-ui-core/host/tauriHost";
import { invoke } from "@rightkit/agent-ui-core/host/tauriHost";
import { useDismiss } from "@rightkit/platform-ui/headless";
import { useEffect, useRef, useSyncExternalStore } from "react";
import { drainDeeplinkQueue } from "@rightkit/agent-ui-hooks/hooks/app/useDeeplinkQueue";
import { registerShortcut } from "@rightkit/agent-ui-core/lib/shortcuts/dispatcher";
import { useEscapeOwner } from "@rightkit/react-shell/react";
import {
  getGitBranches,
  getSystemUsername,
  isTauriHost,
  listSessions,
  permissionModeReadVersion,
  subscribePermissionModeReads,
  watchPermissionModeWrites,
  type PermissionMode,
} from "@rightkit/agent-ui-core/lib/daemon";
import type { PendingApproval } from "@rightkit/agent-ui-hooks/hooks/useApprovals";
import type { SettingsTab } from "../../components/settings/types.js";
import type { RuntimeTab } from "@rightkit/agent-ui-workbench/components/runtime/runtimePaneTypes";
import type { Pane } from "@rightkit/agent-ui-workbench/components/workbench/WorkbenchContentProps";
import type {
  AwaySummary,
  DaemonConfig,
  ExecutionProcessLogs,
  HealthResponse,
} from "@rightkit/agent-ui-core/lib/types";
import { hostAppSlug } from "../../appSlug.js";
import { usePermissionsStore } from "../../state/permissionsStore.js";
import { awayDigestRead } from "./awayDigestRead.js";
import { setVisibleInterval } from "@rightkit/agent-ui-core/lib/visibleInterval";

/**
 * Escape interrupts a running turn, except while an approval or a question is
 * pending: a question is declined by its own card, never by cancelling the turn.
 */
export function shouldInterruptOnEscape(state: {
  key: string;
  isWorking: boolean;
  pendingApproval: unknown | null;
  pendingQuestion?: unknown | null;
}): boolean {
  return state.key === "Escape" && state.isWorking && !state.pendingApproval && !state.pendingQuestion;
}

export function useAppEffects(params: {
  config: DaemonConfig | null;
  health: HealthResponse | null;
  pane: Pane;
  settingsTab: SettingsTab | (string & {});
  workspaceRoot: string;
  selectedSessionId: string | null;
  messagesLength: number;
  openRecipeDeeplink: (url: string) => Promise<void>;
  enqueueRecipeDeeplinks: (urls: string[]) => void;
  recipeDeeplinkQueue: React.MutableRefObject<string[]>;
  recipeDeeplinkProcessing: React.MutableRefObject<boolean>;
  setRecipeDeeplinkSignal: React.Dispatch<React.SetStateAction<number>>;
  setPane: (pane: Extract<Pane, "runtime">) => void;
  setRuntimeTab: (tab: Extract<RuntimeTab, "recipes">) => void;
  loadSettings: () => Promise<void>;
  loadPlugins: () => Promise<void>;
  loadPluginMarketplace?: () => Promise<void>;
  loadMcp: () => Promise<void>;
  loadAllPermissions: () => Promise<void>;
  loadLsp: () => Promise<void>;
  loadSkills: () => Promise<void>;
  loadDiagnostics: () => Promise<void>;
  loadLocalModels: () => Promise<void>;
  loadExecutionBackends: () => Promise<void>;
  loadTelegramStatus: () => Promise<void>;
  loadTasks: () => Promise<void>;
  loadTerminalProcesses: () => Promise<void>;
  loadRuntime: () => Promise<void>;
  setAwaySummary: React.Dispatch<React.SetStateAction<AwaySummary | null>>;
  setAwaySummaryCursor: (value: number) => void;
  setTerminalInput: (value: string) => void;
  setTerminalLogs: React.Dispatch<React.SetStateAction<ExecutionProcessLogs | null>>;
  setSelectedTerminalProcessId: React.Dispatch<React.SetStateAction<string | null>>;
  selectedTerminalProcessId: string | null;
  loadTerminalLogs: (processId: string) => Promise<void>;
  setSystemUser: (value: string | null) => void;
  setGitInfo: (value: { current: string; branches: string[] } | null) => void;
  resetSubAgents: () => void;
  clearQueuedMessages?: () => void;
  /** The host's permissions store, when it keeps its own. Default: this package's store. */
  permissions?: Pick<ReturnType<typeof usePermissionsStore.getState>, "loadWorkspaceTrust" | "resetWorkspaceTrust">;
  resetGoal: () => void;
  /** Null means not read yet: show no mode. */
  setPermissionModeState: React.Dispatch<React.SetStateAction<PermissionMode | null>>;
  setSessionCostUsd: (value: number) => void;
  setContextPercent: (value: number) => void;
  setUsagePromptTokens: (value: number) => void;
  setUsageCompletionTokens: (value: number) => void;
  setUsageContextTokens: (value: number) => void;
  setCacheReadTokens: (value: number) => void;
  setUsageCacheCreationTokens: (value: number) => void;
  isWorking: boolean;
  pendingApproval: PendingApproval | null;
  /** Escape on a pending question declines it and never interrupts the turn. Optional: unset keeps the old behaviour. */
  pendingQuestion?: unknown | null;
  showRunMenu: boolean;
  showWorkspaceMenu: boolean;
  showBranchMenu: boolean;
  setPaletteOpen: React.Dispatch<React.SetStateAction<boolean>>;
  setShowRunMenu: (value: boolean) => void;
  setShowWorkspaceMenu: (value: boolean) => void;
  setShowBranchMenu: (value: boolean) => void;
  interrupt: () => Promise<void>;
  setStatus: (value: string) => void;
  messageOf: (err: unknown, fallback: string) => string;
}) {
  const {
    config,
    health,
    pane,
    settingsTab,
    workspaceRoot,
    selectedSessionId,
    messagesLength,
    openRecipeDeeplink,
    enqueueRecipeDeeplinks,
    recipeDeeplinkQueue,
    recipeDeeplinkProcessing,
    setRecipeDeeplinkSignal,
    setPane,
    setRuntimeTab,
    loadSettings,
    loadPlugins,
    loadPluginMarketplace,
    loadMcp,
    loadAllPermissions,
    loadLsp,
    loadSkills,
    loadDiagnostics,
    loadLocalModels,
    loadExecutionBackends,
    loadTelegramStatus,
    loadTasks,
    loadTerminalProcesses,
    loadRuntime,
    setAwaySummary,
    setAwaySummaryCursor,
    setTerminalInput,
    setTerminalLogs,
    setSelectedTerminalProcessId,
    selectedTerminalProcessId,
    loadTerminalLogs,
    setSystemUser,
    setGitInfo,
    resetSubAgents,
    clearQueuedMessages,
    permissions,
    resetGoal,
    setPermissionModeState,
    setSessionCostUsd,
    setContextPercent,
    setUsagePromptTokens,
    setUsageCompletionTokens,
    setUsageContextTokens,
    setCacheReadTokens,
    setUsageCacheCreationTokens,
    isWorking,
    pendingApproval,
    pendingQuestion = null,
    showRunMenu,
    showWorkspaceMenu,
    showBranchMenu,
    setPaletteOpen,
    setShowRunMenu,
    setShowWorkspaceMenu,
    setShowBranchMenu,
    interrupt,
    setStatus,
    messageOf,
  } = params;

  useEffect(() => {
    if (!isTauriHost()) return;
    let disposed = false;
    let cleanup: (() => void) | null = null;
    void invoke<string[]>("opened_urls")
      .then((urls) => {
        if (disposed) return;
        enqueueRecipeDeeplinks(Array.isArray(urls) ? urls : []);
      })
      .catch((err) => {
        if (disposed) return;
        setStatus(messageOf(err, "Recipe deeplink startup failed"));
      });
    void listen<string[]>(`${hostAppSlug()}-opened-urls`, (event) => {
      if (disposed) return;
      enqueueRecipeDeeplinks(Array.isArray(event.payload) ? event.payload : []);
    }).then((unlisten) => {
      if (disposed) {
        unlisten();
        return;
      }
      cleanup = unlisten;
    });
    return () => {
      disposed = true;
      cleanup?.();
    };
  }, [enqueueRecipeDeeplinks, messageOf, setStatus]);

  useEffect(() => {
    if (!config || !health || recipeDeeplinkProcessing.current) return;
    if (recipeDeeplinkQueue.current.length === 0) return;
    let cancelled = false;
    recipeDeeplinkProcessing.current = true;
    void drainDeeplinkQueue(
      recipeDeeplinkQueue,
      async (url) => {
        setPane("runtime");
        setRuntimeTab("recipes");
        await openRecipeDeeplink(url);
      },
      () => cancelled,
    ).finally(() => {
      recipeDeeplinkProcessing.current = false;
      if (!cancelled && recipeDeeplinkQueue.current.length > 0) {
        setRecipeDeeplinkSignal((value) => value + 1);
      }
    });
    return () => {
      cancelled = true;
    };
  }, [
    config,
    health,
    openRecipeDeeplink,
    recipeDeeplinkProcessing,
    recipeDeeplinkQueue,
    setPane,
    setRecipeDeeplinkSignal,
    setRuntimeTab,
  ]);

  useEffect(() => {
    if (!config || !health) return;
    void loadTasks();
  }, [config, health, loadTasks]);

  useEffect(() => {
    if (!config || !health) return;
    if (pane === "tasks") void loadTasks();
    if (pane === "terminal") void loadTerminalProcesses();
    if (pane === "runtime") void loadRuntime();
  }, [config, health, loadRuntime, loadTasks, loadTerminalProcesses, pane]);

  // Settings modal data: hydrate when the active tab changes. Settings is now
  // a modal, not a pane, so we hook on `settingsTab` directly.
  useEffect(() => {
    if (!config || !health) return;
    void loadSettings();
    if (settingsTab === "plugins") {
      void loadPlugins();
      void loadPluginMarketplace?.();
    }
    if (settingsTab === "mcp") void loadMcp();
    if (settingsTab === "lsp") void loadLsp();
    if (settingsTab === "skills") void loadSkills();
    if (settingsTab === "permissions") void loadAllPermissions();
    if (settingsTab === "diagnostics") void loadDiagnostics();
    if (settingsTab === "models") void loadLocalModels();
    if (settingsTab === "execution") {
      void loadExecutionBackends();
      void loadDiagnostics();
    }
    if (settingsTab === "remote") {
      void loadTelegramStatus();
    }
  }, [
    config,
    health,
    settingsTab,
    loadSettings,
    loadPlugins,
    loadPluginMarketplace,
    loadMcp,
    loadLsp,
    loadSkills,
    loadAllPermissions,
    loadDiagnostics,
    loadLocalModels,
    loadExecutionBackends,
    loadTelegramStatus,
  ]);

  // The cursor is how much of the open session the user has seen. It follows the transcript while they
  // are on it, and stays where they left off when they come back to more.
  const awayRef = useRef({
    session: null as string | null,
    length: 0,
    arriving: true,
    behind: false,
    seen: new Map<string, number>(),
  });
  useEffect(() => {
    const away = awayRef.current;
    if (away.session !== selectedSessionId) {
      if (away.session && away.length > 0) away.seen.set(away.session, away.length);
      away.session = selectedSessionId;
      away.length = 0;
      away.arriving = true;
      away.behind = false;
      setAwaySummary(null);
      // `messagesLength` still counts the previous session here: offer nothing until this one's arrives.
      setAwaySummaryCursor(Number.MAX_SAFE_INTEGER);
      return;
    }
    if (!selectedSessionId || messagesLength === 0) return;
    away.length = messagesLength;
    if (away.arriving) {
      away.arriving = false;
      awayDigestRead.delete(selectedSessionId);
      const seen = away.seen.get(selectedSessionId) ?? messagesLength;
      away.behind = messagesLength > seen;
      setAwaySummaryCursor(Math.min(seen, messagesLength));
    } else {
      // Having fetched the digest, the user has caught up: follow the transcript again.
      if (awayDigestRead.delete(selectedSessionId)) away.behind = false;
      if (!away.behind) setAwaySummaryCursor(messagesLength);
    }
  }, [messagesLength, selectedSessionId, setAwaySummary, setAwaySummaryCursor]);

  useEffect(() => {
    setTerminalInput("");
    setTerminalLogs(null);
    setSelectedTerminalProcessId(null);
  }, [setSelectedTerminalProcessId, setTerminalInput, setTerminalLogs]);

  useEffect(() => {
    if (pane !== "terminal" || !config) return;
    void loadTerminalProcesses();
    return setVisibleInterval(() => {
      void loadTerminalProcesses();
    }, 1500);
  }, [config?.url, loadTerminalProcesses, pane, config]);

  useEffect(() => {
    if (pane !== "terminal" || !config || !selectedTerminalProcessId) return;
    void loadTerminalLogs(selectedTerminalProcessId);
    return setVisibleInterval(() => {
      void loadTerminalLogs(selectedTerminalProcessId);
    }, 1000);
  }, [config?.url, loadTerminalLogs, pane, selectedTerminalProcessId, config]);

  useEffect(() => {
    if (config && health && workspaceRoot.trim()) {
      void loadSettings();
      void (permissions ?? usePermissionsStore.getState()).loadWorkspaceTrust(config, workspaceRoot, setStatus);
    } else {
      (permissions ?? usePermissionsStore.getState()).resetWorkspaceTrust();
    }
  }, [config?.url, health?.ok, loadSettings, setStatus, workspaceRoot, config, health]);

  useEffect(() => {
    if (isTauriHost()) {
      void getSystemUsername()
        .then(setSystemUser)
        .catch(() => {});
    }
  }, [setSystemUser]);

  useEffect(() => {
    if (!workspaceRoot.trim() || !isTauriHost()) {
      setGitInfo(null);
      return;
    }
    void getGitBranches(workspaceRoot)
      .then((info) => setGitInfo(info.branches.length ? info : null))
      .catch(() => setGitInfo(null));
  }, [setGitInfo, workspaceRoot]);

  useEffect(() => {
    // Reset transient state whenever the selected session changes.
    void selectedSessionId;
    setSessionCostUsd(0);
    setContextPercent(0);
    setUsagePromptTokens(0);
    setUsageCompletionTokens(0);
    setUsageContextTokens(0);
    setCacheReadTokens(0);
    setUsageCacheCreationTokens(0);
    resetSubAgents();
    clearQueuedMessages?.();
    resetGoal();
    setPermissionModeState(null);
  }, [
    clearQueuedMessages,
    resetGoal,
    resetSubAgents,
    selectedSessionId,
    setCacheReadTokens,
    setContextPercent,
    setPermissionModeState,
    setSessionCostUsd,
    setUsageCacheCreationTokens,
    setUsageCompletionTokens,
    setUsageContextTokens,
    setUsagePromptTokens,
  ]);

  const modeReads = useSyncExternalStore(
    subscribePermissionModeReads,
    permissionModeReadVersion,
    permissionModeReadVersion,
  );
  // Read when a chat opens, when a turn starts or ends, and when the daemon may have changed the mode.
  useEffect(() => {
    if (!config || !selectedSessionId) return;
    let cancelled = false;
    const current = watchPermissionModeWrites(selectedSessionId);
    void listSessions(config)
      .then((rows) => {
        const mode = rows.find((row) => row.id === selectedSessionId)?.permissionMode;
        // A pick made or still on its way stays.
        if (!cancelled && mode && current()) setPermissionModeState(mode);
      })
      .catch((err) => {
        if (!cancelled) setStatus(messageOf(err, "Permission mode could not be read"));
      });
    return () => {
      cancelled = true;
    };
  }, [config?.url, config?.token, selectedSessionId, setPermissionModeState, isWorking, modeReads]);

  const anyMenuOpen = showRunMenu || showWorkspaceMenu || showBranchMenu;
  const closeMenus = () => {
    setShowRunMenu(false);
    setShowWorkspaceMenu(false);
    setShowBranchMenu(false);
  };

  // Escape closes the run / workspace / branch menus (RightKit useDismiss; it
  // stops the key so the interrupt below does not also fire). A press inside any
  // `[data-composer-menu]` zone is not outside.
  useDismiss(closeMenus, {
    enabled: anyMenuOpen,
    outside: "mousedown",
    isInside: (target) => (target instanceof Element ? target : target.parentElement)?.closest("[data-composer-menu]") != null,
  });

  useEffect(
    () =>
      registerShortcut({
        id: "app.toggle_palette_alt",
        // Old matching: Ctrl or Meta (either, or both), no Shift, no Alt; no composing or defaultPrevented
        // guard. The run guard restores the Shift/Alt exclusion (reported unhandled, no preventDefault).
        chord: "ctrlormeta+p",
        label: "Toggle command palette",
        hidden: true,
        ignoreExtraModifiers: true,
        allowComposing: true,
        allowDefaultPrevented: true,
        run: (event) => {
          if (event.shiftKey || event.altKey) return false;
          setPaletteOpen((value) => !value);
          return true;
        },
      }),
    [setPaletteOpen],
  );

  // Escape interrupts a running turn. It is the lowest-priority Escape owner, so menus, cards and
  // overlays that own the same press go first.
  useEscapeOwner(
    shouldInterruptOnEscape({ key: "Escape", isWorking, pendingApproval, pendingQuestion }),
    () => {
      void interrupt();
    },
    { priority: -1 },
  );
}
