/** Flips the paused flag of one trigger; an absent trigger list stays absent. */
export function toggleTriggerPaused<T extends { id: string; paused?: boolean }>(
  triggers: T[] | undefined,
  triggerId: string,
): T[] | undefined {
  return triggers?.map((item) => (item.id === triggerId ? { ...item, paused: !item.paused } : item));
}

/** Drops one trigger from the list; an absent trigger list stays absent. */
export function removeTrigger<T extends { id: string }>(
  triggers: T[] | undefined,
  triggerId: string,
): T[] | undefined {
  return triggers?.filter((item) => item.id !== triggerId);
}
