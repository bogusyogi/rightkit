import { useRunChangesState } from "./useRunChangesState.js";
import { projectLayoutOrDefault, useLayoutStore } from "@rightkit/agent-ui-core/state/layoutStore";
import { useSidePanelStore } from "@rightkit/agent-ui-core/state/sidePanelStore";
import { useWorkspaceStore } from "@rightkit/agent-ui-core/state/workspaceStore";

/** The run's changed files with line totals, and the action that opens them in the side panel. */
export function useEditedFiles() {
  const state = useRunChangesState();
  const entries = state.inventory?.entries ?? [];
  const additions = entries.reduce((total, entry) => total + entry.additions, 0);
  const deletions = entries.reduce((total, entry) => total + entry.deletions, 0);

  function openReview() {
    const projectId = useWorkspaceStore.getState().workspaceRoot.trim() || "default";
    const layout = useLayoutStore.getState();
    const visible = projectLayoutOrDefault(layout.byProject, projectId).visible;
    layout.setVisible(projectId, visible.includes("files") ? visible : [...visible, "files"]);
    layout.setRightTab(projectId, "files");
    useSidePanelStore.getState().setOpen(true);
  }

  return { entries, additions, deletions, openReview };
}
