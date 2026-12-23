/** The part of a list shown while collapsed, how many that leaves out, and whether a toggle makes sense. Pure. */
export function collapseList<T>(items: readonly T[], expanded: boolean, limit = 5): { shown: readonly T[]; hidden: number; canToggle: boolean } {
  return {
    shown: expanded ? items : items.slice(0, limit),
    hidden: Math.max(0, items.length - limit),
    canToggle: items.length > limit,
  };
}
