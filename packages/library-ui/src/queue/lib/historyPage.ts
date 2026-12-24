import type { HistoryRow, Kind } from "../contract.js";
import { categoryForKind, type JobCategory } from "./jobDisplay.js";

/** Rows per page a host requests; mirrors `HISTORY_PAGE_SIZE` of `rightkit-library`. */
export const HISTORY_PAGE_SIZE = 100;

/** Mirror of the engine's `HistoryPage`. */
export interface HistoryPage {
  rows: HistoryRow[];
  next_cursor: string | null;
  /** Rows matching the query across all pages; sent on the first page only. */
  total?: number | null;
}

/** Mirror of the engine's `HistorySort` (snake_case values). */
export type HistorySort = "newest" | "oldest" | "longest" | "shortest";

export type SourceFilter = "all" | "local" | "remote";
export type CategoryFilter = "all" | JobCategory;

// The values of a history list's filter and sort menus, in the order they are offered. The host words them.

// A record, so that a new kind does not compile without its place here.
const KIND_ORDER: Record<Kind, number> = {
  youtube: 0,
  reel: 1,
  instagram_post: 2,
  carousel: 3,
  tiktok: 4,
  threads: 5,
  facebook: 6,
  video_url: 7,
  media_url: 8,
  article: 9,
  local_file: 10,
  unknown: 11,
};
export const HISTORY_KIND_FILTERS: ReadonlyArray<Kind | "all"> = [
  "all",
  ...(Object.keys(KIND_ORDER) as Kind[]).sort((a, b) => KIND_ORDER[a] - KIND_ORDER[b]),
];
export const HISTORY_CATEGORY_FILTERS: readonly CategoryFilter[] = ["all", "media", "social", "document", "web", "other"];
export const HISTORY_SOURCE_FILTERS: readonly SourceFilter[] = ["all", "local", "remote"];
export const HISTORY_SORTS: readonly HistorySort[] = ["newest", "oldest", "longest", "shortest"];

/** Append `incoming` rows, skipping ids already present (newest-first order kept). */
export function mergeHistoryRows(current: HistoryRow[], incoming: HistoryRow[]): HistoryRow[] {
  if (!incoming.length) return current;
  const seen = new Set(current.map((row) => row.id));
  const fresh = incoming.filter((row) => !seen.has(row.id));
  return fresh.length ? [...current, ...fresh] : current;
}

/** True when a scroll container is within `threshold` px of its bottom. */
export function nearBottom(el: HTMLElement, threshold = 240): boolean {
  return el.scrollHeight - el.scrollTop - el.clientHeight < threshold;
}

/** The count for the list header: the host's "N of M", or just N when the engine sent no total. */
export function countLabel(
  loaded: number,
  total: number | null | undefined,
  format: (loaded: number, total: number) => string,
): string {
  return typeof total === "number" ? format(loaded, total) : `${loaded}`;
}

/** The notice that sort and filters cover only the loaded rows, while more pages wait; the host words it. */
export function loadedRowsNotice(loaded: number, hasMore: boolean, format: (loaded: number) => string): string | null {
  return hasMore ? format(loaded) : null;
}

/** Narrows the loaded rows; their order is the engine's. */
export function filterHistoryRows(
  rows: HistoryRow[],
  kindFilter: Kind | "all",
  sourceFilter: SourceFilter,
  catFilter: CategoryFilter,
): HistoryRow[] {
  let result = rows;
  if (kindFilter !== "all") {
    result = result.filter((r) => r.kind === kindFilter);
  }
  if (sourceFilter === "local") {
    result = result.filter((r) => r.kind === "local_file");
  } else if (sourceFilter === "remote") {
    result = result.filter((r) => r.kind !== "local_file");
  }
  if (catFilter !== "all") {
    result = result.filter((r) => categoryForKind(r.kind) === catFilter);
  }
  return result;
}

/** Category sections in first-seen order. */
export function groupHistoryRows(rows: HistoryRow[]): [string, HistoryRow[]][] {
  const byCat: Record<string, HistoryRow[]> = {};
  for (const r of rows) {
    const cat = categoryForKind(r.kind);
    byCat[cat] ??= [];
    byCat[cat].push(r);
  }
  return Object.entries(byCat);
}

export type HistoryEmptyReason = "no-match" | "nothing-yet";

/** Why a history list shows no rows; null while it loads, after a failed load, or with rows to show. */
export function historyEmptyReason(list: {
  loading: boolean;
  error: unknown;
  shown: number;
  query: string;
}): HistoryEmptyReason | null {
  if (list.error || list.loading || list.shown > 0) return null;
  return list.query ? "no-match" : "nothing-yet";
}
