import { useSidePanelStore } from "@rightkit/agent-ui-core/state/sidePanelStore";
import { projectLayoutOrDefault, useLayoutStore } from "@rightkit/agent-ui-core/state/layoutStore";

/** Returns a function that shows a right-panel tab for the project and opens the side panel. */
export function useOpenRightPanel(workspaceRoot: string): (tab: "review" | "delivery") => void {
  const setSidePanelOpen = useSidePanelStore((state) => state.setOpen);
  return (tab) => {
    const projectId = workspaceRoot.trim() || "default";
    const layout = useLayoutStore.getState();
    const visible = projectLayoutOrDefault(layout.byProject, projectId).visible;
    layout.setVisible(projectId, visible.includes(tab) ? visible : [...visible, tab]);
    layout.setRightTab(projectId, tab);
    setSidePanelOpen(true);
  };
}
