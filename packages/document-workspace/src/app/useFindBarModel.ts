import { useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent as ReactKeyboardEvent } from "react";
import { useDismiss } from "@rightkit/platform-ui/headless";
import { createShortcutRegistry } from "@rightkit/react-shell";
import { searchRegexProblem } from "@rightkit/document-core/documents/searchUtils";
import type { SearchOptions, SearchProvider, SearchResult } from "@rightkit/document-core/documents/types";
import { documentEvent } from "@rightkit/document-core/host";

export interface FindBarProps {
  provider: SearchProvider | null;
  onClose: () => void;
  initialReplaceMode?: boolean;
  scope?: "current" | "all";
  onScopeChange?: (scope: "current" | "all") => void;
  canCrossDoc?: boolean;
  placement?: "floating" | "toolbar";
}

const EMPTY: SearchResult = { count: 0, activeIndex: -1 };

// Session-only recent-query history (no localStorage — nothing typed into find outlives the session).
const findHistory: string[] = [];
function rememberQuery(query: string) {
  const value = query.trim();
  if (!value) return;
  const at = findHistory.indexOf(value);
  if (at >= 0) findHistory.splice(at, 1);
  findHistory.unshift(value);
  if (findHistory.length > 12) findHistory.length = 12;
}

// Escape events an open find bar has already claimed, so distraction-free mode does not also exit on them.
export const findEscapeEvents = new WeakSet<Event>();

/** Find/replace state, timing and keyboard rules for one open find bar. */
export function useFindBarModel({
  provider,
  onClose,
  initialReplaceMode = false,
}: Pick<FindBarProps, "provider" | "onClose" | "initialReplaceMode">) {
  const [query, setQuery] = useState("");
  const [replaceText, setReplaceText] = useState("");
  const [result, setResult] = useState<SearchResult>(EMPTY); // provider-owned count + activeIndex
  const [showReplace, setShowReplace] = useState(initialReplaceMode);
  const [matchCase, setMatchCase] = useState(false);
  const [wholeWord, setWholeWord] = useState(false);
  const [regex, setRegex] = useState(false);

  const queryInputRef = useRef<HTMLInputElement>(null);
  const replaceInputRef = useRef<HTMLInputElement>(null);

  const canReplace = !!provider?.canReplace;
  const showCaseToggle = !!provider?.supportsMatchCase;
  const showWordToggle = !!provider?.supportsWholeWord;
  const showRegexToggle = !!provider?.supportsRegex;
  const regexActive = regex && showRegexToggle;
  const regexProblem = regexActive && query !== "" ? searchRegexProblem(query) : null;
  const regexInvalid = regexProblem !== null;

  // Focus + select the query field the moment the bar opens, so keystrokes after Ctrl+F land in the
  // search box, not the document body. useLayoutEffect (not useEffect) runs synchronously before
  // paint — ahead of editors that re-grab focus via requestAnimationFrame on mount (the CodeMirror
  // source editor's autofocus, ProseMirror). The rAF re-assert reclaims focus if such a competitor's
  // callback still fires after us; it only acts when focus actually drifted off the input.
  useLayoutEffect(() => {
    const input = queryInputRef.current;
    if (!input) return;
    input.focus();
    input.select();
    const raf = requestAnimationFrame(() => {
      if (queryInputRef.current === input && document.activeElement !== input) {
        input.focus();
        input.select();
      }
    });
    return () => cancelAnimationFrame(raf);
  }, []);

  useEffect(() => {
    setShowReplace(initialReplaceMode);
  }, [initialReplaceMode]);

  // Escape closes the bar. Bubble phase on the window, like the handler it replaces, so a modal
  // that takes Escape in the capture phase (the Link dialog) keeps Find open beneath it.
  const windowTarget = useRef<EventTarget | null>(typeof window === "undefined" ? null : window);
  useDismiss(
    (_reason, event) => {
      findEscapeEvents.add(event);
      onClose();
    },
    {
      escapeTarget: windowTarget,
      outside: false,
      preventDefault: true,
      stopPropagation: false,
      imeGuard: false,
    },
  );

  // Alt+R toggles regex through a registry scoped to this bar: registered while it is open,
  // dispatching in the bubble phase on the window like the matcher it replaces.
  const regexToggleAvailableRef = useRef(showRegexToggle);
  regexToggleAvailableRef.current = showRegexToggle;
  useEffect(() => {
    const registry = createShortcutRegistry();
    registry.register({
      id: "find.toggle-regex",
      label: "Toggle regular expression",
      chord: "alt+r",
      hidden: true,
      when: () => regexToggleAvailableRef.current,
      allowDefaultPrevented: true,
      allowComposing: true,
      run: () => setRegex((v) => !v),
    });
    return registry.attach(window);
  }, []);

  // Run find when the query or the options change. Provider returns the authoritative
  // {count, activeIndex}; we never compute the active index locally. Non-empty queries are
  // debounced so large docs (and PDF page extraction / DOCX scans) don't run on every keystroke.
  useEffect(() => {
    if (!provider) return;
    let current = true;
    const opts: SearchOptions = { matchCase, wholeWord, regex: regexActive };
    const run = async () => {
      // An invalid pattern matches nothing: clear provider highlights via an empty query.
      const res =
        regexActive && query && searchRegexProblem(query)
          ? await provider.find("", opts)
          : await provider.find(query, opts);
      if (current) setResult(query ? res : EMPTY);
    };
    if (!query) {
      void run();
      return () => {
        current = false;
      };
    }
    const t = setTimeout(run, 180);
    return () => {
      current = false;
      clearTimeout(t);
    };
  }, [query, provider, matchCase, wholeWord, regexActive]);

  // Providers can change their match set without a FindBar action (document undo/redo, external
  // reconciliation). Keep displayed provider-owned count/index synchronized with those changes.
  useEffect(() => {
    if (!provider?.subscribe) return;
    return provider.subscribe((providerQuery, next) => {
      if (providerQuery === query) setResult(query ? next : EMPTY);
    });
  }, [provider, query]);

  const step = async (dir: "next" | "prev") => {
    if (!provider || result.count === 0) return;
    setResult(await (dir === "next" ? provider.next() : provider.prev()));
  };

  // F3 / Shift+F3 (dispatched by the global shortcut when the bar is already open) step the match
  // through the bar itself, so its displayed count/index stays the source of truth. The listener is
  // registered ONCE and reads the latest `step` via a ref (avoids re-subscribing every render).
  const stepRef = useRef(step);
  stepRef.current = step;
  useEffect(() => {
    const onStep = (e: Event) => {
      const dir = (e as CustomEvent<{ dir: number }>).detail?.dir;
      void stepRef.current(dir && dir < 0 ? "prev" : "next");
    };
    window.addEventListener(documentEvent("find-step"), onStep);
    return () => window.removeEventListener(documentEvent("find-step"), onStep);
  }, []);

  const doReplace = async () => {
    if (!provider?.replace) return;
    setResult(await provider.replace(replaceText));
  };
  const doReplaceAll = async () => {
    if (!provider?.replaceAll) return;
    setResult(await provider.replaceAll(replaceText));
  };

  const handleQueryKeyDown = (e: ReactKeyboardEvent) => {
    if (e.key === "Enter") {
      e.preventDefault();
      rememberQuery(query);
      void step(e.shiftKey ? "prev" : "next");
    }
  };
  const handleReplaceKeyDown = (e: ReactKeyboardEvent) => {
    if (e.key === "Enter") {
      e.preventDefault();
      void doReplace();
    }
  };

  return {
    query,
    setQuery,
    replaceText,
    setReplaceText,
    result,
    showReplace,
    setShowReplace,
    matchCase,
    setMatchCase,
    wholeWord,
    setWholeWord,
    regex,
    setRegex,
    queryInputRef,
    replaceInputRef,
    canReplace,
    showCaseToggle,
    showWordToggle,
    showRegexToggle,
    regexProblem,
    regexInvalid,
    findHistory,
    step,
    doReplace,
    doReplaceAll,
    handleQueryKeyDown,
    handleReplaceKeyDown,
  };
}
