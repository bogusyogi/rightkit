import {
  projectLayoutOrDefault,
  useLayoutStore,
  type DockSurface,
  type RightPanelTab,
} from "@rightkit/agent-ui-core/state/layoutStore";

/** The layout store key for a workspace root; an unset root shares the "default" layout. */
export function layoutProjectId(workspaceRoot: string): string {
  return workspaceRoot.trim() || "default";
}

/** Keep a stored or dragged dock size inside the host's limits. */
export function clampDockSize(size: number, limits: { min: number; max: number }): number {
  return Math.min(limits.max, Math.max(limits.min, size));
}

/** What the shell shows for the current session. */
export function sessionShellState({
  pane,
  messageCount,
  isWorking,
  hasSelection,
  hasHeaderSelection,
  headerMessageCount,
  onboarding,
}: {
  pane: string;
  messageCount: number;
  isWorking: boolean;
  hasSelection: boolean;
  hasHeaderSelection: boolean;
  headerMessageCount: number;
  onboarding: boolean;
}) {
  return {
    fresh: pane === "session" && messageCount === 0 && !isWorking,
    canCompact: hasHeaderSelection && headerMessageCount > 0 && !isWorking,
    showSessionRail: hasSelection && !onboarding,
  };
}

/**
 * What the header shows as pressed, and whether the session rail has its place: an open right panel
 * takes the rail's, and the agents panel has a button of its own.
 */
export function dockPresentation<Tab extends string>({
  showRightPanel,
  rightTab,
  railOpen,
}: {
  showRightPanel: boolean;
  rightTab: Tab;
  railOpen: boolean;
}) {
  const agents = rightTab === "background-tasks";
  return {
    activeToolPanel: showRightPanel && !agents ? (rightTab as Exclude<Tab, "background-tasks">) : null,
    agentsPanelOpen: showRightPanel && agents,
    railShown: railOpen && !showRightPanel,
  };
}

/** The header's tools give way to first-run setup and to a maximized pane. */
export function headerToolsShown(onboarding: boolean, maximizedPane: string | null | undefined): boolean {
  return !onboarding && !maximizedPane;
}

/** Maximizing the maximized pane restores it. */
export function maximizeToggled<Pane extends string>(current: Pane | null | undefined, pane: Pane): Pane | null {
  return current === pane ? null : pane;
}

export function relativeWorkspacePath(path: string, workspaceRoot: string): string {
  const normalizedPath = path.replaceAll("\\", "/");
  const normalizedRoot = workspaceRoot.replaceAll("\\", "/").replace(/\/+$/, "");
  return normalizedPath.startsWith(`${normalizedRoot}/`)
    ? normalizedPath.slice(normalizedRoot.length + 1)
    : normalizedPath.replace(/^\/+/, "");
}

export async function copyPath(path: string): Promise<void> {
  try {
    await navigator.clipboard?.writeText(path);
  } catch {
    // A clipboard denial must not make a file row non-interactive.
  }
}

/** Bring the dock surface a command named into view in a project's layout. */
export function openUtilityTarget(
  projectId: string,
  target: DockSurface | RightPanelTab | "reset-layout" | "maximize-utilities" | "maximize-terminal",
  {
    setSidePanelOpen,
    setRightPanelTab,
  }: {
    setSidePanelOpen: (open: boolean) => void;
    setRightPanelTab?: (tab: RightPanelTab) => void;
  },
): void {
  const layout = useLayoutStore.getState();
  if (target === "reset-layout") {
    layout.resetToDefault(projectId);
    setRightPanelTab?.("files");
    setSidePanelOpen(true);
    return;
  }
  if (target === "maximize-utilities") {
    layout.setMaximized(projectId, "right");
    setSidePanelOpen(true);
    return;
  }
  const visible = projectLayoutOrDefault(layout.byProject, projectId).visible;
  if (target === "maximize-terminal") {
    layout.setVisible(projectId, visible.includes("terminal") ? visible : [...visible, "terminal"]);
    layout.setMaximized(projectId, "terminal");
    return;
  }
  const surface = (target === "background-tasks" ? "agents" : target) as DockSurface;
  layout.setVisible(projectId, visible.includes(surface) ? visible : [...visible, surface]);
  if (target === "terminal") return;
  const tab = target as RightPanelTab;
  layout.setRightTab(projectId, tab);
  setRightPanelTab?.(tab);
  setSidePanelOpen(true);
}

/** The terminal tool follows the terminal dock; every other tool follows the open right panel. */
export function titleBarToolPressed(id: string, activePanel: string | null, terminalOpen: boolean): boolean {
  return id === "terminal" ? terminalOpen : activePanel === id;
}

export function activateTitleBarTool<Panel extends string>(
  id: Panel | "terminal",
  actions: { toggleTerminal: () => void; togglePanel: (panel: Panel) => void },
): void {
  if (id === "terminal") actions.toggleTerminal();
  else actions.togglePanel(id as Panel);
}

/** Moves to a workspace, then starts a session there with the host's chosen driver. */
export function startSessionInWorkspace<Driver>(
  path: string,
  host: {
    setWorkspace: (path: string) => void;
    newSession: (driverKind: Driver) => void;
    driverKind: Driver;
  },
): void {
  host.setWorkspace(path);
  host.newSession(host.driverKind);
}
