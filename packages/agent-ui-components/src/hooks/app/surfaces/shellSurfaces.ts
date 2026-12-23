// Shell surfaces — header, sidebar, and workspace-trust prop assembly.
// Pure forwarding into the lib/appSurfaceProps builders; no effects.

import { sessionDisplayTitle } from "@rightkit/agent-ui-core/lib/sessionTitle";
import {
  buildHeaderProps,
  buildSidebarProps,
  buildTrustGateProps,
} from "../../../lib/appSurfaceProps/index.js";
import { buildSessionActions, type SessionActions } from "./sessionActions.js";
import type { DaemonConfig } from "@rightkit/agent-ui-core/lib/types";
import type WorkspaceTrustGate from "@rightkit/agent-ui-core/components/app/WorkspaceTrustGate";
import type { AppSurfaceInputs } from "./types.js";
import type { RuntimeTab } from "@rightkit/agent-ui-workbench/components/RuntimePane";

export interface ShellSurfaces {
  headerProps: ReturnType<typeof buildHeaderProps>;
  sidebarProps: ReturnType<typeof buildSidebarProps>;
  trustGateProps: Parameters<typeof WorkspaceTrustGate>[0] | null;
  sessionActions: SessionActions;
}

export function buildShellSurfaces<Runtime extends RuntimeTab, Settings extends string>(
  a: AppSurfaceInputs<Runtime, Settings>,
): ShellSurfaces {
  const {
    pane,
    selected,
    workspaceRoot,
    engineReady,
    status,
    health,
    messages,
    isWorking,
    compact,
    sidebarSessions,
    config,
    enabledModelOptions,
    execution,
    newSessionControls,
    sessionSearch,
    sessionSearchPending,
    sessionSearchSnippets,
    setSelectedId,
    setPane,
    deleteSessionById,
    newSession,
    setNewSessionControls,
    setSessionSearch,
    setStatus,
    permissions,
  } = a;

  const headerProps = buildHeaderProps({
    pane,
    selectedTitle: selected ? sessionDisplayTitle(selected) : null,
    selectedWorkspaceRoot: selected?.workspaceRoot ?? null,
    workspaceRoot,
    engineReady,
    status,
    health,
    selectedId: selected?.id ?? null,
    messagesLength: messages.length,
    isWorking,
    onCompact: () => void compact(),
  });

  const sessionActions = buildSessionActions(a);

  const sidebarProps = buildSidebarProps({
    sessions: sidebarSessions,
    selectedId: selected?.id ?? null,
    workspaceRoot,
    config,
    modelOptions: enabledModelOptions,
    execution: {
      backendRegistry: execution.backendRegistry,
      workspaces: execution.workspaces,
      workspacePending: execution.workspacePending,
      createWorkspace: (
        config: DaemonConfig | null,
        workspaceRoot: string,
        backendId: string,
        name: string,
        setStatus: (value: string) => void,
        onCreated: (workspaceId: string) => void,
      ) => execution.createWorkspace(config, workspaceRoot, backendId, name, setStatus, onCreated),
    },
    newSessionControls,
    search: sessionSearch,
    searchPending: sessionSearchPending,
    searchSnippets: sessionSearchSnippets,
    onSelect: (id: string) => {
      setSelectedId(id);
      setPane("session");
    },
    onDelete: (id: string) => void deleteSessionById(id),
    onArchive: (id: string) => {
      const row = sidebarSessions.find((session) => session.id === id);
      sessionActions.archiveSession(id, row ? sessionDisplayTitle(row) : id);
    },
    onNewSession: (driverKind) => void newSession(undefined, [], driverKind),
    onForkCurrentSession: sessionActions.forkSelectedSession,
    onNewSessionControls: setNewSessionControls,
    onSearch: setSessionSearch,
    setStatus,
  });

  const workspaceTrustRequiresDecision = Boolean(permissions.workspaceTrust?.requiresTrust);

  const trustGateProps: Parameters<typeof WorkspaceTrustGate>[0] | null =
    workspaceRoot.trim() && workspaceTrustRequiresDecision && permissions.workspaceTrust
      ? buildTrustGateProps({
          workspaceRoot,
          trust: permissions.workspaceTrust,
          pending: permissions.workspaceTrustPending,
          onSetWorkspaceTrust: (trust) =>
            void permissions.applyWorkspaceTrust(config, workspaceRoot, trust, setStatus),
        })
      : null;

  return { headerProps, sidebarProps, trustGateProps, sessionActions };
}
