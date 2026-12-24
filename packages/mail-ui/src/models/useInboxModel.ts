// The inbox list: what it shows, selection, search filters, paging, the virtual rows and the
// attachment preview opened from a row. The host draws every part.
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type RefObject } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import { useAppStore } from "../store/index.js";
import { useInboxAttachmentPreview } from "../hooks/useInboxAttachmentPreview.js";
import { useSearchCoverage } from "../hooks/useSearchCoverage.js";
import { FOLDER_LABEL, keyOf, computeListSource, hasInboxCategories } from "../lib/mail.js";
import type { Thread } from "../lib/ipc.js";
import { actionScope } from "../lib/folderActions.js";
import {
  INBOX_SEARCH_OPERATORS,
  inboxCategoryTabs,
  inboxEmptyState,
  inboxFolderBanner,
  inboxToolbarModel,
  type InboxEmptyStateInput,
  type InboxToolbarInput,
} from "./inboxParts.js";

export type InboxSection = "unread" | "starred" | "rest";
export type InboxListItem =
  | { kind: "header"; section: InboxSection }
  | { kind: "row"; thread: Thread; rowIndex: number; /** This row holds the keyboard focus. */ focused: boolean };

export interface InboxModelOptions {
  /** The element that scrolls the list. */
  scrollRef: RefObject<HTMLDivElement | null>;
  /** Estimated pixel heights of the host's rows, used before they are measured. */
  rowSize?: { header: number; row: number; rowWithAttachments: number };
}

const ROW_SIZE = { header: 34, row: 40, rowWithAttachments: 56 };

export function useInboxModel({ scrollRef, rowSize = ROW_SIZE }: InboxModelOptions) {
  const threads = useAppStore((s) => s.threads);
  const threadTotal = useAppStore((s) => s.threadTotal);
  const results = useAppStore((s) => s.results);
  const query = useAppStore((s) => s.query);
  const unreadOnly = useAppStore((s) => s.unreadOnly);
  const setUnreadOnly = useAppStore((s) => s.setUnreadOnly);
  const sortMode = useAppStore((s) => s.sortMode);
  const setSortMode = useAppStore((s) => s.setSortMode);
  const multiInbox = useAppStore((s) => s.multiInbox);
  const selected = useAppStore((s) => s.selected);
  const setSelected = useAppStore((s) => s.setSelected);
  const focusIdx = useAppStore((s) => s.focusIdx);
  const folder = useAppStore((s) => s.folder);
  const listSnoozeOpen = useAppStore((s) => s.listSnoozeOpen);
  const setListSnoozeOpen = useAppStore((s) => s.setListSnoozeOpen);
  const runRelabel = useAppStore((s) => s.runRelabel);
  const snoozeRows = useAppStore((s) => s.snoozeRows);
  const unsnoozeRows = useAppStore((s) => s.unsnoozeRows);
  const accounts = useAppStore((s) => s.accounts);
  const activeAccount = useAppStore((s) => s.activeAccount);
  const busy = useAppStore((s) => s.busy);
  const setErr = useAppStore((s) => s.setErr);
  const view = useAppStore((s) => s.view);
  const openThread = useAppStore((s) => s.openThread);
  const readingPane = useAppStore((s) => s.readingPane);
  const category = useAppStore((s) => s.category);
  const setCategory = useAppStore((s) => s.setCategory);
  const setOpenThread = useAppStore((s) => s.setOpenThread);
  const setQuery = useAppStore((s) => s.setQuery);
  const searchHere = useAppStore((s) => s.searchHere);
  const setSearchHere = useAppStore((s) => s.setSearchHere);
  const searchNewest = useAppStore((s) => s.searchNewest);
  const setSearchNewest = useAppStore((s) => s.setSearchNewest);
  const setView = useAppStore((s) => s.setView);
  const clientIdSet = useAppStore((s) => s.clientIdSet);
  const clientSecretSet = useAppStore((s) => s.clientSecretSet);
  const searching = useAppStore((s) => s.searching);
  const noMoreOlder = useAppStore((s) => s.noMoreOlder);
  const loadingOlder = useAppStore((s) => s.loadingOlder);
  const threadsLoading = useAppStore((s) => s.threadsLoading);
  const loadOlderMessages = useAppStore((s) => s.loadOlderMessages);
  const labels = useAppStore((s) => s.labels);
  const activeLabel = useAppStore((s) => s.activeLabel);
  const run = useAppStore((s) => s.run);
  const saveAndScan = useAppStore((s) => s.saveAndScan);
  const toggleSelectAll = useAppStore((s) => s.toggleSelectAll);
  const runBulk = useAppStore((s) => s.runBulk);
  const labelNameById = useMemo(() => new Map(labels.map((l) => [l.id, l.name])), [labels]);
  const currentScopeLabel = activeLabel ?? FOLDER_LABEL[folder];
  const labelNameOf = useCallback(
    (id: string) => {
      if (
        id === currentScopeLabel ||
        id === "INBOX" ||
        id === "UNREAD" ||
        id === "IMPORTANT" ||
        id === "CHAT" ||
        id.startsWith("CATEGORY_")
      ) {
        return "";
      }
      return labelNameById.get(id) ?? id;
    },
    [currentScopeLabel, labelNameById],
  );
  const attachments = useInboxAttachmentPreview({ saveAndScan, setErr });
  const { coverage, dismissCoverageBanner } = useSearchCoverage({ activeAccount, searchActive: !!query.trim() });
  const credsSet = clientIdSet && clientSecretSet;
  const isInboxView = !activeLabel && (folder === "all" || folder === "inbox");
  const hasCategories = useMemo(() => hasInboxCategories(labels), [labels]);
  const showTabs = isInboxView && view === "inbox" && hasCategories;
  const listVisible = !openThread || readingPane;
  const labelById = useMemo(() => new Map(labels.map((l) => [l.id, l])), [labels]);
  const queryTokens = useMemo(() => query.split(/\s+/).filter(Boolean), [query]);
  const hasOp = (op: string) => queryTokens.includes(op);
  const toggleOp = (op: string) => {
    setQuery((queryTokens.includes(op) ? queryTokens.filter((t) => t !== op) : [...queryTokens, op]).join(" "));
    setOpenThread(null);
  };
  const listSource = useMemo(
    () => computeListSource(threads, results, query, unreadOnly, sortMode),
    [threads, results, query, unreadOnly, sortMode],
  );
  // The local count of this scope; a search has only the rows loaded so far.
  const activeScopeTotal = query.trim()
    ? listSource.length
    : Math.max(threadTotal ?? 0, listSource.length);
  const totalMore = !!query.trim() && listSource.length >= 200 && !noMoreOlder;
  const pageEnd = listSource.length;
  const selectedRefs = useMemo(
    () =>
      listSource
        .filter((t) => selected.has(keyOf(t)))
        .map((t) => ({ account_id: t.account_id, thread_id: t.thread_id })),
    [listSource, selected],
  );
  const allSelected = useMemo(
    () => listSource.length > 0 && listSource.every((t) => selected.has(keyOf(t))),
    [listSource, selected],
  );
  const someSelected = selected.size > 0;
  const selectedImportant = useMemo(
    () => listSource.every((t) => !selected.has(keyOf(t)) || t.important),
    [listSource, selected],
  );
  // The list's date picker belongs to a selection.
  useEffect(() => {
    if (!someSelected && listSnoozeOpen) setListSnoozeOpen(false);
  }, [someSelected, listSnoozeOpen, setListSnoozeOpen]);
  // Flatten the grouped and flat modes into one virtualizer item stream.
  const listGrouped = multiInbox && !query.trim() && listSource.length > 0;
  const listItems = useMemo<InboxListItem[]>(() => {
    if (!listGrouped) {
      return listSource.map((thread, rowIndex) => ({ kind: "row" as const, thread, rowIndex, focused: rowIndex === focusIdx }));
    }
    const items: InboxListItem[] = [];
    const section = (id: InboxSection, predicate: (t: Thread) => boolean) => {
      const rows = listSource.map((thread, rowIndex) => ({ thread, rowIndex })).filter((r) => predicate(r.thread));
      if (rows.length === 0) return;
      items.push({ kind: "header", section: id });
      for (const r of rows) items.push({ kind: "row", thread: r.thread, rowIndex: r.rowIndex, focused: r.rowIndex === focusIdx });
    };
    section("unread", (t) => t.unread);
    section("starred", (t) => !t.unread && t.starred);
    section("rest", (t) => !t.unread && !t.starred);
    return items;
  }, [listGrouped, listSource, focusIdx]);
  const flatIndexOfRow = useMemo(() => {
    const m = new Map<number, number>();
    listItems.forEach((it, i) => {
      if (it.kind === "row") m.set(it.rowIndex, i);
    });
    return m;
  }, [listItems]);
  const [listAnchor, setListAnchor] = useState<HTMLDivElement | null>(null);
  const [scrollMargin, setScrollMargin] = useState(0);
  // eslint-disable-next-line react-hooks/incompatible-library
  const rowVirtualizer = useVirtualizer({
    count: listItems.length,
    getScrollElement: () => scrollRef.current,
    estimateSize: (i) => {
      const it = listItems[i];
      if (!it || it.kind === "header") return rowSize.header;
      return it.thread.attachment_names.length > 0 ? rowSize.rowWithAttachments : rowSize.row;
    },
    overscan: 12,
    scrollMargin,
    getItemKey: (i) => {
      const it = listItems[i];
      return it.kind === "row" ? keyOf(it.thread) : `h:${it.section}:${i}`;
    },
  });
  const listScopeKey = [
    view,
    activeAccount ?? "",
    activeLabel ?? "",
    folder,
    category ?? "",
    query.trim(),
    unreadOnly ? "unread" : "all",
    sortMode,
    searchHere ? "here" : "",
    searchNewest ? "date" : "",
  ].join("|");
  const prevListScopeKey = useRef<string | null>(null);
  useLayoutEffect(() => {
    if (view !== "inbox") {
      prevListScopeKey.current = listScopeKey;
      return;
    }
    const previous = prevListScopeKey.current;
    prevListScopeKey.current = listScopeKey;
    if (previous === null || previous === listScopeKey) return;
    scrollRef.current?.scrollTo({ top: 0, left: 0 });
    rowVirtualizer.scrollToOffset(0);
  }, [listScopeKey, rowVirtualizer, scrollRef, view]);
  // Measure the variable header offset inside the shared content scroller.
  const listEmpty = listSource.length === 0;
  const searchPending = !!query.trim() && searching && listSource.length === 0;
  useLayoutEffect(() => {
    if (listAnchor) setScrollMargin(listAnchor.offsetTop);
  }, [listAnchor, view, openThread, readingPane, folder, query, multiInbox, unreadOnly, listEmpty]);
  useEffect(() => {
    if (focusIdx < 0) return;
    const fi = flatIndexOfRow.get(focusIdx);
    if (fi != null) rowVirtualizer.scrollToIndex(fi, { align: "auto" });
  }, [focusIdx, flatIndexOfRow, rowVirtualizer]);
  // Infinite scroll when the last virtual row comes into view. `loadingOlder` is left
  // out on purpose (the action checks it): a fetch that adds no row to a filtered view
  // must not start the next one until the user scrolls again.
  const virtualItems = rowVirtualizer.getVirtualItems();
  const lastVirtualIndex = virtualItems.length ? virtualItems[virtualItems.length - 1].index : -1;
  useEffect(() => {
    if (view !== "inbox" || (openThread && !readingPane)) return;
    const scrollTop = scrollRef.current?.scrollTop ?? 0;
    if (scrollTop < 24) return;
    if (lastVirtualIndex >= listItems.length - 1 && lastVirtualIndex >= 0 && !noMoreOlder) {
      loadOlderMessages(true);
    }
  }, [
    lastVirtualIndex,
    listItems.length,
    noMoreOlder,
    view,
    openThread,
    readingPane,
    query,
    scrollRef,
    loadOlderMessages,
  ]);

  const toolbarInput: InboxToolbarInput = {
    activeScopeTotal,
    allSelected,
    busy,
    folder,
    actionScope: actionScope(folder, query, searchHere, activeLabel),
    listSnoozeOpen,
    runRelabel,
    selectedImportant,
    setListSnoozeOpen,
    snoozeRows,
    unsnoozeRows,
    listLength: listSource.length,
    loadOlderMessages,
    loadingOlder,
    noMoreOlder,
    pageEnd,
    run,
    runBulk,
    selectedRefs,
    selectedSize: selected.size,
    setSelected,
    setSortMode,
    setUnreadOnly,
    someSelected,
    sortMode,
    searchOrder: query.trim() ? { newest: searchNewest, setNewest: setSearchNewest } : undefined,
    toggleSelectAll,
    totalMore,
    unreadOnly,
  };
  const emptyInput: InboxEmptyStateInput = {
    accountsLength: accounts.length,
    busy,
    credsSet,
    folder,
    query,
    run,
    setUnreadOnly,
    setView,
    threadsLength: threads.length,
    unreadOnly,
  };
  const categoryInput = { category, labelById, setCategory, setOpenThread };
  // A label view has no folder banner. Over a search, it shows only when narrowed to that folder.
  const bannerInput = { folder: !activeLabel && (!query.trim() || searchHere) ? folder : "" };

  return {
    /** False while a thread is open without a reading pane; show only the preview then. */
    listVisible,
    query,
    /** Set while the local archive is incomplete; show it over search results. */
    coverage: query.trim() ? coverage : null,
    /** The coverage as fetched, whether or not there is a query. */
    rawCoverage: coverage,
    dismissCoverage: dismissCoverageBanner,
    /** Present while there is a query. */
    search: query.trim()
      ? {
          searching,
          filters: INBOX_SEARCH_OPERATORS.map((op) => ({ op, on: hasOp(op), toggle: () => toggleOp(op) })),
        }
      : null,
    hasOp,
    toggleOp,
    /** Search narrowed to the folder or label on screen. */
    searchHere,
    toggleSearchHere: () => {
      setSearchHere((v) => !v);
      setOpenThread(null);
    },
    searching,
    folderBanner: inboxFolderBanner(bannerInput),
    toolbar: inboxToolbarModel(toolbarInput),
    categoryTabs: showTabs && !query.trim() && !unreadOnly ? inboxCategoryTabs(categoryInput) : null,
    state:
      searchPending || (listSource.length === 0 && threadsLoading && !query.trim())
        ? ("loading" as const)
        : listSource.length === 0
          ? ("empty" as const)
          : ("list" as const),
    emptyState: inboxEmptyState(emptyInput),
    listItems,
    labelNameOf,
    focusIdx,
    isSelected: (t: Thread) => selected.has(keyOf(t)),
    selected,
    virtual: {
      /** Give the list's own element this ref, the height totalSize() and relative position. */
      setListAnchor,
      totalSize: rowVirtualizer.getTotalSize,
      /** Place each item at item.start - scrollMargin and set data-index and ref. */
      items: virtualItems,
      scrollMargin,
      measureElement: rowVirtualizer.measureElement,
    },
    loadingMore: !query.trim() && listSource.length > 0 && loadingOlder,
    openAttachment: attachments.openAttachmentPreview,
    openingAttachmentKey: attachments.openingAttachmentKey,
    preview: attachments.attachmentPreview && {
      attachment: attachments.attachmentPreview,
      close: () => attachments.setAttachmentPreview(null),
      download: attachments.downloadPreviewAttachment,
    },
    /** Inputs of the packaged parts. */
    inputs: { toolbar: toolbarInput, empty: emptyInput, categories: categoryInput, banner: bannerInput },
  };
}
