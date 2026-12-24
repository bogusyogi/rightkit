// What the list does with its rows: copy, correct, delete one, many or every match, keep-period, export
// and the origin filter's options. No wording and no styling: the sentences come from the caller.
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { LibraryOrigin, LibraryRow, LibrarySource } from "../contract.js";
import { readStored, writeStored } from "../host.js";
import { formatRowsPlainText, friendlyAppName, type LibraryExportFields, type PendingConfirm } from "./format.js";
import type { GroupSelection } from "./useGroupSelection.js";
import { collectAllRows, type LibraryFilter } from "./useLibraryQuery.js";

/** Options of the origin filter. */
export interface LibraryOriginFilter {
  /** Sort the options by their `filterKey` (the value sent to the source) instead of by label. Default "label". */
  sortBy?: "label" | "value";
  /** Text of an option, from its value and (when a loaded row has it) its origin. Default: the origin's `label`. */
  optionLabel?: (value: string, origin: LibraryOrigin | undefined) => string;
}

/** One option of the origin filter: `value` is sent as `LibraryQuery.origin`, `label` is shown. */
export interface LibraryFilterOption {
  value: string;
  label: string;
}

/** Every sentence the actions report. The caller words them. */
export interface LibraryActionMessages {
  copied: string;
  copyFailed: (error: string) => string;
  correctionCopied: string;
  correctionSaved: string;
  /** A correction whose row the source no longer has. */
  notFound: string;
  deleted: string;
  deletedMany: (count: number) => string;
  deleteFailed: (failed: number, total: number) => string;
  expiredDeleted: (count: number) => string;
  retentionUpdated: string;
  exported: (count: number) => string;
  /** File name of "Export selected", from the date as YYYY-MM-DD. */
  exportFileName: (date: string) => string;
  /** Heading of the "Export selected" text. */
  exportTitle: string;
  exportFields?: LibraryExportFields;
}

export function useLibraryActions({
  source,
  filter,
  sourceSelection,
  visibleItems,
  selectedIds,
  clearSelection,
  refresh,
  setError: hostSetError,
  shownText,
  messages,
  originFilter,
}: {
  source: LibrarySource;
  filter: LibraryFilter;
  sourceSelection: GroupSelection;
  /** The rows the list renders. */
  visibleItems: LibraryRow[];
  selectedIds: ReadonlySet<string>;
  clearSelection: () => void;
  refresh: () => unknown;
  setError: (message: string) => void;
  /** The text a row shows now, which "copy" takes. */
  shownText: (row: LibraryRow) => string;
  messages: LibraryActionMessages;
  originFilter?: LibraryOriginFilter;
}) {
  const appFilter = filter.origin || "all";
  // The newest setter the host passed, behind one identity, so no callback below holds an old one.
  const errorSink = useRef(hostSetError);
  errorSink.current = hostSetError;
  const setError = useCallback((message: string) => errorSink.current(message), []);
  const [copiedId, setCopiedId] = useState("");
  const [notice, setNotice] = useState("");
  const [pendingConfirm, setPendingConfirm] = useState<PendingConfirm>(null);
  const [dontAskAgain, setDontAskAgain] = useState(false);
  const [editingId, setEditingId] = useState("");
  const [draft, setDraft] = useState("");
  const [retention, setRetentionState] = useState<string>(source.retention?.options[0]?.value ?? "");
  const [retentionSaving, setRetentionSaving] = useState(false);
  // Copied-flash timer: tracked so an unmount clears it instead of writing
  // state on a dead component.
  const copiedTimer = useRef<number | undefined>(undefined);
  // Exact id list for a pending "Delete all" confirmation, captured at
  // request time (a full walk of every matching page — see
  // `collectAllMatching`) so the confirm step deletes precisely what the
  // dialog told the user it would, instead of re-deriving from whatever
  // happens to still be loaded when they click through.
  const pendingDeleteAllIds = useRef<string[]>([]);

  /** Every row the list shows once it is loaded to the end: all matches of the filter, without the
   *  rows of a source that is unchecked. */
  const collectAllMatching = useCallback(
    async () => (await collectAllRows(source, filter)).filter((row) => sourceSelection[row.group ?? ""] !== false),
    [source, filter, sourceSelection],
  );

  useEffect(() => {
    if (!source.retention) return;
    source.retention
      .get()
      .then(setRetentionState)
      .catch((e) => setError(String(e)));
  }, [source]);

  useEffect(() => {
    if (!notice) return;
    const timeout = window.setTimeout(() => setNotice(""), 1800);
    return () => window.clearTimeout(timeout);
  }, [notice]);

  // Clear the pending copied-flash timer on unmount so it can't write state
  // on an unmounted component.
  useEffect(
    () => () => {
      if (copiedTimer.current !== undefined) window.clearTimeout(copiedTimer.current);
    },
    [],
  );

  // The filter sends an origin's `filterKey` (the source's own key, e.g. a raw process name) and shows its
  // `label`; a source that matches on the key never sees the display form. Labels seen once stay known, so
  // a picked origin keeps its label while the filtered list is empty.
  const originLabels = useRef(new Map<string, string>());
  const optionLabel = originFilter?.optionLabel;
  const sortByValue = originFilter?.sortBy === "value";
  const appOptions = useMemo<LibraryFilterOption[]>(() => {
    const options = new Map<string, string>();
    for (const item of visibleItems) {
      if (!item.origin) continue;
      const value = item.origin.filterKey ?? item.origin.label;
      const label = optionLabel ? optionLabel(value, item.origin) : item.origin.label;
      originLabels.current.set(value, label);
      if (!options.has(value)) options.set(value, label);
    }
    if (appFilter !== "all" && !options.has(appFilter)) {
      options.set(appFilter, originLabels.current.get(appFilter) ?? (optionLabel ? optionLabel(appFilter, undefined) : friendlyAppName(appFilter)));
    }
    return Array.from(options, ([value, label]) => ({ value, label })).sort(
      sortByValue
        ? (a, b) => a.value.localeCompare(b.value)
        : (a, b) => a.label.localeCompare(b.label) || a.value.localeCompare(b.value),
    );
  }, [visibleItems, appFilter, optionLabel, sortByValue]);

  const flashCopied = useCallback(async (item: LibraryRow, text: string, notice: string) => {
    try {
      await source.copyText(text);
      setCopiedId(item.id);
      setNotice(notice);
      if (copiedTimer.current !== undefined) window.clearTimeout(copiedTimer.current);
      copiedTimer.current = window.setTimeout(
        () => setCopiedId((current) => (current === item.id ? "" : current)),
        1400,
      );
    } catch (e) {
      setError(messages.copyFailed(String(e)));
    }
  }, [source, messages]);

  const copyItem = useCallback(
    async (item: LibraryRow) => {
      await flashCopied(item, shownText(item), messages.copied);
    },
    [shownText, flashCopied, messages],
  );

  const cancelCorrection = useCallback(() => {
    setEditingId("");
    setDraft("");
  }, []);

  const deleteItem = useCallback(
    async (item: LibraryRow) => {
      try {
        if (!source.remove) return;
        await source.remove(item.id);
        setNotice(messages.deleted);
        setEditingId((current) => {
          if (current === item.id) {
            setDraft("");
            return "";
          }
          return current;
        });
        await refresh();
      } catch (e) {
        setError(String(e));
      }
    },
    [refresh, source, messages],
  );

  // Every bulk-delete path deletes one confirmed, owned id at a time (never a "delete matching"
  // call, which could not tell owned rows from read-only ones); the deletes run in parallel.
  const deleteMany = useCallback(
    async (ids: string[]) => {
      const remove = source.remove;
      if (ids.length === 0 || !remove) return;
      try {
        const results = await Promise.allSettled(ids.map((id) => remove(id)));
        const failed = results.filter((r) => r.status === "rejected").length;
        if (failed > 0) {
          setError(messages.deleteFailed(failed, ids.length));
        } else {
          setNotice(messages.deletedMany(ids.length));
          clearSelection();
        }
        await refresh();
      } catch (e) {
        setError(String(e));
      }
    },
    [clearSelection, refresh, source, messages],
  );

  const changeRetention = useCallback(
    async (next: string, mayDelete = 0) => {
      if (!source.retention) return;
      const previous = retention;
      setRetentionState(next);
      setRetentionSaving(true);
      try {
        const change = await source.retention.set(next, mayDelete);
        if (change.state === "needsConfirm") {
          setRetentionState(previous);
          setDontAskAgain(false);
          setPendingConfirm({ kind: "retention", value: next, count: change.wouldDelete });
          return;
        }
        const { deleted } = change;
        setNotice(deleted > 0 ? messages.expiredDeleted(deleted) : messages.retentionUpdated);
        await refresh();
      } catch (e) {
        // The period may be stored although deleting the old rows failed, so ask the host.
        setRetentionState(await source.retention.get().catch(() => previous));
        setError(String(e));
      } finally {
        setRetentionSaving(false);
      }
    },
    [refresh, retention, source, messages],
  );

  const exportAll = source.exportAll;
  const exportHistory = useCallback(async () => {
    if (!exportAll) return;
    try {
      const count = await exportAll();
      if (count !== null) setNotice(messages.exported(count));
    } catch (e) {
      setError(String(e));
    }
  }, [exportAll, messages]);

  // "Export selected": the selected rows as plain text, written through the source's save dialog.
  const exportSelected = useCallback(async () => {
    const selected = visibleItems.filter((item) => selectedIds.has(item.id));
    if (selected.length === 0 || !source.saveText) return;
    try {
      const saved = await source.saveText(
        messages.exportFileName(new Date().toISOString().slice(0, 10)),
        formatRowsPlainText(selected, messages.exportTitle, messages.exportFields),
      );
      if (!saved) return;
      setNotice(messages.exported(selected.length));
      clearSelection();
    } catch (e) {
      setError(String(e));
    }
  }, [visibleItems, selectedIds, clearSelection, source, messages]);

  const startCorrection = useCallback((item: LibraryRow) => {
    setEditingId(item.id);
    setDraft(item.text);
  }, []);

  const saveCorrection = useCallback(
    async (item: LibraryRow) => {
      const text = draft.trim();
      if (!text) return;
      try {
        if (!source.update) return;
        const saved = await source.update(item.id, text);
        if (!saved) throw new Error(messages.notFound);
        setNotice(messages.correctionSaved);
        cancelCorrection();
        await refresh();
      } catch (e) {
        setError(String(e));
      }
    },
    [draft, cancelCorrection, refresh, source, messages],
  );

  const copyCorrection = useCallback(
    async (item: LibraryRow) => {
      const text = draft.trim();
      if (!text) return;
      await flashCopied(item, text, messages.correctionCopied);
    },
    [draft, flashCopied, messages],
  );

  const requestDelete = useCallback(
    (item: LibraryRow) => {
      if (readStored("skipDeleteConfirm") === "1") void deleteItem(item);
      else {
        setDontAskAgain(false);
        setPendingConfirm({ kind: "delete", row: item });
      }
    },
    [deleteItem],
  );

  // HR-HISTORY-011: "Delete all" means every LOCALLY-OWNED (Mac-origin)
  // record in the current search/date/app/outcome scope — never foreign
  // rows, and never rows hidden by an unchecked source box (those are
  // simply not part of "the current source scope"). Walks every matching
  // page (not just what happens to be loaded) so the confirmation count —
  // and what actually gets deleted — is exact even when history exceeds one
  // page.
  const requestDeleteAll = useCallback(async () => {
    try {
      const matching = await collectAllMatching();
      // A row that arrives while the pages are read moves another one onto the next page.
      const targets = [...new Set(matching.filter((row) => !row.readOnly).map((row) => row.id))];
      if (targets.length === 0) return;
      pendingDeleteAllIds.current = targets;
      setDontAskAgain(false);
      setPendingConfirm({ kind: "clear", count: targets.length });
    } catch (e) {
      setError(String(e));
    }
  }, [collectAllMatching]);

  const requestDeleteSelected = useCallback(() => {
    const ids = visibleItems
      .filter((item) => selectedIds.has(item.id) && !item.readOnly)
      .map((item) => item.id);
    if (ids.length === 0) return;
    setDontAskAgain(false);
    setPendingConfirm({ kind: "selected", ids });
  }, [visibleItems, selectedIds]);

  const confirmPending = useCallback(async () => {
    const pending = pendingConfirm;
    if (!pending) return;
    setPendingConfirm(null);
    if (pending.kind === "delete") {
      if (dontAskAgain) writeStored("skipDeleteConfirm", "1");
      await deleteItem(pending.row);
    } else if (pending.kind === "clear") {
      const ids = pendingDeleteAllIds.current;
      pendingDeleteAllIds.current = [];
      await deleteMany(ids);
    } else if (pending.kind === "retention") {
      await changeRetention(pending.value, pending.count);
    } else {
      await deleteMany(pending.ids);
    }
  }, [pendingConfirm, dontAskAgain, deleteItem, deleteMany, changeRetention]);

  const cancelConfirm = useCallback(() => setPendingConfirm(null), []);

  return {
    originOptions: appOptions,
    notice,
    copiedId,
    copyItem,
    editingId,
    draft,
    setDraft,
    startCorrection,
    cancelCorrection,
    saveCorrection,
    copyCorrection,
    requestDelete,
    requestDeleteAll,
    requestDeleteSelected,
    pendingConfirm,
    dontAskAgain,
    setDontAskAgain,
    confirmPending,
    cancelConfirm,
    retention,
    retentionSaving,
    changeRetention,
    /** Absent when the source cannot export everything. */
    exportAll: exportAll ? exportHistory : undefined,
    exportSelected,
  };
}
