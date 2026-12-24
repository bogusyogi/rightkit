import { useMemo, useState } from "react";
import {
  anchorOf,
  groupHunks,
  lineLabelOf,
  placeComments,
  type CommentTarget,
  type KeyedRow,
  type ReviewDiffLabels,
} from "./reviewDiffModel.js";
import type { ChangeEntry, DiffRow } from "./runChangesClient.js";
import { type RevisionComment, filterRowsForSearch } from "./runChangesStore.js";

const LAZY_ROWS_THRESHOLD = 400;

export interface UseReviewDiffOptions {
  entry: ChangeEntry;
  rows: DiffRow[];
  search: string;
  comments: RevisionComment[];
  disabled: boolean;
  onComment: (entry: ChangeEntry, target: CommentTarget, body: string) => Promise<boolean>;
  /** Wording for hunk notes and line labels; keep it referentially stable. */
  labels: ReviewDiffLabels;
}

/** Hunks, comment placement, search filtering and the one open comment editor of a diff. */
export function useReviewDiff({
  entry,
  rows,
  search,
  comments,
  disabled,
  onComment,
  labels,
}: UseReviewDiffOptions) {
  const { hunks, notes } = useMemo(() => groupHunks(rows, labels), [rows, labels]);
  const keyed = useMemo(
    () =>
      hunks.map((hunk) => ({
        hunk,
        items: hunk.lines.map((row, index): KeyedRow => ({ key: `${hunk.key}:${index}`, row })),
      })),
    [hunks],
  );
  const { placed, loose } = useMemo(
    () =>
      placeComments(
        keyed.flatMap(({ items }) => items),
        comments.filter((comment) => comment.path === entry.path),
      ),
    [keyed, comments, entry.path],
  );
  const [openRow, setOpenRow] = useState<string | null>(null);
  const [draft, setDraft] = useState("");
  const lazy = rows.length > LAZY_ROWS_THRESHOLD;
  const searching = search.trim().length > 0;

  function close() {
    setOpenRow(null);
    setDraft("");
  }

  function toggle(key: string) {
    setOpenRow(openRow === key ? null : key);
    setDraft("");
  }

  async function submit({ key, row }: KeyedRow) {
    if (disabled) return;
    const saved = await onComment(
      entry,
      {
        anchorOffset: anchorOf(row) ?? entry.anchorOffset,
        rowKey: key,
        lineLabel: lineLabelOf(row, labels),
      },
      draft,
    );
    if (saved) close();
  }

  const visible = keyed
    .map(({ hunk, items }) => {
      const matches = new Set(filterRowsForSearch(hunk.lines, search));
      return { hunk, items: items.filter((item) => matches.has(item.row)) };
    })
    .filter(({ items }) => !searching || items.length > 0);

  const canSubmit = Boolean(draft.trim()) && !disabled;

  return { visible, notes, placed, loose, lazy, openRow, draft, setDraft, canSubmit, toggle, close, submit };
}
