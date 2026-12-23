import type { MenuItem } from "@rightkit/react-shell/react";

export interface GroupedMenuEntry<K extends string, G extends string> {
  key: K;
  label: string;
  group: G;
  danger?: boolean;
}

// Builds ContextMenu items from grouped entries; the first entry of each group after the
// first group starts a separator.
export function groupedMenuItems<K extends string, G extends string>(
  entries: readonly GroupedMenuEntry<K, G>[],
  groups: readonly G[],
  onSelect: (key: K) => void,
): MenuItem[] {
  return entries.map((item) => ({
    id: item.key,
    label: item.label,
    danger: item.danger,
    separatorBefore:
      groups.indexOf(item.group) > 0 &&
      entries.find((other) => other.group === item.group) === item,
    run: () => onSelect(item.key),
  }));
}
