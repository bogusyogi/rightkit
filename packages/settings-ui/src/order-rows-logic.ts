// The rules of rows the user puts in order: the swap of one row with its neighbour, the order the rows show in, and the rule
// that a group keeps at least one switch on. The host owns the commands, the stored order and every word.

/** `ids` with `id` swapped `by` places; null when that would leave the list. */
export function movedId(ids: readonly string[], id: string, by: number): string[] | null {
  const next = [...ids];
  const i = next.indexOf(id);
  const j = i + by;
  if (i < 0 || j < 0 || j >= next.length) return null;
  [next[i], next[j]] = [next[j], next[i]];
  return next;
}

/** The rows in the order the host stored them. */
export function sortedByOrder<T extends { order: number }>(items: readonly T[]): T[] {
  return [...items].sort((a, b) => a.order - b.order);
}

/** How many rows are switched on. */
export function connectedCount(items: readonly { connected: boolean }[]): number {
  return items.filter((g) => g.connected).length;
}

/** Whether a row's switch is locked: it is on and it is the last one on. */
export function keepsOneOn(connected: boolean, on: number): boolean {
  return connected && on <= 1;
}
