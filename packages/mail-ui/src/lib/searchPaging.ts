// Search "load more": keyset paging over the backend's newest-first pages.
import { searchThreads, type SearchCursor, type Thread } from "./ipc.js";

/** Threads per backend search page (db::SEARCH_PAGE_SIZE). */
export const SEARCH_PAGE_SIZE = 200;

type Row = Pick<Thread, "account_id" | "thread_id" | "last_message_at">;

/** A page shorter than the page size is the last one. */
export function hasMorePages(page: readonly unknown[]): boolean {
  return page.length >= SEARCH_PAGE_SIZE;
}

/** Cursor for the page after `page` (server rows only), or null when done. */
export function nextSearchCursor(page: readonly Row[]): SearchCursor | null {
  if (!hasMorePages(page)) return null;
  const last = page[page.length - 1];
  return {
    last_message_at: last.last_message_at,
    account_id: last.account_id,
    thread_id: last.thread_id,
  };
}

/** Keep the server's order: the list sorts by `search_rank` instead of date. */
export function rankRows<T extends object>(rows: readonly T[], from = 0): (T & { search_rank: number })[] {
  return rows.map((t, i) => ({ ...t, search_rank: from + i }));
}

/** Append `page` to `prev`, skipping threads already present. */
export function appendPage<T extends Partial<Row>>(
  prev: readonly T[],
  page: readonly T[],
): T[] {
  const key = (t: T) => `${t.account_id}:${t.thread_id}`;
  const seen = new Set(prev.map(key));
  const out = [...prev];
  for (const t of page) {
    if (seen.has(key(t))) continue;
    seen.add(key(t));
    out.push(t);
  }
  return out;
}

interface PagerCtx {
  query: string;
  accountId: string | null;
  label: string | null;
  cursor: SearchCursor | null;
  /** Server rows loaded so far when ordering by relevance; null for newest first. */
  offset?: number | null;
  /** The first page's rows when ordering by relevance. */
  loaded?: readonly Row[];
}

/** Rows asked for again with each relevance page, to prove that none was skipped. */
const OVERLAP = 20;
const rowKey = (t: Row) => `${t.account_id}:${t.thread_id}`;

let pager: (PagerCtx & { seen: Set<string>; nextRank: number }) | null = null;

/** Register the first page's scope + cursor (null cursor = nothing more). */
export function startSearchPager(ctx: PagerCtx | null): void {
  const loaded = ctx?.loaded ?? [];
  pager = ctx && { ...ctx, seen: new Set(loaded.map(rowKey)), nextRank: loaded.length };
}

/**
 * Fetch the next page for the active search. Returns null when there is nothing
 * to load, and "superseded" when the search changed while the request was in
 * flight (its rows and its errors are dropped).
 */
export async function fetchNextSearchPage(): Promise<
  { rows: Thread[]; done: boolean } | "superseded" | null
> {
  const ctx = pager;
  if (!ctx || !ctx.cursor) return null;
  // Relevance pages go by offset, and rows that stopped matching (trashed, read) pull later ones
  // up. A page that starts on a row already loaded has skipped nothing; otherwise step back.
  let from = ctx.offset == null ? null : Math.max(0, ctx.offset - OVERLAP);
  let rows: Thread[];
  for (;;) {
    try {
      rows = await searchThreads(ctx.query, ctx.accountId, ctx.label, null, ctx.cursor, from);
    } catch (e) {
      if (pager !== ctx) return "superseded";
      throw e;
    }
    if (pager !== ctx) return "superseded";
    if (!from || (rows.length > 0 && ctx.seen.has(rowKey(rows[0])))) break;
    from = Math.max(0, from - (SEARCH_PAGE_SIZE - OVERLAP));
  }
  ctx.cursor = nextSearchCursor(rows);
  const done = ctx.cursor === null;
  if (from == null) return { rows, done };
  ctx.offset = from + rows.length;
  const fresh = rows.filter((t) => !ctx.seen.has(rowKey(t)));
  for (const t of fresh) ctx.seen.add(rowKey(t));
  const ranked = rankRows(fresh, ctx.nextRank);
  ctx.nextRank += fresh.length;
  return { rows: ranked, done };
}
