import { useEffect, useMemo, useRef, useState, type KeyboardEvent } from "react";
import { moveIndex } from "@rightkit/platform-ui/headless";
import type { DisplayJob, HistoryRow, JobEvent, JobInfo } from "../contract.js";
import { formatInvokeError } from "../lib/errorMessage.js";
import { applyJobEvent, isTerminalStage } from "../lib/jobState.js";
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
  getJobs: () => Promise<JobInfo[]>;
  onJobUpdate: (listener: (event: { payload: JobEvent }) => void) => Promise<() => void>;
  /** One page of the unfiltered history; `null` asks for the first. */
  getHistoryPage: (cursor: string | null) => Promise<WorkspaceHistoryPage>;
  transcribeSavedMedia: (id: string) => Promise<JobInfo>;
}

type SourceGroups<S> = { active: S[]; recent: S[]; saved: S[] };

/** A workspace list over queue jobs and saved history: rows, filters, selection and paging. */
export function useWorkspaceController<S extends WorkspaceSource>(args: {
  client: WorkspaceClient;
  jobs: DisplayJob[];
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
  const { jobs, requestedId, onSelectionChange, onError, groupSources, mergeRows } = args;
  const clientRef = useRef(args.client);
  clientRef.current = args.client;
  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState<WorkspaceSourceFilter>("all");
  const [selectedId, setSelectedId] = useState<string | null>(requestedId ?? null);
  const [history, setHistory] = useState<HistoryRow[]>([]);
  const [historyLoading, setHistoryLoading] = useState(true);
  const [historyError, setHistoryError] = useState<string | null>(null);
  const [historyCursor, setHistoryCursor] = useState<string | null>(null);
  const [historyLoadingMore, setHistoryLoadingMore] = useState(false);
  // WS-6: attach attempts (transcribe a saved download) are queue jobs that
  // target an existing library row — they never go through add_jobs, so the
  // app-level job reconciliation never inserts them. Track them here: the
  // snapshot supplies attempts already in flight, live events drive them,
  // and the detail view's submit callback registers fresh ones immediately.
  const [attachJobs, setAttachJobs] = useState<Map<string, DisplayJob>>(() => new Map());
  // The snapshot effect runs once; read the latest error sink through a ref.
  const onErrorRef = useRef(onError);
  onErrorRef.current = onError;
  useEffect(() => {
    let live = true;
    clientRef.current
      .getJobs()
      .then((list) => {
        if (!live) return;
        setAttachJobs((cur) => {
          const next = new Map(cur);
          for (const job of list) {
            if (job.attach_to) next.set(job.id, job as DisplayJob);
          }
          return next;
        });
      })
      .catch((e) => onErrorRef.current?.(formatInvokeError(e)));
    return () => {
      live = false;
    };
  }, []);
  useEffect(() => {
    const unlisten = clientRef.current.onJobUpdate((event) => {
      setAttachJobs((cur) => {
        const job = cur.get(event.payload.id);
        if (!job) return cur;
        const next = new Map(cur);
        next.set(event.payload.id, applyJobEvent(job, event.payload));
        return next;
      });
    });
    return () => {
      void unlisten.then((off) => off());
    };
  }, []);
  const trackAttempt = (job: JobInfo) => {
    setAttachJobs((cur) => new Map(cur).set(job.id, job as DisplayJob));
  };
  // Attempts the app-level jobs array already owns win; tracked attempts
  // fill the gap between submit and the next snapshot.
  const mergedJobs = useMemo(() => {
    const known = new Set(jobs.map((job) => job.id));
    const extra = [...attachJobs.values()].filter((job) => !known.has(job.id));
    return extra.length ? [...extra, ...jobs] : jobs;
  }, [jobs, attachJobs]);
  const attemptByTarget = useMemo(() => {
    const map = new Map<string, DisplayJob>();
    for (const job of mergedJobs) {
      if (job.attach_to && !isTerminalStage(job.stage)) map.set(job.attach_to, job);
    }
    return map;
  }, [mergedJobs]);
  const historyIds = useMemo(() => new Set(history.map((row) => row.id)), [history]);
  const completedKey = jobs
    .filter((job) => job.stage === "done")
    .map((job) => job.id)
    .sort()
    .join("|");
  // An attach attempt reaching done means its target row's transcript
  // surfaces changed — refetch history so the item shows them.
  const attachDoneKey = [...attachJobs.values()]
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
    clientRef.current
      .getHistoryPage(null)
      .then((page) => {
        if (current) {
          setHistory(page.rows);
          setHistoryCursor(page.next_cursor);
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
  }, [completedKey, attachDoneKey]);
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
    const groups = groupSources(mergedJobs, history);
    return [...groups.active, ...groups.recent, ...groups.saved];
  }, [mergedJobs, history, groupSources]);
  const sources = useMemo(() => {
    const statusFilter = isStatusFilter(filter) ? filter : "all";
    const groups = groupSources(mergedJobs, history, query, statusFilter);
    return [...groups.active, ...groups.recent, ...groups.saved].filter((source) =>
      matchesSourceFilter(source, filter),
    );
  }, [filter, history, mergedJobs, query, groupSources]);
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
    const preferred = selectWorkbenchJobId(mergedJobs, null);
    setSelectedId(
      allSources.some((source) => source.id === preferred)
        ? preferred
        : (allSources[0]?.id ?? null),
    );
  }, [allSources, historyLoading, mergedJobs, requestedId, selectedId]);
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
  /** Set for a saved row the history still holds: transcribes it and tracks the attempt. */
  const transcribeSelected =
    selectedSource?.type === "saved" && historyIds.has(selectedSource.id)
      ? () => {
          void clientRef.current
            .transcribeSavedMedia(selectedSource.id)
            .then((job) => trackAttempt(job))
            .catch((cause) => onError?.(String(cause)));
        }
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
    historyIds,
    historyLoading,
    historyError,
    historyCursor,
    historyLoadingMore,
    loadMoreHistory,
    mergedJobs,
    attemptByTarget,
    trackAttempt,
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
