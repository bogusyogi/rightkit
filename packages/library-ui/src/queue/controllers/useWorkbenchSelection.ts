import { useCallback, useEffect, useMemo, useState } from "react";
import type { JobInfo } from "../contract.js";
import { selectWorkbenchJobId } from "../lib/workbench.js";

/** Which job a workbench previews: auto-select, explicit close and new completions. */
export function useWorkbenchSelection(jobs: JobInfo[]) {
  const [selectedId, setSelectedId] = useState<string | null>(null);
  // When the user explicitly closes the preview we stop auto-reselecting, so
  // the workbench can return to the empty "No source selected" state.
  const [closed, setClosed] = useState(false);
  // Track the set of completed job ids so we can re-enable auto-select when
  // a new job finishes (otherwise the closed flag is permanent).
  const [doneIds, setDoneIds] = useState<Set<string>>(
    () => new Set(jobs.filter((j) => j.stage === "done").map((j) => j.id)),
  );
  // When a new job reaches "done", re-enable auto-select so the workbench
  // shows it immediately — even if the user had previously closed the preview.
  useEffect(() => {
    const currentDone = new Set(jobs.filter((j) => j.stage === "done").map((j) => j.id));
    const hasNew = [...currentDone].some((id) => !doneIds.has(id));
    if (hasNew) {
      setClosed(false);
      setDoneIds(currentDone);
    } else if (currentDone.size !== doneIds.size) {
      setDoneIds(currentDone);
    }
  }, [jobs, doneIds]);

  const nextSelectedId = useMemo(() => {
    if (closed) {
      // Keep a still-valid selection, but never auto-pick a fresh one.
      return selectedId && jobs.some((job) => job.id === selectedId) ? selectedId : null;
    }
    return selectWorkbenchJobId(jobs, selectedId);
  }, [jobs, selectedId, closed]);
  const selectedJob = jobs.find((job) => job.id === selectedId) ?? null;

  useEffect(() => {
    setSelectedId(nextSelectedId);
  }, [nextSelectedId]);

  const selectJob = useCallback((id: string) => {
    setClosed(false);
    setSelectedId(id);
  }, []);

  const closePreview = useCallback(() => {
    setClosed(true);
    setSelectedId(null);
  }, []);

  return { selectedId, selectedJob, selectJob, closePreview };
}
