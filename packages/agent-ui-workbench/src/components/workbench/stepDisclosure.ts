import { useState } from "react";
import { visibleToolCallNames } from "@rightkit/agent-ui-core/lib/transcriptGroups";
import type { TranscriptGroup } from "@rightkit/agent-ui-core/lib/transcriptGroups";
import { bucketSteps, formatStepDuration, type StepBucketData, type StepKind, type StepsByCall } from "./stepBuckets.js";

export function toggleStepKind(current: ReadonlySet<StepKind>, kind: StepKind): Set<StepKind> {
  const next = new Set(current);
  if (!next.delete(kind)) next.add(kind);
  return next;
}

/** Opens every kind when none is open; closes all of them otherwise. */
export function toggleAllStepKinds(
  current: ReadonlySet<StepKind>,
  kinds: readonly StepKind[],
): Set<StepKind> {
  return current.size > 0 ? new Set() : new Set(kinds);
}

export function totalStepDurationMs(
  calls: ReadonlyArray<{ id: string }>,
  steps?: StepsByCall,
): number {
  let total = 0;
  for (const call of calls) total += steps?.get(call.id)?.durationMs ?? 0;
  return total;
}

/** A processing group's buckets, its step and failure totals, and the time it took (null when unknown). */
export function summarizeSteps(
  group: Extract<TranscriptGroup, { kind: "assistant:processing" }>,
  steps?: StepsByCall,
) {
  const buckets = bucketSteps(group, steps);
  return {
    buckets,
    toolCount: Math.max(group.toolCalls.length, group.toolResults.length),
    failedTotal: buckets.reduce((total, bucket) => total + bucket.failed, 0),
    duration: formatStepDuration(totalStepDurationMs(group.toolCalls, steps)),
  };
}

/** What a bucket counts: distinct files for edits, when they are named, and steps otherwise. */
export function stepBucketQuantity(bucket: Pick<StepBucketData, "kind" | "count" | "editedFiles">): number {
  return bucket.kind === "edit" ? bucket.editedFiles || bucket.count : bucket.count;
}

/** The engine's label for a call, else its visible tool name, else the host's words for a hidden one. */
export function stepCallLabel(
  call: Parameters<typeof visibleToolCallNames>[0][number] & { id: string },
  steps: StepsByCall | undefined,
  density: Parameters<typeof visibleToolCallNames>[1],
  hidden: string,
): string {
  return steps?.get(call.id)?.label ?? (visibleToolCallNames([call], density)[0] || hidden);
}

/** Which step kinds of a processing group are open, and the buckets that are. */
export function useStepDisclosure<Bucket extends { kind: StepKind }>(buckets: readonly Bucket[]) {
  const [open, setOpen] = useState<ReadonlySet<StepKind>>(new Set());
  return {
    open,
    openBuckets: buckets.filter((bucket) => open.has(bucket.kind)),
    toggle: (kind: StepKind) => setOpen((current) => toggleStepKind(current, kind)),
    toggleAll: () => setOpen((current) => toggleAllStepKinds(current, buckets.map((bucket) => bucket.kind))),
  };
}
