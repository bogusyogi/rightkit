// A queue of items a person rules on one by one (keep, correct or drop), shown a page at a time, and the step that prepares
// the ruled items for the host. The host's commands carry and check each decision; the wording is the host's.
import { useCallback, useRef, useState } from "react";
import { useHostRead } from "./host-read.js";

export type ReviewWord = "keep" | "correct" | "drop";

export interface ReviewQueueItem {
  id: string;
  decision: { decision: ReviewWord; correctedContent: string | null } | null;
}

export interface ReviewQueueList<I extends ReviewQueueItem> {
  available: boolean;
  total: number;
  keep?: number;
  correct?: number;
  tombstones?: number;
  items: I[];
}

export interface ReviewQueueClient<I extends ReviewQueueItem, L extends ReviewQueueList<I>, P> {
  read(): Promise<L>;
  decide(item: I, decision: ReviewWord, corrected: string | null): Promise<unknown>;
  prepare(): Promise<P>;
}

export function reviewPage<I extends ReviewQueueItem>(list: ReviewQueueList<I> | null, onlyUndecided: boolean, shown: number) {
  const items = list?.available ? list.items : [];
  const pool = onlyUndecided ? items.filter((item) => item.decision === null) : items;
  const visible = pool.slice(0, shown);
  return { visible, hidden: pool.length - visible.length };
}

/** True when the host has something to prepare: an item kept or corrected, or a deletion marker. */
export function canPrepare<I extends ReviewQueueItem>(list: ReviewQueueList<I>): boolean {
  return (list.keep ?? 0) + (list.correct ?? 0) > 0 || Boolean(list.tombstones);
}

export function useReviewQueue<I extends ReviewQueueItem, L extends ReviewQueueList<I>, P>(
  client: ReviewQueueClient<I, L, P>,
  pageSize: number,
) {
  const latest = useRef(client);
  latest.current = client;
  const list = useHostRead<L>(() => latest.current.read());
  const prepared = useHostRead<P>(() => latest.current.prepare());
  const [busyId, setBusyId] = useState<string | null>(null);
  const [onlyUndecided, setOnlyUndecided] = useState(true);
  const [shown, setShown] = useState(pageSize);
  const [editing, setEditing] = useState<{ id: string; text: string } | null>(null);

  const { load, setError } = list;
  const { setValue: setPrepared } = prepared;
  const decide = useCallback(
    async (item: I, decision: ReviewWord, corrected: string | null) => {
      setBusyId(item.id);
      try {
        await latest.current.decide(item, decision, corrected);
        setEditing(null);
        setPrepared(null);
        await load();
      } catch (reason) {
        setError(String(reason));
      } finally {
        setBusyId(null);
      }
    },
    [load, setError, setPrepared],
  );

  const filter = useCallback(
    (undecided: boolean) => {
      setOnlyUndecided(undecided);
      setShown(pageSize);
    },
    [pageSize],
  );
  const showMore = useCallback(() => setShown((n) => n + pageSize), [pageSize]);

  return {
    list: list.value,
    error: list.error,
    loading: list.loading,
    load,
    decide,
    busyId,
    onlyUndecided,
    filter,
    showMore,
    ...reviewPage<I>(list.value, onlyUndecided, shown),
    editing,
    setEditing,
    prepare: prepared.load,
    preparing: prepared.loading,
    prepared: prepared.value,
    prepareError: prepared.error,
  };
}
