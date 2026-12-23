import type { HistoryRow, Kind } from "../contract.js";
import { categoryForKind } from "./jobDisplay.js";
import type { ChipCategory } from "./queueView.js";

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
export type CategoryFilter = "all" | ChipCategory;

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

/** "N of M" for the list header, or just N when the engine sent no total. */
export function countLabel(
  loaded: number,
  total: number | null | undefined,
  format: (loaded: number, total: number) => string = (shown, all) => `${shown} of ${all}`,
): string {
  return typeof total === "number" ? format(loaded, total) : `${loaded}`;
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
