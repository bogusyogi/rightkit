import { useMemo, useState } from "react";
import type { SessionRow } from "@rightkit/agent-ui-core/lib/types";

export interface VirtualSessionDividerRow {
  key: string;
  kind: "divider";
  label: string;
  title?: string;
  waiting?: number;
  collapsed?: boolean;
  onToggle?: () => void;
  onNew?: () => void;
}

export interface VirtualSessionMoreRow {
  key: string;
  kind: "more";
  label: string;
  onShow: () => void;
}

export interface VirtualSessionEntryRow {
  key?: string;
  kind: "session";
  branchStem?: string;
  description?: string;
  nested?: boolean;
  session: SessionRow;
}

export type VirtualSessionListRow = VirtualSessionDividerRow | VirtualSessionEntryRow | VirtualSessionMoreRow;

export interface SessionListGroup {
  key: string;
  name: string;
  path: string;
  rows: ReadonlyArray<{ session: SessionRow; nested: boolean }>;
}

export function sessionListRowKey(row: VirtualSessionListRow) {
  if (row.kind !== "session") return `${row.kind}:${row.key}`;
  return `session:${row.key ?? row.session.id}`;
}

function toggled(current: ReadonlySet<string>, key: string): ReadonlySet<string> {
  const next = new Set(current);
  if (!next.delete(key)) next.add(key);
  return next;
}

export function useProjectSessionRows({
  groups,
  waitingSet,
  selectedId,
  showEverything,
  limit,
  moreLabel,
  onNewSessionIn,
}: {
  groups: readonly SessionListGroup[];
  waitingSet: ReadonlySet<string>;
  selectedId: string | null;
  showEverything: boolean;
  limit: number;
  moreLabel: (hiddenCount: number) => string;
  onNewSessionIn?: (path: string) => void;
}): VirtualSessionListRow[] {
  const [collapsed, setCollapsed] = useState<ReadonlySet<string>>(() => new Set());
  const [expanded, setExpanded] = useState<ReadonlySet<string>>(() => new Set());
  return useMemo<VirtualSessionListRow[]>(
    () =>
      groups.flatMap((group): VirtualSessionListRow[] => {
        const folded = collapsed.has(group.key);
        const showAll = expanded.has(group.key) || showEverything;
        const visible = showAll
          ? group.rows
          : group.rows.filter((row, index) => index < limit || row.session.id === selectedId);
        const hiddenCount = group.rows.length - visible.length;
        return [
          {
            kind: "divider",
            key: group.key,
            label: group.name,
            title: group.path,
            collapsed: folded,
            waiting: group.rows.filter((row) => waitingSet.has(row.session.id)).length,
            onToggle: () => setCollapsed((current) => toggled(current, group.key)),
            onNew: onNewSessionIn && group.path ? () => onNewSessionIn(group.path) : undefined,
          },
          ...(folded
            ? []
            : visible.map((row) => ({
                kind: "session" as const,
                session: row.session,
                nested: row.nested,
              }))),
          ...(folded || hiddenCount === 0
            ? []
            : [
                {
                  kind: "more" as const,
                  key: `${group.key}:more`,
                  label: moreLabel(hiddenCount),
                  onShow: () => setExpanded((current) => toggled(current, group.key)),
                },
              ]),
        ];
      }),
    [collapsed, expanded, groups, limit, moreLabel, onNewSessionIn, selectedId, showEverything, waitingSet],
  );
}
