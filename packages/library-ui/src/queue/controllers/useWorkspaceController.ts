import { useEffect, useMemo, useRef, useState, type KeyboardEvent } from "react";
import { moveIndex } from "@rightkit/platform-ui/headless";
import type { DisplayJob, HistoryRow, JobInfo } from "../contract.js";
import { isTerminalStage } from "../lib/jobState.js";
import { selectWorkbenchJobId } from "../lib/workbench.js";
import {
  DEFAULT_WORKSPACE_LABELS,
  LIST_KEY_MOVES,
  isStatusFilter,
  matchesSourceFilter,
  sourceSections,
  type WorkspaceLabels,
  type WorkspaceSource,
  type WorkspaceSourceFilter,
  type WorkspaceStatusFilter,
} from "../lib/workspaceSources.js";

export interface WorkspaceHistoryPage {
  rows: HistoryRow[];
  next_cursor: string | null;
}

export interface WorkspaceClient {
  /** One page of the unfiltered history; `null` asks for the first. */
  getHistoryPage: (cursor: string | null) => Promise<WorkspaceHistoryPage>;
  transcribeSavedMedia: (id: string) => Promise<JobInfo>;
}

type SourceGroups<S> = { active: S[]; recent: S[]; saved: S[] };

/** A workspace list over queue jobs and saved history: rows, filters, selection and paging. */
export function useWorkspaceController<S extends WorkspaceSource>(args: {
  client: WorkspaceClient;
  jobs: DisplayJob[];
  /** Adds an accepted job to the queue store that owns `jobs`. */
  insertJobs: (added: JobInfo[]) => void;
  requestedId?: string | null;
  onSelectionChange?: (id: string | null) => void;
  onError: (message: string) => void;
  /** Builds the list rows from jobs and history (search and status filter). */
  groupSources: (
    jobs: DisplayJob[],
    history: HistoryRow[],
    query?: string,
    filter?: WorkspaceStatusFilter,
  ) => SourceGroups<S>;
  /** Appends a history page to the loaded rows. */
  mergeRows: (current: HistoryRow[], incoming: HistoryRow[]) => HistoryRow[];
  labels?: Partial<WorkspaceLabels>;
}) {
  const { jobs, insertJobs, requestedId, onSelectionChange, onError, groupSources, mergeRows } = args;
  const clientRef = useRef(args.client);
  clientRef.current = args.client;
  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState<WorkspaceSourceFilter>("all");
  const [selectedId, setSelectedId] = useState<string | null>(requestedId ?? null);
  const [history, setHistory] = useState<HistoryRow[]>([]);
  const lastRowRef = useRef<string | undefined>(undefined);
  lastRowRef.current = history[history.length - 1]?.id;
  const [historyLoading, setHistoryLoading] = useState(true);
  const [historyError, setHistoryError] = useState<string | null>(null);
  const [historyCursor, setHistoryCursor] = useState<string | null>(null);
  const [historyLoadingMore, setHistoryLoadingMore] = useState(false);
  // Attach attempts (transcribe a saved download) are queue jobs that target an existing library row.
  const attemptByTarget = useMemo(() => {
    const map = new Map<string, DisplayJob>();
    for (const job of jobs) {
      if (job.attach_to && !isTerminalStage(job.stage)) map.set(job.attach_to, job);
    }
    return map;
  }, [jobs]);
  // A finished attempt wrote into its download's row and has no record of its own.
  const listedJobs = useMemo(
    () => jobs.filter((job) => !(job.attach_to && job.stage === "done")),
    [jobs],
  );
  const completedKey = jobs
    .filter((job) => job.stage === "done")
    .map((job) => job.id)
    .sort()
    .join("|");
  useEffect(() => {
    if (requestedId) setSelectedId(requestedId);
  }, [requestedId]);
  // biome-ignore lint/correctness/useExhaustiveDependencies: membership changes refresh saved source metadata
  useEffect(() => {
    let current = true;
    setHistoryLoading(true);
    // Reloads as far as the list was loaded, so a row from a later page stays in it.
    const lastRow = lastRowRef.current;
    const reload = async () => {
      let page = await clientRef.current.getHistoryPage(null);
      let rows = page.rows;
      while (current && page.next_cursor && lastRow && !rows.some((row) => row.id === lastRow)) {
        page = await clientRef.current.getHistoryPage(page.next_cursor);
        rows = mergeRows(rows, page.rows);
      }
      return { rows, cursor: page.next_cursor };
    };
    reload()
      .then(({ rows, cursor }) => {
        if (current) {
          setHistory(rows);
          setHistoryCursor(cursor);
          setHistoryError(null);
        }
      })
      .catch((cause) => {
        if (current) setHistoryError(String(cause));
      })
      .finally(() => {
        if (current) setHistoryLoading(false);
      });
    return () => {
      current = false;
    };
  }, [completedKey]);
  const loadMoreHistory = () => {
    if (!historyCursor || historyLoadingMore) return;
    setHistoryLoadingMore(true);
    clientRef.current
      .getHistoryPage(historyCursor)
      .then((page) => {
        setHistory((rows) => mergeRows(rows, page.rows));
        setHistoryCursor(page.next_cursor);
      })
      .catch((cause) => setHistoryError(String(cause)))
      .finally(() => setHistoryLoadingMore(false));
  };
  // Search and filters run client-side over loaded rows, so while one is
  // active keep pulling pages until the whole library is searchable.
  // biome-ignore lint/correctness/useExhaustiveDependencies: loadMoreHistory closes over the same cursor state
  useEffect(() => {
    if ((query.trim() || filter !== "all") && historyCursor && !historyLoadingMore) {
      loadMoreHistory();
    }
  }, [query, filter, historyCursor, historyLoadingMore]);
  const allSources = useMemo(() => {
    const groups = groupSources(listedJobs, history);
    return [...groups.active, ...groups.recent, ...groups.saved];
  }, [listedJobs, history, groupSources]);
  const sources = useMemo(() => {
    const statusFilter = isStatusFilter(filter) ? filter : "all";
    const groups = groupSources(listedJobs, history, query, statusFilter);
    return [...groups.active, ...groups.recent, ...groups.saved].filter((source) =>
      matchesSourceFilter(source, filter),
    );
  }, [filter, history, listedJobs, query, groupSources]);
  const selectedSource = allSources.find((source) => source.id === selectedId) ?? null;
  const selectedJob = selectedSource?.type === "queue" ? selectedSource.job : null;
  const selectedMetadata = history.find((row) => row.id === selectedId);
  const showDetail =
    selectedSource && (selectedSource.type === "saved" || selectedJob?.stage === "done");
  useEffect(() => {
    if (
      (selectedId && allSources.some((source) => source.id === selectedId)) ||
      (requestedId === selectedId && historyLoading)
    )
      return;
    // The selected attempt finished: show the download it belongs to.
    const target = jobs.find((job) => job.id === selectedId)?.attach_to;
    const preferred =
      target && allSources.some((source) => source.id === target)
        ? target
        : selectWorkbenchJobId(listedJobs, null);
    setSelectedId(
      allSources.some((source) => source.id === preferred)
        ? preferred
        : (allSources[0]?.id ?? null),
    );
  }, [allSources, historyLoading, jobs, listedJobs, requestedId, selectedId]);
  const select = (id: string | null) => {
    setSelectedId(id);
    onSelectionChange?.(id);
  };
  const labels = args.labels;
  const sections = useMemo(
    () => sourceSections(sources, history, { ...DEFAULT_WORKSPACE_LABELS, ...labels }),
    [sources, history, labels],
  );
  /** Arrow, Home and End on a source list: move the selection, clamped at both ends. */
  const moveSelection = (event: KeyboardEvent<HTMLElement>) => {
    const move = LIST_KEY_MOVES[event.key];
    if (!move) return;
    event.preventDefault();
    const index = sources.findIndex((source) => source.id === selectedId);
    const next = sources[moveIndex(index, sources.length, move, false)];
    if (next) select(next.id);
  };
  const submittingTargets = useRef(new Set<string>());
  /** Transcribes a saved download into its own row and tracks the attempt; a second call while one is being submitted does nothing. */
  const transcribeSaved = (targetId: string) => {
    const submitting = submittingTargets.current;
    if (submitting.has(targetId)) return;
    submitting.add(targetId);
    void clientRef.current
      .transcribeSavedMedia(targetId)
      .then((job) => insertJobs([job]))
      .catch((cause) => onError?.(String(cause)))
      .finally(() => submitting.delete(targetId));
  };
  /** Set for a finished row, also while it is listed as a queue job. */
  const transcribeSelected =
    selectedSource &&
    (selectedSource.type === "saved" || selectedSource.job.stage === "done")
      ? () => transcribeSaved(selectedSource.id)
      : undefined;

  return {
    query,
    setQuery,
    filter,
    setFilter,
    selectedId,
    select,
    moveSelection,
    history,
    historyLoading,
    historyError,
    historyCursor,
    historyLoadingMore,
    loadMoreHistory,
    attemptByTarget,
    transcribeSaved,
    allSources,
    sources,
    sections,
    selectedSource,
    selectedJob,
    selectedMetadata,
    showDetail,
    transcribeSelected,
  };
}
