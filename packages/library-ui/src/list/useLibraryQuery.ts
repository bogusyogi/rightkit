import { useCallback, useEffect, useRef, useState } from "react";
import type { LibraryQuery, LibraryRow, LibrarySource } from "../contract.js";

export const LIBRARY_PAGE_SIZE = 50;

const NO_ROWS: LibraryRow[] = [];

/** A query without its page window. */
export type LibraryFilter = Omit<LibraryQuery, "offset" | "limit">;

/** `rows` followed by those of `more` it does not hold: rows that arrived meanwhile shift the pages. */
function mergeRows(rows: LibraryRow[], more: LibraryRow[]): LibraryRow[] {
  const seen = new Set(rows.map((row) => row.id));
  return [...rows, ...more.filter((row) => !seen.has(row.id))];
}

/** Every page matching `filter`, in order. */
export async function collectAllRows(source: LibrarySource, filter: LibraryFilter): Promise<LibraryRow[]> {
  const collected: LibraryRow[] = [];
  let offset = 0;
  let page = await source.query({ ...filter, offset, limit: LIBRARY_PAGE_SIZE });
  collected.push(...page.rows);
  while (page.hasMore && page.rows.length > 0) {
    offset += page.rows.length;
    page = await source.query({ ...filter, offset, limit: LIBRARY_PAGE_SIZE });
    collected.push(...page.rows);
  }
  return collected;
}

/**
 * Owns the list's query/pagination lifecycle: the paged `source.query` reads,
 * `rows`/`total`/`hasMore`/`loaded`/`loadingMore` state, the stale-response
 * generation guard, and every refresh trigger (debounced filter changes and
 * the source's change subscription).
 *
 * `filter.variant` is a tab, so its rows are another list: until they are read, `loaded` is false and
 * no rows of the previous tab are returned. A changed search or date keeps the rows until the new ones come.
 *
 * What the list displays from the loaded set (group scoping, day grouping) is
 * derived downstream, and mutations stay with the screen.
 */
export function useLibraryQuery({
  source,
  filter,
  exhaustive,
  setError,
}: {
  source: LibrarySource;
  filter: LibraryFilter;
  /**
   * True when the caller needs the COMPLETE matching set on every refresh: a
   * group-scoped view (any group switched off) is filtered client-side, so it
   * must walk every page for that scoping to be exact. When true, `hasMore` is
   * forced false and `loadMore` is inert.
   */
  exhaustive: boolean;
  setError: (message: string) => void;
}) {
  const [rows, setRows] = useState<LibraryRow[]>([]);
  const [total, setTotal] = useState(0);
  const [hasMore, setHasMore] = useState(false);
  const [loaded, setLoaded] = useState(false);
  const [loadingMore, setLoadingMore] = useState(false);
  const { variant } = filter;
  const [rowsVariant, setRowsVariant] = useState(variant);
  const queryGeneration = useRef(0);
  // How many rows of the current query are on screen: a refresh reads that many again, so rows
  // selected further down stay in the list.
  const shown = useRef({ fetchPage: null as unknown, count: 0, variant });

  const fetchPage = useCallback(
    (offset: number) => source.query({ ...filter, offset, limit: LIBRARY_PAGE_SIZE }),
    [source, filter],
  );

  const refresh = useCallback(async () => {
    const generation = ++queryGeneration.current;
    const wanted = shown.current.fetchPage === fetchPage ? shown.current.count : 0;
    try {
      let page = await fetchPage(0);
      if (generation !== queryGeneration.current) return;

      let all = [...page.rows];
      let read = all.length;
      while ((exhaustive || all.length < wanted) && page.hasMore && page.rows.length > 0) {
        page = await fetchPage(read);
        if (generation !== queryGeneration.current) return;
        read += page.rows.length;
        all = mergeRows(all, page.rows);
      }

      shown.current = { fetchPage, count: all.length, variant };
      setRows(all);
      setRowsVariant(variant);
      setTotal(page.total);
      setHasMore(!exhaustive && page.hasMore);
    } catch (e) {
      if (generation !== queryGeneration.current) return;
      if (shown.current.variant !== variant) {
        shown.current = { fetchPage, count: 0, variant };
        setRows(NO_ROWS);
        setRowsVariant(variant);
        setTotal(0);
        setHasMore(false);
      }
      setError(String(e));
    } finally {
      if (generation === queryGeneration.current) setLoaded(true);
    }
  }, [exhaustive, fetchPage, setError, variant]);

  const loadMore = useCallback(async () => {
    if (loadingMore || !hasMore || exhaustive || rowsVariant !== variant) return;
    const generation = queryGeneration.current;
    setLoadingMore(true);
    try {
      const page = await fetchPage(rows.length);
      if (generation !== queryGeneration.current) return;
      shown.current = { fetchPage, count: rows.length + page.rows.length, variant };
      setRows((current) => mergeRows(current, page.rows));
      setTotal(page.total);
      setHasMore(page.hasMore);
    } catch (e) {
      if (generation === queryGeneration.current) setError(String(e));
    } finally {
      // Also after a refresh replaced the list: no other request owns the flag.
      setLoadingMore(false);
    }
  }, [exhaustive, fetchPage, hasMore, rows.length, loadingMore, rowsVariant, setError, variant]);

  // Debounced initial/filter-change fetch: the 180ms window coalesces
  // search keystrokes into one query.
  useEffect(() => {
    const timeout = window.setTimeout(() => void refresh(), 180);
    return () => window.clearTimeout(timeout);
  }, [refresh]);

  // New rows (a delivery, a sync pull) arrive through the source's subscription.
  useEffect(() => {
    if (!source.subscribe) return;
    const unsubscribe = source.subscribe(() => void refresh());
    return () => {
      void unsubscribe.then((fn) => fn()).catch(() => undefined);
    };
  }, [source, refresh]);

  if (rowsVariant !== variant) {
    return { rows: NO_ROWS, total: 0, hasMore: false, loaded: false, loadingMore, refresh, loadMore };
  }
  return { rows, total, hasMore, loaded, loadingMore, refresh, loadMore };
}
