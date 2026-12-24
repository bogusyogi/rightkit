// Folder text search as the panel drives it: batches, cancellation, the active match and keyboard
// movement. The host renders the query field, the results list and each match with the ids built
// from `idPrefix`: `-query`, `-results` and `-match-<index>`.
import { useCallback, useEffect, useId, useRef, useState, type KeyboardEvent } from "react";
import { parseHostError } from "@rightkit/document-core/state/tauriBridge";
import {
  applyFolderSearchBatch,
  beginFolderSearch,
  IDLE_FOLDER_SEARCH,
  flattenFolderSearchRows,
  groupFolderSearchHits,
  type FolderSearchOptions,
  type FolderSearchState,
} from "./folderSearchModel.js";
import {
  cancelFolderSearch,
  folderSearchAvailable,
  listenFolderSearchBatches,
  startFolderSearch,
} from "./folderSearchClient.js";
import { notices } from "../../../notices.js";

export function useFolderSearchPanelModel({
  folderPath,
  onOpenMatch,
  emptyQueryMessage,
}: {
  folderPath: string;
  onOpenMatch: (path: string, line: number, query: string, options: FolderSearchOptions) => void;
  emptyQueryMessage: string;
}) {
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
  const groups = groupFolderSearchHits(state.hits);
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
      setState({ ...IDLE_FOLDER_SEARCH, status: "error", error: emptyQueryMessage });
      return;
    }
    if (!folderSearchAvailable()) {
      setState({ ...IDLE_FOLDER_SEARCH, status: "error", error: notices().folderSearchUnavailable });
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
  }, [folderPath, options, queryText, emptyQueryMessage]);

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

  return {
    idPrefix,
    queryText,
    setQueryText,
    options,
    setOptions,
    state,
    activeIndex,
    setActiveIndex,
    activeRow,
    groups,
    running,
    optionId,
    startSearch,
    stopSearch,
    openRow,
    onQueryKeyDown,
    onResultsKeyDown,
  };
}
