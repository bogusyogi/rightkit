import { useCallback, useEffect, useId, useRef, useState, type KeyboardEvent } from "react";
import { MagnifyingGlass } from "@phosphor-icons/react/dist/icons/MagnifyingGlass";
import { parseHostError } from "@rightkit/document-core/state/tauriBridge";
import {
  applyFolderSearchBatch,
  beginFolderSearch,
  IDLE_FOLDER_SEARCH,
  fileNameOf,
  flattenFolderSearchRows,
  folderSearchSkipNote,
  folderSearchSummary,
  splitHighlight,
  type FolderSearchOptions,
  type FolderSearchState,
} from "./folderSearchModel.js";
import {
  cancelFolderSearch,
  FOLDER_SEARCH_UNAVAILABLE,
  folderSearchAvailable,
  listenFolderSearchBatches,
  startFolderSearch,
} from "./folderSearchClient.js";

export interface FolderSearchPanelProps {
  /** The folder open in the sidebar, as the host spells it. */
  folderPath: string;
  /** Open the file at the line and show the match, using the app's find or go-to-line path. */
  onOpenMatch: (path: string, line: number, query: string, options: FolderSearchOptions) => void;
}

const inputClass =
  "flex h-8 min-w-0 flex-1 items-center gap-2 rounded-lg border border-line bg-panel pl-3 pr-2 transition-colors focus-within:border-copper/60";
const fieldClass =
  "min-w-0 flex-1 bg-transparent text-chrome-md text-paper placeholder:text-muted-2 focus-visible:outline focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-copper-hi";
const buttonClass =
  "h-8 shrink-0 rounded-lg border border-line bg-panel px-3 text-chrome-md text-paper transition-colors hover:border-copper/60 focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-copper-hi disabled:opacity-50";
const toggleClass = (pressed: boolean) =>
  `${buttonClass} ${pressed ? "border-copper text-copper-hi" : ""}`;

/**
 * Search the text inside every text file of the open folder. Results stream in by batch and are
 * grouped by file. Up and Down move through the matches, Enter opens the active one, and Stop ends
 * the search. Only text formats are read; PDF and Word files are never searched.
 */
export function FolderSearchPanel({ folderPath, onOpenMatch }: FolderSearchPanelProps) {
  const idPrefix = useId();
  const [queryText, setQueryText] = useState("");
  const [options, setOptions] = useState<FolderSearchOptions>({ matchCase: false, wholeWord: false, pattern: false });
  const [state, setState] = useState<FolderSearchState>(IDLE_FOLDER_SEARCH);
  const [activeIndex, setActiveIndex] = useState(0);
  // The query and options that produced the results on screen; opening a match uses these.
  const ranRef = useRef<{ query: string; options: FolderSearchOptions } | null>(null);
  const nextIdRef = useRef(0);
  const stateRef = useRef(state);
  stateRef.current = state;

  const rows = flattenFolderSearchRows(state.hits);
  const activeRow = rows.length > 0 ? rows[Math.min(activeIndex, rows.length - 1)] : undefined;
  const running = state.status === "running" || state.status === "stopping";
  const optionId = (index: number) => `${idPrefix}-match-${index}`;

  // One listener for every batch. Batches for other searches are ignored by applyFolderSearchBatch.
  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void listenFolderSearchBatches(({ searchId, batch }) => {
      setState((current) => applyFolderSearchBatch(current, searchId, batch));
    }).then((stop) => {
      if (disposed) stop();
      else unlisten = stop;
    });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  // Stop a running search when the panel unmounts or the folder changes.
  useEffect(() => {
    return () => {
      const current = stateRef.current;
      if (current.searchId !== null && (current.status === "running" || current.status === "stopping")) {
        void cancelFolderSearch(current.searchId);
      }
    };
  }, [folderPath]);

  useEffect(() => {
    setState(IDLE_FOLDER_SEARCH);
    ranRef.current = null;
    setActiveIndex(0);
  }, [folderPath]);

  useEffect(() => {
    setActiveIndex((index) => Math.min(index, Math.max(0, rows.length - 1)));
  }, [rows.length]);

  useEffect(() => {
    document.getElementById(`${idPrefix}-match-${activeIndex}`)?.scrollIntoView({ block: "nearest" });
  }, [activeIndex, idPrefix]);

  const startSearch = useCallback(async () => {
    const query = queryText;
    if (query.length === 0) {
      setState({ ...IDLE_FOLDER_SEARCH, status: "error", error: "Type some text to search for." });
      return;
    }
    if (!folderSearchAvailable()) {
      setState({ ...IDLE_FOLDER_SEARCH, status: "error", error: FOLDER_SEARCH_UNAVAILABLE });
      return;
    }
    const previous = stateRef.current;
    if (previous.searchId !== null && (previous.status === "running" || previous.status === "stopping")) {
      void cancelFolderSearch(previous.searchId);
    }
    nextIdRef.current += 1;
    const searchId = nextIdRef.current;
    ranRef.current = { query, options };
    setActiveIndex(0);
    setState(beginFolderSearch(searchId));
    try {
      await startFolderSearch(searchId, folderPath, query, options);
    } catch (error) {
      const message = parseHostError(error).message;
      setState((current) =>
        current.searchId === searchId
          ? { ...IDLE_FOLDER_SEARCH, status: "error", error: message }
          : current,
      );
    }
  }, [folderPath, options, queryText]);

  const stopSearch = useCallback(async () => {
    const current = stateRef.current;
    if (current.searchId === null || (current.status !== "running" && current.status !== "stopping")) {
      return;
    }
    setState((latest) => ({ ...latest, status: "stopping" }));
    try {
      await cancelFolderSearch(current.searchId);
    } catch (error) {
      const message = parseHostError(error).message;
      setState((latest) => ({ ...latest, status: "error", error: message }));
    }
  }, []);

  const openRow = (index: number) => {
    const row = rows[index];
    const ran = ranRef.current;
    if (!row || !ran) return;
    onOpenMatch(row.path, row.match.line, ran.query, ran.options);
  };

  const onQueryKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (event.key === "Enter") {
      event.preventDefault();
      void startSearch();
    } else if (event.key === "ArrowDown" && rows.length > 0) {
      event.preventDefault();
      document.getElementById(`${idPrefix}-results`)?.focus();
    }
  };

  const onResultsKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (rows.length === 0) return;
    if (event.key === "ArrowDown") {
      event.preventDefault();
      setActiveIndex((index) => Math.min(index + 1, rows.length - 1));
    } else if (event.key === "ArrowUp") {
      event.preventDefault();
      setActiveIndex((index) => Math.max(index - 1, 0));
    } else if (event.key === "Home") {
      event.preventDefault();
      setActiveIndex(0);
    } else if (event.key === "End") {
      event.preventDefault();
      setActiveIndex(rows.length - 1);
    } else if (event.key === "Enter") {
      event.preventDefault();
      openRow(Math.min(activeIndex, rows.length - 1));
    } else if (event.key === "Escape") {
      event.preventDefault();
      document.getElementById(`${idPrefix}-query`)?.focus();
    }
  };

  const skipNote = state.status === "idle" ? "" : folderSearchSkipNote(state.stats);
  const showSummary = state.status !== "idle" && state.status !== "error";
  let runningRow = 0;

  return (
    <section aria-label="Search text in this folder" className="flex flex-col gap-2 px-2 pb-2">
      <p className="text-chrome-md text-muted-2">
        Searches every text file in this folder and its subfolders. PDF and Word files are not searched.
      </p>
      <form
        className="flex items-center gap-2"
        onSubmit={(event) => {
          event.preventDefault();
          void startSearch();
        }}
      >
        <label htmlFor={`${idPrefix}-query`} className="sr-only">
          Text to find in this folder
        </label>
        <div className={inputClass}>
          <MagnifyingGlass aria-hidden="true" className="shrink-0 text-muted-2" size={14} />
          <input
            id={`${idPrefix}-query`}
            type="text"
            value={queryText}
            placeholder="Find text in files"
            autoComplete="off"
            spellCheck={false}
            className={fieldClass}
            onChange={(event) => setQueryText(event.target.value)}
            onKeyDown={onQueryKeyDown}
            aria-describedby={`${idPrefix}-status ${idPrefix}-error`}
          />
        </div>
        {running ? (
          <button
            type="button"
            className={buttonClass}
            onClick={() => void stopSearch()}
            disabled={state.status === "stopping"}
          >
            Stop search
          </button>
        ) : (
          <button type="submit" className={buttonClass} disabled={queryText.length === 0}>
            Search
          </button>
        )}
      </form>
      {state.status === "error" && state.error ? (
        <p id={`${idPrefix}-error`} role="alert" className="text-chrome-md text-copper-hi">
          {state.error}
        </p>
      ) : null}
      <div className="flex flex-wrap items-center gap-2" role="group" aria-label="Search options">
        <button
          type="button"
          aria-pressed={options.matchCase}
          className={toggleClass(options.matchCase)}
          onClick={() => setOptions((o) => ({ ...o, matchCase: !o.matchCase }))}
        >
          Match case
        </button>
        <button
          type="button"
          aria-pressed={options.wholeWord}
          className={toggleClass(options.wholeWord)}
          onClick={() => setOptions((o) => ({ ...o, wholeWord: !o.wholeWord }))}
        >
          Whole word
        </button>
        <button
          type="button"
          aria-pressed={options.pattern}
          className={toggleClass(options.pattern)}
          onClick={() => setOptions((o) => ({ ...o, pattern: !o.pattern }))}
        >
          Pattern (regular expression)
        </button>
      </div>
      <p id={`${idPrefix}-status`} role="status" aria-live="polite" className="text-chrome-md text-muted-2">
        {showSummary ? folderSearchSummary(state) : null}
        {skipNote ? ` ${skipNote}` : null}
      </p>
      {state.hits.length > 0 ? (
        <div
          id={`${idPrefix}-results`}
          role="listbox"
          tabIndex={0}
          aria-label="Search results"
          aria-activedescendant={activeRow ? optionId(activeIndex) : undefined}
          onKeyDown={onResultsKeyDown}
          className="max-h-[60vh] overflow-y-auto rounded-lg border border-line focus-visible:outline focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-copper-hi"
        >
          {state.hits.map((hit) => {
            const name = fileNameOf(hit.path);
            return (
              <div key={hit.path} role="group" aria-label={name}>
                <div className="truncate px-2 pb-1 pt-2 text-chrome-md text-paper" title={hit.path}>
                  {name}
                  <span className="ml-2 text-muted-2">{hit.matches.length}</span>
                </div>
                {hit.matches.map((match) => {
                  const index = runningRow;
                  runningRow += 1;
                  const parts = splitHighlight(match);
                  const active = index === activeIndex;
                  return (
                    <div
                      key={`${hit.path}:${match.line}:${match.start}:${index}`}
                      id={optionId(index)}
                      role="option"
                      aria-selected={active}
                      className={`flex cursor-pointer gap-2 px-2 py-1 text-chrome-md ${active ? "bg-panel text-paper" : "text-muted-2"}`}
                      onClick={() => {
                        setActiveIndex(index);
                        openRow(index);
                      }}
                    >
                      <span className="w-10 shrink-0 text-right tabular-nums text-muted-2">
                        {match.line}
                      </span>
                      <span className="min-w-0 truncate">
                        {parts.before}
                        <mark className="rounded-sm bg-copper/25 text-paper">{parts.marked}</mark>
                        {parts.after}
                      </span>
                    </div>
                  );
                })}
              </div>
            );
          })}
        </div>
      ) : null}
    </section>
  );
}
