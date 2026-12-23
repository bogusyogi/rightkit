import { useMemo, useState } from "react";
import type { JobInfo, Kind } from "../contract.js";
import { categoryForKind } from "../lib/jobDisplay.js";
import { countQueueChips, isRunningStage } from "../lib/queueView.js";

export type QueueFilterKey = "all" | "running" | "ready" | "needs";
export type QueueCategoryFilter = "all" | "media" | "social" | "document" | "web";

/** Status, category and kind filters of a queue board, with the visible and grouped rows. */
export function useQueueBoardFilter(jobs: JobInfo[]) {
  const [filter, setFilter] = useState<QueueFilterKey>("all");
  const [kindFilter, setKindFilter] = useState<Kind | "all">("all");
  const [catFilter, setCatFilter] = useState<QueueCategoryFilter>("all");

  // One pass over the jobs for every chip count (issue #224).
  const counts = useMemo(() => countQueueChips(jobs), [jobs]);
  const selectKind = (kind: Kind) => {
    setCatFilter("all");
    setKindFilter((current) => (current === kind ? "all" : kind));
  };

  const visible = useMemo(() => {
    let result = jobs;
    if (filter === "running") result = result.filter(isRunningStage);
    if (filter === "ready") result = result.filter((j) => j.stage === "done");
    if (filter === "needs") result = result.filter((j) => Boolean(j.needs_auth));
    if (catFilter !== "all") result = result.filter((j) => categoryForKind(j.kind) === catFilter);
    if (kindFilter !== "all") result = result.filter((j) => j.kind === kindFilter);
    return result;
  }, [jobs, filter, kindFilter, catFilter]);

  const grouped = useMemo(() => {
    if (kindFilter !== "all" || catFilter !== "all") return null;
    const byCat: Record<string, JobInfo[]> = {};
    for (const job of visible) {
      const cat = categoryForKind(job.kind);
      byCat[cat] ??= [];
      byCat[cat].push(job);
    }
    return Object.entries(byCat);
  }, [visible, kindFilter, catFilter]);

  return {
    filter,
    setFilter,
    kindFilter,
    setKindFilter,
    catFilter,
    setCatFilter,
    counts,
    selectKind,
    visible,
    grouped,
  };
}
