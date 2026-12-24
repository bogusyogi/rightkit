// Find-in-conversation state over a SearchProvider. The provider returns the authoritative
// {count, activeIndex}; the active index is never computed here. Escape closes the bar while the
// component calling this hook is mounted, so mount it only while find is open.
import { useDismiss } from "@rightkit/platform-ui/headless";
import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import type { SearchOptions, SearchProvider, SearchResult } from "../lib/searchUtils.js";

const EMPTY: SearchResult = { count: 0, activeIndex: -1 };

export function useFindBar({ provider, onClose }: { provider: SearchProvider | null; onClose: () => void }) {
  const [query, setQuery] = useState("");
  const [result, setResult] = useState<SearchResult>(EMPTY);
  const [matchCase, setMatchCase] = useState(false);
  const [wholeWord, setWholeWord] = useState(false);
  const inputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    inputRef.current?.focus();
    inputRef.current?.select();
  }, []);

  // Escape closes the bar. useDismiss reads it in the window capture phase and stops it, so it
  // beats App's global Escape handler (which would otherwise close the thread/menu). Same
  // behaviour as the old local listener: no IME guard, no outside press.
  useDismiss(() => onClose(), { imeGuard: false, outside: false });

  // A message opened, closed or finished loading: take the provider's new count.
  useEffect(() => provider?.subscribe?.(setResult), [provider]);

  // Run find on query/option change (debounced for non-empty queries).
  useEffect(() => {
    if (!provider) return;
    let live = true;
    const opts: SearchOptions = { matchCase, wholeWord };
    const run = () => {
      const res = provider.find(query, opts);
      if (live) setResult(query ? res : EMPTY);
    };
    if (!query) {
      run();
      return () => {
        live = false;
      };
    }
    const t = setTimeout(run, 150);
    return () => {
      live = false;
      clearTimeout(t);
    };
  }, [query, provider, matchCase, wholeWord]);

  const step = (dir: "next" | "prev") => {
    if (!provider || result.count === 0) return;
    setResult(dir === "next" ? provider.next() : provider.prev());
  };

  return {
    /** Put on the query input: it is focused and selected when the bar mounts. */
    inputRef,
    query,
    setQuery,
    /** Enter steps forward, Shift+Enter back. */
    onInputKeyDown(e: KeyboardEvent) {
      if (e.key === "Enter") {
        e.preventDefault();
        step(e.shiftKey ? "prev" : "next");
      }
    },
    matchCase,
    toggleMatchCase: () => setMatchCase((v) => !v),
    wholeWord,
    toggleWholeWord: () => setWholeWord((v) => !v),
    count: result.count,
    /** 1-based position of the current match; 0 when there is none. */
    position: result.count > 0 ? result.activeIndex + 1 : 0,
    /** "position/count", for the bar's counter. */
    countLabel: `${result.count > 0 ? result.activeIndex + 1 : 0}/${result.count}`,
    /** False when there is no match to step to: the previous and next buttons are disabled. */
    canStep: result.count > 0,
    next: () => step("next"),
    previous: () => step("prev"),
    close: onClose,
  };
}
