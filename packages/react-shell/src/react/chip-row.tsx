import { Fragment, type ReactNode } from "react";
import { collapseList } from "../collapse-list.js";

export interface ChipRowLabels {
  less: string;
  more(hidden: number): string;
}

export interface ChipRowProps<T> {
  items: readonly T[];
  expanded: boolean;
  onToggleExpanded(): void;
  keyOf(item: T): string;
  renderItem(item: T): ReactNode;
  labels: ChipRowLabels;
  /** How many show while collapsed. Default 5. */
  limit?: number;
  className?: string;
  toggleClassName?: string;
}

/** A row of chips that collapses past `limit`, with one toggle for the rest. */
export function ChipRow<T>({
  items,
  expanded,
  onToggleExpanded,
  keyOf,
  renderItem,
  labels,
  limit,
  className = "rk-chip-row",
  toggleClassName = "rk-chip-row__toggle",
}: ChipRowProps<T>) {
  const { shown, hidden, canToggle } = collapseList(items, expanded, limit);
  return (
    <div className={className}>
      {shown.map((item) => (
        <Fragment key={keyOf(item)}>{renderItem(item)}</Fragment>
      ))}
      {canToggle ? (
        <button type="button" onClick={onToggleExpanded} className={toggleClassName}>
          {expanded ? labels.less : labels.more(hidden)}
        </button>
      ) : null}
    </div>
  );
}
