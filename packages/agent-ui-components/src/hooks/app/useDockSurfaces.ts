import { useCallback, useEffect, useState } from "react";
import {
  projectLayoutOrDefault,
  useLayoutStore,
  type DockSurface,
  type LayoutPane,
  type RightPanelTab,
} from "@rightkit/agent-ui-core/state/layoutStore";
import { dockPresentation, maximizeToggled } from "../../lib/shellLayout.js";
import { useSidePanelStore } from "@rightkit/agent-ui-core/state/sidePanelStore";

function rightPanelSurface(tab: RightPanelTab): Exclude<DockSurface, "terminal" | "diagnostics"> {
  return tab === "background-tasks" ? "agents" : tab;
}

function rightPanelTabForSurface(
  surface: Exclude<DockSurface, "terminal" | "diagnostics">,
): RightPanelTab {
  return surface === "agents" ? "background-tasks" : surface;
}

/**
 * Which dock surfaces a project has open (right panel, terminal dock, session rail) and the moves
 * between them.
 */
export function useDockSurfaces(currentProjectId: string) {
  const closeSidePanel = useSidePanelStore((s) => s.setOpen);
  const projectLayout = useLayoutStore((s) =>
    projectLayoutOrDefault(s.byProject, currentProjectId),
  );
  const visibleSurfaces = projectLayout.visible;
  const rightPanelSurfaces = visibleSurfaces.filter(
    (surface) => surface !== "terminal" && surface !== "diagnostics",
  );
  const preferredRightSurface = rightPanelSurface(projectLayout.rightTab);
  const activeRightSurface = rightPanelSurfaces.includes(preferredRightSurface)
    ? preferredRightSurface
    : rightPanelSurfaces.at(-1);
  const layoutSetVisible = useLayoutStore((s) => s.setVisible);
  const toggleRightPanel = useLayoutStore((s) => s.toggleRightPanel);
  const layoutSetRightTab = useLayoutStore((s) => s.setRightTab);
  const layoutSetSize = useLayoutStore((s) => s.setSize);
  const layoutSetMaximized = useLayoutStore((s) => s.setMaximized);
  const maximizedPane = projectLayout.maximized;
  const effectiveRightPanelTab = activeRightSurface
    ? rightPanelTabForSurface(activeRightSurface)
    : projectLayout.rightTab;
  const showRightPanel = rightPanelSurfaces.length > 0 && maximizedPane !== "terminal";
  const terminalDockOpen = visibleSurfaces.includes("terminal") && maximizedPane !== "right";
  const openSurface = useCallback(
    (surface: DockSurface, tab: RightPanelTab) => {
      const state = useLayoutStore.getState();
      const current = projectLayoutOrDefault(state.byProject, currentProjectId);
      const visible = current.visible;
      layoutSetVisible(
        currentProjectId,
        visible.includes(surface) ? visible : [...visible, surface],
      );
      layoutSetRightTab(currentProjectId, tab);
      closeSidePanel(true);
    },
    [closeSidePanel, currentProjectId, layoutSetRightTab, layoutSetVisible],
  );
  const openReview = useCallback(() => openSurface("review", "review"), [openSurface]);
  const openTerminalDock = useCallback(() => {
    const state = useLayoutStore.getState();
    const current = projectLayoutOrDefault(state.byProject, currentProjectId);
    const visible = current.visible;
    layoutSetVisible(
      currentProjectId,
      visible.includes("terminal") ? visible : [...visible, "terminal"],
    );
  }, [currentProjectId, layoutSetVisible]);
  const closeTerminalDock = useCallback(() => {
    const visible = useLayoutStore.getState().byProject[currentProjectId]?.visible ?? [];
    layoutSetVisible(
      currentProjectId,
      visible.filter((surface) => surface !== "terminal"),
    );
    layoutSetMaximized(currentProjectId, null);
  }, [currentProjectId, layoutSetMaximized, layoutSetVisible]);
  const toggleTerminalDock = useCallback(() => {
    if (terminalDockOpen) closeTerminalDock();
    else openTerminalDock();
  }, [closeTerminalDock, openTerminalDock, terminalDockOpen]);
  const closeRightPanel = useCallback(() => {
    const surface = rightPanelSurface(effectiveRightPanelTab);
    const state = useLayoutStore.getState();
    const visible = projectLayoutOrDefault(state.byProject, currentProjectId).visible;
    const remaining = visible.filter((candidate) => candidate !== surface);
    layoutSetVisible(currentProjectId, remaining);
    layoutSetMaximized(currentProjectId, null);
    const remainingRight = [...remaining]
      .reverse()
      .find((candidate) => candidate !== "terminal" && candidate !== "diagnostics");
    if (remainingRight) {
      const tab = rightPanelTabForSurface(remainingRight);
      layoutSetRightTab(currentProjectId, tab);
      closeSidePanel(true);
    } else {
      closeSidePanel(false);
    }
  }, [
    closeSidePanel,
    currentProjectId,
    effectiveRightPanelTab,
    layoutSetMaximized,
    layoutSetRightTab,
    layoutSetVisible,
  ]);
  const toggleUtilityPanel = useCallback(() => {
    if (showRightPanel) {
      closeRightPanel();
      return;
    }
    openSurface(rightPanelSurface(effectiveRightPanelTab), effectiveRightPanelTab);
  }, [closeRightPanel, effectiveRightPanelTab, openSurface, showRightPanel]);
  const [railChoice, setRailChoice] = useState<Record<string, "open" | "folded">>({});
  const railOpen =
    (railChoice[currentProjectId] ?? "folded") === "open";
  useEffect(() => {
    if (!showRightPanel) return;
    setRailChoice((choice) => {
      if (choice[currentProjectId] !== "open") return choice;
      const { [currentProjectId]: _released, ...rest } = choice;
      return rest;
    });
  }, [currentProjectId, showRightPanel]);
  const { activeToolPanel, agentsPanelOpen, railShown } = dockPresentation({
    showRightPanel,
    rightTab: effectiveRightPanelTab,
    railOpen,
  });
  const toggleMaximized = (pane: LayoutPane) =>
    layoutSetMaximized(currentProjectId, maximizeToggled(maximizedPane, pane));
  const foldRail = () =>
    setRailChoice((choice) => ({ ...choice, [currentProjectId]: "folded" }));
  /** The header's rail button: an open rail folds; otherwise the right panel makes way for it. */
  const toggleRail = () => {
    const open = railShown;
    if (showRightPanel) closeRightPanel();
    setRailChoice((choice) => ({ ...choice, [currentProjectId]: open ? "folded" : "open" }));
  };
  return {
    projectLayout,
    maximizedPane,
    effectiveRightPanelTab,
    showRightPanel,
    terminalDockOpen,
    layoutSetSize,
    layoutSetMaximized,
    toggleRightPanel,
    openSurface,
    openReview,
    openTerminalDock,
    closeTerminalDock,
    toggleTerminalDock,
    closeRightPanel,
    toggleUtilityPanel,
    railOpen,
    railShown,
    activeToolPanel,
    agentsPanelOpen,
    toggleMaximized,
    setRailChoice,
    foldRail,
    toggleRail,
  };
}
