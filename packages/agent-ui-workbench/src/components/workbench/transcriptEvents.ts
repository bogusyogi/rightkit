import type { ProtocolEvent } from "@rightkit/agent-ui-core/lib/types";

export function sortEventsBySeq<T extends { seq: number }>(events: readonly T[]): T[] {
  return [...events].sort((a, b) => a.seq - b.seq);
}

export function withdrawnToolCallIds(events: readonly ProtocolEvent[]): Set<string> {
  const withdrawn = new Set<string>();
  for (const event of events) {
    if (event.$kind === "toolApprovalResolved" && event.reason === "cancelled") {
      withdrawn.add(event.toolCallId);
    }
  }
  return withdrawn;
}

/** Pairs each item with how many earlier items share its key. */
export function withOccurrenceIndex<T>(
  items: readonly T[],
  keyOf: (item: T) => string,
): Array<{ item: T; occurrence: number }> {
  const occurrences = new Map<string, number>();
  return items.map((item) => {
    const key = keyOf(item);
    const occurrence = occurrences.get(key) ?? 0;
    occurrences.set(key, occurrence + 1);
    return { item, occurrence };
  });
}
