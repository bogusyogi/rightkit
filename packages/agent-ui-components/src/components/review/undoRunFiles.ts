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

export interface UndoRunNoticeWording {
  unavailable: string;
  nothing: string;
  reverted: (reverted: number) => string;
  partly: (reverted: number, failed: number) => string;
}

/** What to tell the user after an undo, and how serious it is. */
export function undoRunNotice(
  outcome: UndoRunFilesOutcome,
  wording: UndoRunNoticeWording,
): { message: string; tone: "error" | "info" | "success" } {
  if (outcome.status === "unavailable") return { message: wording.unavailable, tone: "error" };
  if (outcome.status === "nothing") return { message: wording.nothing, tone: "info" };
  return outcome.failed === 0
    ? { message: wording.reverted(outcome.reverted), tone: "success" }
    : { message: wording.partly(outcome.reverted, outcome.failed), tone: "error" };
}

/** Undo those files and tell the user what happened, through the host's notifier. */
export async function reportUndoRunFiles(
  config: Parameters<typeof undoRunFiles>[0],
  workspaceRoot: Parameters<typeof undoRunFiles>[1],
  files: Parameters<typeof undoRunFiles>[2],
  wording: UndoRunNoticeWording,
  notify: (message: string, tone: "error" | "info" | "success") => void,
): Promise<void> {
  const notice = undoRunNotice(await undoRunFiles(config, workspaceRoot, files), wording);
  notify(notice.message, notice.tone);
}
