import { useCallback, type CSSProperties } from "react";
import { sessionDisplayTitle } from "@rightkit/agent-ui-core/lib/sessionTitle";
import {
  attentionStateForSession,
  useSessionAttentionStore,
} from "@rightkit/agent-ui-core/state/sessionAttentionStore";
import {
  sessionListRowKey,
  type VirtualSessionDividerRow,
  type VirtualSessionEntryRow,
  type VirtualSessionListRow,
  type VirtualSessionMoreRow,
} from "./sessionListRows.js";
import {
  hasPinTag,
  relativeTime,
  rowCaption,
  rowMarkKind,
  shortModel,
  type RelativeTimeLabels,
  type RowMarkLabels,
} from "./sessionRowState.js";
import { useVirtualRows } from "./useVirtualRows.js";

/** Estimated pixel height of each row shape before it is measured. The host's markup decides them. */
export interface SessionRowEstimates {
  card: number;
  compact: number;
  comfortable: number;
  divider: number;
}

/** What a session row says. */
export interface SessionRowView {
  session: VirtualSessionEntryRow["session"];
  title: string;
  isSelected: boolean;
  isPinned: boolean;
  isUnread: boolean;
  markKind: ReturnType<typeof rowMarkKind>;
  caption: ReturnType<typeof rowCaption>;
  time: string;
  reorderable: boolean;
  model: string;
}

interface RowPlacement {
  index: number;
  style: CSSProperties;
  ref: (element: HTMLDivElement | null) => void;
}

/** One visible row: where it sits and what it holds. */
export type SessionListItem =
  | (RowPlacement & { kind: "session"; row: VirtualSessionEntryRow; view: SessionRowView })
  | (RowPlacement & { kind: "more"; row: VirtualSessionMoreRow })
  | (RowPlacement & { kind: "divider"; row: VirtualSessionDividerRow });

/**
 * A virtualised session list: the scroller, each visible row's placement and what a session row says.
 * The host draws the rows. Keep `estimates` stable.
 */
export function useSessionListRows({
  rows,
  activeSessionId,
  pinned = false,
  sortable = false,
  card = false,
  density = "comfortable",
  estimates,
  markLabels,
  timeLabels,
  overscan,
}: {
  rows: VirtualSessionListRow[];
  activeSessionId: string | null;
  pinned?: boolean;
  sortable?: boolean;
  card?: boolean;
  density?: "comfortable" | "compact";
  estimates: SessionRowEstimates;
  markLabels: RowMarkLabels;
  timeLabels: RelativeTimeLabels;
  overscan: number;
}) {
  const attentionBySessionId = useSessionAttentionStore((store) => store.bySessionId);
  const needsInputReasons = useSessionAttentionStore((store) => store.needsInputReasonBySessionId);

  const estimateSize = useCallback(
    (row: VirtualSessionListRow) => {
      if (row.kind === "divider") return estimates.divider;
      if (row.kind === "more") return estimates.compact;
      if (card) return estimates.card;
      return density === "compact" ? estimates.compact : estimates.comfortable;
    },
    [card, density, estimates],
  );

  const { scrollerRef, measureElement, totalSize, virtualItems } = useVirtualRows(
    rows,
    sessionListRowKey,
    estimateSize,
    overscan,
  );

  const sessionView = (row: VirtualSessionEntryRow): SessionRowView => {
    const session = row.session;
    const isSelected = session.id === activeSessionId;
    const attention = attentionStateForSession(session.id, session.status, attentionBySessionId);
    const needsReason = needsInputReasons[session.id];
    const markKind = rowMarkKind(session, attention, needsReason, isSelected);
    return {
      session,
      title: sessionDisplayTitle(session),
      isSelected,
      isPinned: pinned || hasPinTag(session),
      isUnread: session.tags?.includes("unread") ?? false,
      markKind,
      caption: rowCaption(
        markKind,
        attention !== "needs-input" || needsReason !== undefined,
        markLabels,
        session,
      ),
      time: relativeTime(session.updatedAt, timeLabels),
      reorderable: sortable && !row.branchStem,
      model: shortModel(session.model),
    };
  };

  const items = virtualItems.flatMap((virtualItem): SessionListItem[] => {
    const row = rows[virtualItem.index];
    if (!row) return [];
    const style: CSSProperties = {
      left: 0,
      position: "absolute",
      top: 0,
      transform: `translateY(${virtualItem.start}px)`,
      width: "100%",
    };
    const placement: RowPlacement = {
      index: virtualItem.index,
      style,
      ref: (element: HTMLDivElement | null) => measureElement(element, sessionListRowKey(row)),
    };
    if (row.kind === "session") {
      return [{ ...placement, kind: "session", row, view: sessionView(row) }];
    }
    if (row.kind === "more") {
      return [{ ...placement, kind: "more", row }];
    }
    return [{ ...placement, kind: "divider", row }];
  });

  return { scrollerRef, totalSize, items };
}
