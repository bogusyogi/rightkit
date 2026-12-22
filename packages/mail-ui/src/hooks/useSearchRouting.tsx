import { useEffect, useRef } from "react";
import { searchThreads, semanticSearch, type Thread } from "../lib/ipc.js";
import { meaningOrKeyword } from "../lib/meaningSearch.js";
import { FOLDER_LABEL } from "../lib/mail.js";
import {
  hasMorePages,
  nextSearchCursor,
  rankRows,
  startSearchPager,
} from "../lib/searchPaging.js";
import {
  searchAccountId,
  visibleThreadMatches,
} from "../lib/searchRouting.js";
import { useAppStore } from "../store/index.js";

// With the search box's commit delay, about 200 ms from the last keystroke.
const DEBOUNCE_MS = 50;
/** Start of the error for a query the parser rejects (`rightkit-mail`). */
const QUERY_ERROR_PREFIX = "Invalid search: ";
/** An `in:`, `from:` and the like: meaning search does not read operators. */
const OPERATOR = /(^|\s)[-({]*[a-z0-9_]+:/i;

export function useSearchRouting() {
  const activeAccount = useAppStore((s) => s.activeAccount);
  const activeLabel = useAppStore((s) => s.activeLabel);
  const folder = useAppStore((s) => s.folder);
  const query = useAppStore((s) => s.query);
  const here = useAppStore((s) => s.searchHere);
  const newest = useAppStore((s) => s.searchNewest);
  const rerun = useAppStore((s) => s.searchRun);
  const accountCount = useAppStore((s) => s.accounts.length);
  const setHere = useAppStore((s) => s.setSearchHere);
  const setSearchError = useAppStore((s) => s.setSearchError);
  const meaning = useAppStore((s) => s.meaning && s.meaningReady);
  const setMeaningNote = useAppStore((s) => s.setMeaningNote);

  const setErr = useAppStore((s) => s.setErr);
  const setResults = useAppStore((s) => s.setResults);
  const setSearching = useAppStore((s) => s.setSearching);
  const setNoMoreOlder = useAppStore((s) => s.setNoMoreOlder);

  // Bumped on every (query, scope) change. Older responses check this and bail.
  const genRef = useRef(0);
  const shownRef = useRef("");

  useEffect(() => {
    const gen = ++genRef.current;
    const trimmedQuery = query.trim();
    setSearchError(null);
    if (!trimmedQuery) {
      shownRef.current = "";
      setHere(false);
      setMeaningNote(null);
      startSearchPager(null);
      setNoMoreOlder(false);
      setResults([]);
      setSearching(false);
      return;
    }

    const accountId = here ? searchAccountId(folder, activeAccount, activeLabel) : null;
    const label = here ? (activeLabel ?? FOLDER_LABEL[folder]) : FOLDER_LABEL.allmail;
    // Read, not subscribed: a list refresh must not run the search again.
    const liveThreads = useAppStore.getState().threads;

    // Seed visible-row matches so a new search is not empty during the debounce. Spam and Trash
    // rows are outside the default scope.
    const shown = JSON.stringify([trimmedQuery, accountId, label, newest, meaning]);
    if (shownRef.current !== shown) {
      shownRef.current = shown;
      const outside = !here && !activeLabel && (folder === "spam" || folder === "trash");
      setResults(outside ? [] : visibleThreadMatches(liveThreads, trimmedQuery));
    }
    setSearching(true);
    // No "load more" until the first page says there is one.
    startSearchPager(null);
    setNoMoreOlder(true);

    const timer = window.setTimeout(() => {
      const keyword = () =>
        searchThreads(trimmedQuery, accountId, label, null, null, newest ? null : 0);
      const run: Promise<{ rows: Thread[]; note: string | null; usedMeaning: boolean }> =
        meaning && !OPERATOR.test(trimmedQuery)
          ? meaningOrKeyword(() => semanticSearch(trimmedQuery, accountId, label), keyword)
          : keyword().then((rows) => ({ rows, note: null, usedMeaning: false }));
      run
        .then(({ rows: r, note, usedMeaning }) => {
          if (genRef.current !== gen) return;
          setMeaningNote(note);
          if (usedMeaning) {
            // Meaning results come as one ranked list: no "load more".
            startSearchPager(null);
            setNoMoreOlder(true);
            setResults(newest ? r : rankRows(r));
            return;
          }
          startSearchPager({
            query: trimmedQuery,
            accountId,
            label,
            cursor: nextSearchCursor(r),
            offset: newest ? null : r.length,
            loaded: newest ? undefined : r,
          });
          setNoMoreOlder(!hasMorePages(r));
          // The server's rows alone: they carry the scope and the order.
          setResults(newest ? r : rankRows(r));
        })
        .catch((e) => {
          if (genRef.current !== gen) return;
          const message = String(e);
          if (!message.startsWith(QUERY_ERROR_PREFIX)) {
            setErr(message);
            return;
          }
          setSearchError(message);
          setMeaningNote(null);
          setResults([]);
        })
        .finally(() => {
          if (genRef.current === gen) setSearching(false);
        });
    }, DEBOUNCE_MS);

    return () => window.clearTimeout(timer);
  }, [
    accountCount,
    activeAccount,
    activeLabel,
    folder,
    here,
    meaning,
    newest,
    query,
    rerun,
    setErr,
    setHere,
    setMeaningNote,
    setNoMoreOlder,
    setResults,
    setSearchError,
    setSearching,
  ]);
}
