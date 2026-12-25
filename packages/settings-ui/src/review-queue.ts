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

/** What a correction starts from: the correction already saved, else the item's own text. */
export const correctionStart = (item: { content: string; decision: { correctedContent: string | null } | null }): string =>
  item.decision?.correctedContent ?? item.content;

export interface MemoryReviewDecision {
  decision: ReviewWord;
  reason: string | null;
  correctedContent: string | null;
  decidedAtMs: number | null;
}

export interface MemoryReviewItem {
  id: string;
  scope: unknown;
  tier: unknown;
  name: unknown;
  content: string;
  additionalSourceBodies?: string[];
  reviewedLineSha256?: string;
  contentBytes: unknown;
  created: unknown;
  producer: unknown;
  score: unknown;
  accessCount: unknown;
  problem: string | null;
  decision: MemoryReviewDecision | null;
}

export interface MemoryReviewList {
  available: boolean;
  reason: string | null;
  input: string;
  sidecar: string;
  total: number;
  keep?: number;
  correct?: number;
  drop?: number;
  undecided?: number;
  tombstones?: number;
  importAllowed: boolean;
  importNote: string;
  items: MemoryReviewItem[];
}

export interface MemoryReviewPrepared {
  output: string;
  written: number;
  tombstones?: number;
  keep: number;
  correct: number;
  drop: number;
  undecided: number;
  skipped: { id: string; reason: string }[];
  importAllowed: boolean;
  next: string;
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

/** A reported value as text; `none` for one that is neither a number nor a text. */
export const reviewValue = (value: unknown, none: string): string =>
  typeof value === "string" && value !== "" ? value : typeof value === "number" ? String(value) : none;

/** An item's name, or its id when it has none. */
export function reviewName(item: { id: string; name: unknown }, none: string): string {
  const name = reviewValue(item.name, none);
  return name === none ? item.id : name;
}

/** A correction can be saved when it says something and differs from the item. */
export const canSaveCorrection = (text: string, content: string): boolean => text.trim() !== "" && text !== content;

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
