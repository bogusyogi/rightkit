import type { StepKind, StepsByCall } from "./stepBuckets.js";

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
