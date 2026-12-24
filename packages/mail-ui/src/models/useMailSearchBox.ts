// The mailbox search box: typed draft, delayed commit, recent and saved searches, suggestions with
// their keys, and the meaning-search switch. The host draws the field, the list and the buttons.
import {
  type ChangeEvent,
  type KeyboardEvent,
  type MouseEvent,
  type MutableRefObject,
  type Ref,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { useAppStore } from "../store/index.js";
import { useMeaningReady } from "../hooks/useMeaningReady.js";
import { setPref } from "../lib/preferences.js";
import { isQuerySaved, toggleSavedSearch, SAVED_SEARCHES_KEY } from "../lib/savedSearches.js";

export type SearchSuggestion = { kind: "recent" | "sender"; text: string };
const SEARCH_COMMIT_DEBOUNCE_MS = 150;

function setRef<T>(ref: Ref<T>, value: T | null) {
  if (typeof ref === "function") {
    ref(value);
  } else if (ref) {
    (ref as MutableRefObject<T | null>).current = value;
  }
}

export function useMailSearchBox({ searchRef }: { searchRef?: Ref<HTMLInputElement> } = {}) {
  const accounts = useAppStore((s) => s.accounts);
  const threads = useAppStore((s) => s.threads);
  const results = useAppStore((s) => s.results);
  const query = useAppStore((s) => s.query);
  const setQuery = useAppStore((s) => s.setQuery);
  const setOpenThread = useAppStore((s) => s.setOpenThread);
  const searchFocused = useAppStore((s) => s.searchFocused);
  const setSearchFocused = useAppStore((s) => s.setSearchFocused);
  const recentSearches = useAppStore((s) => s.recentSearches);
  const setRecentSearches = useAppStore((s) => s.setRecentSearches);
  const savedSearches = useAppStore((s) => s.savedSearches);
  const setSavedSearches = useAppStore((s) => s.setSavedSearches);
  const openCompose = useAppStore((s) => s.openCompose);
  const meaning = useAppStore((s) => s.meaning);
  const setMeaning = useAppStore((s) => s.setMeaning);
  const meaningReady = useAppStore((s) => s.meaningReady);
  const meaningNote = useAppStore((s) => s.meaningNote);
  useMeaningReady();
  const searchError = useAppStore((s) => s.searchError);
  const inputRef = useRef<HTMLInputElement | null>(null);
  const draftRef = useRef(query);
  const commitTimerRef = useRef<number | null>(null);
  const blurTimerRef = useRef<number | null>(null);
  // The text being typed, which drives suggestions before the delayed commit lands.
  const [draft, setDraft] = useState(query);
  const [draftBase, setDraftBase] = useState(query);
  const [activeSuggest, setActiveSuggest] = useState(-1);
  if (query !== draftBase) {
    setDraftBase(query);
    setDraft(query);
  }

  const bindSearchRef = useCallback(
    (node: HTMLInputElement | null) => {
      inputRef.current = node;
      if (searchRef) setRef(searchRef, node);
    },
    [searchRef],
  );

  const commitQuery = useCallback(
    (nextQuery: string) => {
      if (commitTimerRef.current != null) {
        window.clearTimeout(commitTimerRef.current);
        commitTimerRef.current = null;
      }
      draftRef.current = nextQuery;
      if (nextQuery === useAppStore.getState().query) return;
      setQuery(nextQuery);
      setOpenThread(null);
    },
    [setOpenThread, setQuery],
  );

  const scheduleCommit = useCallback(
    (nextQuery: string) => {
      draftRef.current = nextQuery;
      if (commitTimerRef.current != null) window.clearTimeout(commitTimerRef.current);
      commitTimerRef.current = window.setTimeout(() => {
        commitQuery(draftRef.current);
      }, SEARCH_COMMIT_DEBOUNCE_MS);
    },
    [commitQuery],
  );

  useEffect(() => {
    draftRef.current = query;
    if (inputRef.current && inputRef.current.value !== query) {
      inputRef.current.value = query;
    }
  }, [query]);

  useEffect(
    () => () => {
      if (commitTimerRef.current != null) window.clearTimeout(commitTimerRef.current);
      if (blurTimerRef.current != null) window.clearTimeout(blurTimerRef.current);
    },
    [],
  );

  const isSaved = useMemo(() => isQuerySaved(savedSearches, query), [query, savedSearches]);

  function toggleSaved() {
    const q = inputRef.current?.value ?? draftRef.current;
    setSavedSearches((prev) => {
      const next = toggleSavedSearch(prev, q);
      setPref(SAVED_SEARCHES_KEY, next);
      return next;
    });
  }

  function pushRecent(q: string) {
    const t = q.trim();
    if (!t) return;
    setRecentSearches((prev) => {
      const next = [t, ...prev.filter((x) => x !== t)].slice(0, 8);
      setPref("recentSearches", next);
      return next;
    });
  }

  const suggestions = useMemo<SearchSuggestion[]>(() => {
    const q = draft.trim().toLowerCase();
    const out: SearchSuggestion[] = [];
    const recents = q ? recentSearches.filter((r) => r.toLowerCase().includes(q)) : recentSearches;
    for (const r of recents.slice(0, 6)) out.push({ kind: "recent", text: r });
    if (q) {
      const seen = new Set(out.map((o) => o.text.toLowerCase()));
      for (const t of [...threads, ...results]) {
        const n = t.from_name?.trim();
        if (n && n.toLowerCase().includes(q) && !seen.has(n.toLowerCase())) {
          seen.add(n.toLowerCase());
          out.push({ kind: "sender", text: n });
        }
        if (out.length >= 8) break;
      }
    }
    return out.slice(0, 8);
  }, [draft, recentSearches, threads, results]);

  const open = searchFocused && suggestions.length > 0;

  function choose(s: SearchSuggestion) {
    if (inputRef.current) inputRef.current.value = s.text;
    setDraft(s.text);
    commitQuery(s.text);
    setOpenThread(null); // a chosen search shows its results, even one already applied
    pushRecent(s.text);
    setSearchFocused(false);
    setActiveSuggest(-1);
  }

  return {
    query,
    /** The parser's message for a query it rejects; show it under the field. */
    error: query.trim() ? searchError : null,
    focused: searchFocused,
    /** Spread on an uncontrolled text field. */
    inputProps: {
      ref: bindSearchRef,
      defaultValue: query,
      onChange(e: ChangeEvent<HTMLInputElement>) {
        setDraft(e.target.value);
        setActiveSuggest(-1);
        setSearchFocused(true);
        scheduleCommit(e.target.value);
      },
      onFocus() {
        if (blurTimerRef.current != null) {
          window.clearTimeout(blurTimerRef.current);
          blurTimerRef.current = null;
        }
        setSearchFocused(true);
      },
      onBlur() {
        commitQuery(inputRef.current?.value ?? draftRef.current);
        blurTimerRef.current = window.setTimeout(() => {
          blurTimerRef.current = null;
          setActiveSuggest(-1);
          setSearchFocused(false);
        }, 150);
      },
      onKeyDown(e: KeyboardEvent<HTMLInputElement>) {
        if (open && (e.key === "ArrowDown" || e.key === "ArrowUp")) {
          e.preventDefault();
          const n = suggestions.length;
          setActiveSuggest((i) => (e.key === "ArrowDown" ? (i + 1) % n : i <= 0 ? n - 1 : i - 1));
        } else if (e.key === "Escape" && open) {
          e.preventDefault();
          setActiveSuggest(-1);
          setSearchFocused(false);
        } else if (e.key === "Enter") {
          const active = open && activeSuggest >= 0 ? suggestions[activeSuggest] : undefined;
          if (active) {
            choose(active);
            return;
          }
          const nextQuery = inputRef.current?.value ?? draftRef.current;
          pushRecent(nextQuery);
          commitQuery(nextQuery);
          setOpenThread(null); // Enter goes back to the results
        }
      },
    },
    suggestions,
    /** Whether the suggestion list shows. Keep a pointer press on it from blurring the field. */
    open,
    activeIndex: activeSuggest,
    /** The highlighted suggestion while the list shows; null otherwise. */
    activeOptionIndex: open && activeSuggest >= 0 ? activeSuggest : null,
    /** Spread on each suggestion: a press on it must not blur the field. */
    onSuggestionMouseDown(e: MouseEvent) {
      e.preventDefault();
    },
    choose,
    /** Offered while there is a query. */
    canSave: !!query.trim(),
    saved: isSaved,
    toggleSaved,
    canClear: !!(query || searchFocused),
    clear() {
      inputRef.current?.focus();
      if (inputRef.current) inputRef.current.value = "";
      setDraft("");
      commitQuery("");
    },
    meaning: {
      available: meaningReady,
      on: meaning,
      set: setMeaning,
      /** Set when meaning results fell back to keywords. */
      note: meaningReady && meaning && query.trim() ? meaningNote : null,
    },
    compose: { disabled: accounts.length === 0, open: openCompose },
  };
}
