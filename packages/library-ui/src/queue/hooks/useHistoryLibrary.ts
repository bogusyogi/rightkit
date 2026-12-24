import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { createShortcutRegistry } from "@rightkit/react-shell";
import type { HistoryRow, Kind } from "../contract.js";
import {
  filterHistoryRows,
  groupHistoryRows,
  mergeHistoryRows,
  type CategoryFilter,
  type HistoryPage,
  type HistorySort,
  type SourceFilter,
} from "../lib/historyPage.js";
import { formatInvokeError } from "../lib/errorMessage.js";
import { createRequestGate } from "../lib/requestGate.js";
import type { InvokeFn } from "../lib/transcriptLoad.js";

export interface HistoryLibraryLabels {
  deleteFailed: (count: number) => string;
  deleteSelected: string;
  /** File name for an exported record that has no title. */
  untitledFileName: string;
}

export interface HistoryLibraryOptions {
  invoke: InvokeFn;
  /** The host's folder dialog for bulk export. */
  pickFolder: () => Promise<string | null | undefined>;
  /** Rows per page requested from the shell. */
  pageSize: number;
  /** The app's words. */
  labels: HistoryLibraryLabels;
}

/**
 * Paged history over `get_history_page`: debounced search, sort, filters, selection,
 * two-step delete and bulk export. Call `loadMore` when the list nears its end (`nearBottom`).
 */
export function useHistoryLibrary({ invoke, pickFolder, pageSize, labels }: HistoryLibraryOptions) {
  const invokeRef = useRef(invoke);
  invokeRef.current = invoke;
  const pickFolderRef = useRef(pickFolder);
  pickFolderRef.current = pickFolder;
  const pageSizeRef = useRef(pageSize);
  pageSizeRef.current = pageSize;
  const labelsRef = useRef(labels);
  labelsRef.current = labels;

  const [query, setQuery] = useState("");
  const [rows, setRows] = useState<HistoryRow[]>([]);
  const [loading, setLoading] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  // Whether the engine holds pages beyond the loaded rows.
  const [hasMore, setHasMore] = useState(false);
  // Matching rows across every page, from the engine's first page.
  const [total, setTotal] = useState<number | null>(null);
  const [deletingId, setDeletingId] = useState<string | null>(null);
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);
  const [kindFilter, setKindFilter] = useState<Kind | "all">("all");
  const [sourceFilter, setSourceFilter] = useState<SourceFilter>("all");
  const [catFilter, setCatFilter] = useState<CategoryFilter>("all");
  const [sortKey, setSortKey] = useState<HistorySort>("newest");
  const [showFilters, setShowFilters] = useState(false);
  const [selectedIds, setSelectedIds] = useState<Set<string>>(new Set());
  // Bulk delete confirmation binds to the selection at arm time — the
  // user changing the selection afterwards must not widen or redirect the
  // confirmed delete onto rows they never confirmed.
  const [confirmBulkDeleteIds, setConfirmBulkDeleteIds] = useState<Set<string> | null>(null);
  const debounceRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  const cursorRef = useRef<string | null>(null);
  const queryRef = useRef("");
  // The engine orders the pages, so the sort travels with every request.
  const sortRef = useRef<HistorySort>("newest");
  const gateRef = useRef(createRequestGate());
  const loadingMoreRef = useRef(false);

  const search = useCallback((q: string) => {
    const generation = gateRef.current.begin();
    queryRef.current = q;
    cursorRef.current = null;
    loadingMoreRef.current = false;
    setLoading(true);
    setErr(null);
    invokeRef
      .current<HistoryPage>("get_history_page", {
        query: q,
        cursor: null,
        limit: pageSizeRef.current,
        sort: sortRef.current,
      })
      .then((page) => {
        if (!gateRef.current.isCurrent(generation)) return;
        cursorRef.current = page.next_cursor;
        setHasMore(Boolean(page.next_cursor));
        setTotal(typeof page.total === "number" ? page.total : null);
        setRows(page.rows);
        setLoading(false);
      })
      .catch((e) => {
        if (!gateRef.current.isCurrent(generation)) return;
        setErr(formatInvokeError(e));
        setRows([]);
        setHasMore(false);
        setTotal(null);
        setLoading(false);
      });
  }, []);

  // Library pages in on scroll: history is unlimited, responses are not.
  const loadMore = useCallback(() => {
    const cursor = cursorRef.current;
    if (!cursor || loadingMoreRef.current) return;
    const generation = gateRef.current.latest();
    loadingMoreRef.current = true;
    invokeRef
      .current<HistoryPage>("get_history_page", {
        query: queryRef.current,
        cursor,
        limit: pageSizeRef.current,
        sort: sortRef.current,
      })
      .then((page) => {
        if (!gateRef.current.isCurrent(generation)) return;
        cursorRef.current = page.next_cursor;
        setHasMore(Boolean(page.next_cursor));
        setRows((current) => mergeHistoryRows(current, page.rows));
      })
      .catch((e) => {
        if (gateRef.current.isCurrent(generation)) setErr(formatInvokeError(e));
      })
      .finally(() => {
        // A superseded page must not clear the flag a newer search or page request set.
        if (gateRef.current.isCurrent(generation)) loadingMoreRef.current = false;
      });
  }, []);

  // Drop a pending debounced search when the Library unmounts.
  useEffect(
    () => () => {
      if (debounceRef.current) clearTimeout(debounceRef.current);
    },
    [],
  );

  // Initial load — empty query returns all rows
  useEffect(() => {
    search("");
  }, [search]);

  // A new order reloads from the engine's first page.
  const appliedSortRef = useRef<HistorySort>("newest");
  useEffect(() => {
    if (appliedSortRef.current === sortKey) return;
    appliedSortRef.current = sortKey;
    sortRef.current = sortKey;
    search(queryRef.current);
  }, [sortKey, search]);

  const changeQuery = useCallback(
    (q: string) => {
      setQuery(q);
      if (debounceRef.current) clearTimeout(debounceRef.current);
      debounceRef.current = setTimeout(() => search(q), 280);
    },
    [search],
  );

  const handleDelete = useCallback(
    async (row: HistoryRow) => {
      if (confirmDeleteId !== row.id) {
        setConfirmDeleteId(row.id);
        return;
      }
      setConfirmDeleteId(null);
      setDeletingId(row.id);
      setErr(null);
      try {
        await invokeRef.current("delete_transcript", { id: row.id });
        setRows((current) => current.filter((item) => item.id !== row.id));
        setTotal((n) => (n === null ? n : n - 1));
        // Selection changed — any armed bulk confirm is stale and disarms.
        setConfirmBulkDeleteIds(null);
        setSelectedIds((s) => {
          const n = new Set(s);
          n.delete(row.id);
          return n;
        });
      } catch (e) {
        setErr(formatInvokeError(e));
      } finally {
        setDeletingId(null);
      }
    },
    [confirmDeleteId],
  );

  const toggleSelect = useCallback((id: string) => {
    // Any selection change disarms a pending bulk delete: the confirmed set
    // is bound to the selection that armed it, never to a later one.
    setConfirmBulkDeleteIds(null);
    setSelectedIds((s) => {
      const n = new Set(s);
      if (n.has(id)) n.delete(id);
      else n.add(id);
      return n;
    });
  }, []);

  const filteredRows = useMemo(
    () => filterHistoryRows(rows, kindFilter, sourceFilter, catFilter),
    [rows, kindFilter, sourceFilter, catFilter],
  );

  // Category grouping only when no specific filters.
  const grouped = useMemo(() => {
    if (kindFilter !== "all" || sourceFilter !== "all" || catFilter !== "all") return null;
    return groupHistoryRows(filteredRows);
  }, [filteredRows, kindFilter, sourceFilter, catFilter]);

  const selectAll = useCallback(() => {
    setConfirmBulkDeleteIds(null);
    setSelectedIds(new Set(filteredRows.map((r) => r.id)));
  }, [filteredRows]);

  const clearSelection = useCallback(() => {
    setConfirmBulkDeleteIds(null);
    setSelectedIds(new Set());
  }, []);

  const bulkDelete = useCallback(async () => {
    if (!selectedIds.size && !confirmBulkDeleteIds?.size) return;
    // Two-step arming, same as the per-row delete: a bulk delete of N
    // transcripts must not fire on a single click or stray Delete key.
    if (!confirmBulkDeleteIds) {
      setConfirmBulkDeleteIds(new Set(selectedIds));
      return;
    }
    // Only the armed set deletes — a selection changed after arming never
    // redirects the confirmed delete onto unconfirmed rows.
    const armed = confirmBulkDeleteIds;
    setConfirmBulkDeleteIds(null);
    const ids = [...armed];
    setErr(null);
    // Per-item failure retention: only ids whose delete actually succeeded
    // leave the list — failures stay visible AND selected so the user sees
    // exactly which transcripts survived.
    const failed = (
      await Promise.all(
        ids.map((id) =>
          invokeRef
            .current("delete_transcript", { id })
            .then(() => null)
            .catch(() => id),
        ),
      )
    ).filter((id): id is string => id !== null);
    const failedSet = new Set(failed);
    setRows((current) => current.filter((r) => !armed.has(r.id) || failedSet.has(r.id)));
    setTotal((n) => (n === null ? n : n - (ids.length - failed.length)));
    setSelectedIds((current) => {
      const next = new Set([...current].filter((id) => !armed.has(id)));
      for (const id of failed) next.add(id);
      return next;
    });
    if (failed.length) {
      setErr(labelsRef.current.deleteFailed(failed.length));
    }
  }, [selectedIds, confirmBulkDeleteIds]);

  // Delete/Backspace bulk-deletes the selection. Bare keys never fire while a
  // field has focus (the registry's typing guard).
  useEffect(() => {
    if (!selectedIds.size) return;
    const registry = createShortcutRegistry();
    registry.register({
      id: "library.delete-selected",
      chord: ["delete", "backspace"],
      label: labelsRef.current.deleteSelected,
      // A held key neither asks nor confirms: each step is a press of its own.
      run: (event) => {
        if (!event.repeat) void bulkDelete();
      },
    });
    return registry.attach(window);
  }, [bulkDelete, selectedIds.size]);

  const bulkExport = useCallback(async () => {
    if (!selectedIds.size) return;
    const dir = await pickFolderRef.current();
    if (!dir) return;
    const ids = [...selectedIds];
    setErr(null);
    try {
      await Promise.all(
        ids.map(async (id) => {
          const detail = await invokeRef.current<{ title?: string | null; text: string; url: string }>(
            "get_transcript",
            { id },
          );
          const name = (detail.title ?? labelsRef.current.untitledFileName)
            .replace(/[^a-zA-Z0-9 _-]/g, "_")
            .slice(0, 60);
          await invokeRef.current("save_transcript_as", {
            id,
            dest: `${dir}/${name} [${id}].txt`,
            format: "txt",
          });
        }),
      );
      setSelectedIds(new Set());
    } catch (e) {
      setErr(formatInvokeError(e));
    }
  }, [selectedIds]);

  // Reset confirm state when rows change (e.g. after search).
  // biome-ignore lint/correctness/useExhaustiveDependencies: rows is the intended trigger, not a value read inside the effect
  useEffect(() => {
    setConfirmDeleteId(null);
    setConfirmBulkDeleteIds(null);
  }, [rows]);

  return {
    query,
    rows,
    filteredRows,
    grouped,
    loading,
    error: err,
    hasMore,
    total,
    deletingId,
    confirmDeleteId,
    selectedIds,
    confirmBulkDelete: confirmBulkDeleteIds !== null,
    kindFilter,
    sourceFilter,
    catFilter,
    sortKey,
    showFilters,
    setShowFilters,
    setKindFilter,
    setSourceFilter,
    setCatFilter,
    setSortKey,
    changeQuery,
    loadMore,
    handleDelete,
    toggleSelect,
    selectAll,
    clearSelection,
    bulkDelete,
    bulkExport,
  };
}
