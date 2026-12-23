import { undoRunChange } from "./runChangesClient.js";
import { dispatch, getRunChangesStateSnapshot } from "./useRunChangesState.js";

export type UndoRunFilesOutcome =
  | { status: "unavailable" }
  | { status: "nothing" }
  | { status: "done"; reverted: number; failed: number };

/** Undo the latest run's recorded changes to these files, recording conflicts in the review store. */
export async function undoRunFiles(
  config: Parameters<typeof undoRunChange>[0] | null | undefined,
  workspaceRoot: string | null | undefined,
  files: ReadonlyArray<{ filePath: string }>,
): Promise<UndoRunFilesOutcome> {
  const state = getRunChangesStateSnapshot();
  if (!config || !workspaceRoot || !state.summary || !state.inventory) {
    return { status: "unavailable" };
  }
  const wanted = new Set(files.map((file) => file.filePath));
  const entries = state.inventory.entries.filter(
    (entry) => wanted.has(entry.path) && state.stages.get(entry.mutationId) !== "reverted",
  );
  if (entries.length === 0) return { status: "nothing" };
  let reverted = 0;
  let failed = 0;
  for (const entry of entries) {
    try {
      const response = await undoRunChange(config, {
        runId: state.summary.runId,
        workspaceRoot,
        mutationId: entry.mutationId,
        observedFingerprint: entry.fingerprint,
      });
      if (!response.applied) {
        failed += 1;
        dispatch({
          type: "undoConflict/set",
          mutationId: entry.mutationId,
          message: response.conflictReason ?? "fingerprint conflict",
        });
        continue;
      }
      reverted += 1;
      dispatch({ type: "undoConflict/clear", mutationId: entry.mutationId });
      dispatch({ type: "stage/set", mutationId: entry.mutationId, stage: "reverted" });
    } catch (error) {
      failed += 1;
      dispatch({
        type: "undoConflict/set",
        mutationId: entry.mutationId,
        message: error instanceof Error ? error.message : "undo failed",
      });
    }
  }
  return { status: "done", reverted, failed };
}
