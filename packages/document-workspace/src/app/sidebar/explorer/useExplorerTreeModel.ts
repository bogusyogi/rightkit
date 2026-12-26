// The explorer directory tree's behaviour: lazy one-level listing per expanded dir
// (explorer_list_dir), non-recursive watches while a dir is expanded (explorer_watch_dir /
// explorer_unwatch_dir + "explorer:changed" re-lists just that dir), roving focus with arrow-key
// navigation, and batched row mounting.
import { useLatest } from "@rightkit/platform-ui/headless";
import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
} from "react";
import {
  explorerListDir,
  explorerUnwatchDir,
  explorerWatchDir,
  onExplorerChanged,
  type ExplorerEntry,
} from "../../../state/explorer.js";
import { parseHostError } from "@rightkit/document-core/state/tauriBridge";
import { childNameOnPath, pathInside, rowKindOf } from "./explorerState.js";

// ── Data model ─────────────────────────────────────────────────────────────

/** A node the tree can render: a root (location / pinned dir / pinned file) or a listing entry. */
export interface ExplorerNodeSpec {
  path: string;
  name: string;
  kind: "dir" | "file" | "other";
  /** Format id for file rows (FileTypeIcon); undefined for dirs/others. */
  format?: string;
  /** Location kind ("home", "desktop", …) driving the root icon; undefined for plain dirs. */
  icon?: string;
}

export interface ExplorerDirListing {
  status: "loading" | "ready" | "error";
  entries: ExplorerEntry[];
  truncated: boolean;
  message?: string;
}

export interface ExplorerTreeApi {
  /** Dir paths currently expanded (persisted under vr.explorer.v1). */
  expanded: ReadonlySet<string>;
  /** dir path → latest listing state. */
  dirs: ReadonlyMap<string, ExplorerDirListing>;
  expandDir: (path: string) => void;
  collapseDir: (path: string) => void;
  toggleDir: (path: string) => void;
  expandPaths: (paths: Iterable<string>) => void;
  /** Force a re-list of a dir (watcher events; also retries after an error). */
  relistDir: (path: string) => void;
}

function explorerErrorMessage(e: unknown): string {
  // Commands reject with the typed {code,message} envelope (e.g. "permission_denied") — show its
  // message inline in the tree rather than toasting or crashing.
  return parseHostError(e).message;
}

/** `wantedPath` is the active file; a folder on its way is listed with the next segment's name so
 *  the backend keeps that row even past its entry cap (otherwise the reveal stops at that folder). */
export function useExplorerTree(wantedPath: string | null = null): ExplorerTreeApi {
  const [expanded, setExpanded] = useState<ReadonlySet<string>>(() => new Set());
  const [dirs, setDirs] = useState<ReadonlyMap<string, ExplorerDirListing>>(() => new Map());
  const expandedRef = useLatest(expanded);
  const dirsRef = useLatest(dirs);
  const wantedRef = useLatest(wantedPath);
  // Synchronous guards so a double-fired effect (StrictMode) or rapid toggle can't double-list or
  // double-watch a dir before the state update lands.
  const watchedRef = useRef<Set<string>>(new Set());
  const loadingRef = useRef<Set<string>>(new Set());

  const setDir = useCallback((path: string, next: ExplorerDirListing) => {
    setDirs((prev) => {
      const m = new Map(prev);
      m.set(path, next);
      return m;
    });
  }, []);

  const fetchDir = useCallback(
    (path: string) => {
      if (loadingRef.current.has(path)) return;
      loadingRef.current.add(path);
      const cur = dirsRef.current.get(path);
      setDir(path, {
        status: "loading",
        entries: cur?.entries ?? [],
        truncated: cur?.truncated ?? false,
      });
      void explorerListDir(path, childNameOnPath(path, wantedRef.current)).then(
        (listing) => {
          loadingRef.current.delete(path);
          setDir(path, {
            status: "ready",
            // A folder never lists itself: a child carrying its parent's path (a link that
            // resolves back to the folder) would make an expanded folder render inside itself
            // without end.
            entries: keepUnchangedEntries(
              dirsRef.current.get(path)?.entries,
              listing.entries.filter((e) => e.path !== path),
            ),
            truncated: listing.truncated,
          });
        },
        (e: unknown) => {
          loadingRef.current.delete(path);
          setDir(path, {
            status: "error",
            entries: cur?.entries ?? [],
            truncated: false,
            message: explorerErrorMessage(e),
          });
        },
      );
    },
    [setDir],
  );

  /** List a dir on first expand; a later manual relistDir forces a fetch. */
  const loadDir = useCallback(
    (path: string) => {
      const cur = dirsRef.current.get(path);
      if (cur && cur.status !== "error") return;
      fetchDir(path);
    },
    [fetchDir],
  );

  const watch = useCallback((path: string) => {
    if (watchedRef.current.has(path)) return;
    watchedRef.current.add(path);
    void explorerWatchDir(path).catch(() => {
      watchedRef.current.delete(path);
    });
  }, []);

  const unwatch = useCallback((path: string) => {
    if (!watchedRef.current.delete(path)) return;
    void explorerUnwatchDir(path).catch(() => {});
  }, []);

  const expandDir = useCallback(
    (path: string) => {
      setExpanded((prev) => {
        if (prev.has(path)) return prev;
        const next = new Set(prev);
        next.add(path);
        return next;
      });
      watch(path);
      loadDir(path);
    },
    [watch, loadDir],
  );

  const collapseDir = useCallback(
    (path: string) => {
      setExpanded((prev) => {
        if (!prev.has(path)) return prev;
        const next = new Set(prev);
        next.delete(path);
        return next;
      });
      unwatch(path);
    },
    [unwatch],
  );

  const toggleDir = useCallback(
    (path: string) => {
      if (expandedRef.current.has(path)) collapseDir(path);
      else expandDir(path);
    },
    [expandDir, collapseDir],
  );

  const expandPaths = useCallback(
    (paths: Iterable<string>) => {
      for (const p of paths) expandDir(p);
    },
    [expandDir],
  );

  // One global "explorer:changed" subscription: re-list only the changed dir, and only while it's
  // expanded (its listing is on screen). On unmount, drop the listener and every dir watch.
  useEffect(() => {
    let live = true;
    let un: (() => void) | undefined;
    void onExplorerChanged((dir) => {
      if (!live || !expandedRef.current.has(dir)) return;
      fetchDir(dir);
    }).then((unsub) => {
      if (live) un = unsub;
      else unsub();
    });
    return () => {
      live = false;
      un?.();
      for (const w of watchedRef.current) void explorerUnwatchDir(w).catch(() => {});
      watchedRef.current.clear();
    };
  }, [fetchDir]);

  return useMemo(
    () => ({
      expanded,
      dirs,
      expandDir,
      collapseDir,
      toggleDir,
      expandPaths,
      relistDir: fetchDir,
    }),
    [expanded, dirs, expandDir, collapseDir, toggleDir, expandPaths, fetchDir],
  );
}

/** A re-list returns fresh objects for every entry. Keep the previous object for each entry that
 *  did not change, so memoised rows skip it: a watched folder that changes constantly (a temp or
 *  build directory) otherwise re-rendered every one of its rows on every change. */
function keepUnchangedEntries(
  previous: ExplorerEntry[] | undefined,
  next: ExplorerEntry[],
): ExplorerEntry[] {
  if (!previous || previous.length === 0) return next;
  const byPath = new Map(previous.map((e) => [e.path, e]));
  return next.map((e) => {
    const old = byPath.get(e.path);
    return old &&
      old.name === e.name &&
      old.kind === e.kind &&
      old.modified === e.modified &&
      old.size === e.size
      ? old
      : e;
  });
}

/** Row callbacks with a stable identity for the life of the tree. Rows are memoised on their own
 *  props, so nothing a row receives may change when unrelated tree state changes: a row that
 *  re-rendered on every listing, focus move or tab switch made a large folder freeze the app. */
export interface ExplorerRowActions {
  toggleDir: (path: string) => void;
  setFocusPath: (path: string) => void;
  onActivateRow: (node: ExplorerNodeSpec) => void;
  onOpenMenu: (node: ExplorerNodeSpec, x: number, y: number) => void;
}

/** A row's own press: a folder opens or closes, a supported file is activated. Any other row does
 *  nothing: it is never opened. */
export function pressExplorerRow(node: ExplorerNodeSpec, actions: ExplorerRowActions): void {
  if (node.kind === "dir") actions.toggleDir(node.path);
  else if (node.kind === "file") actions.onActivateRow(node);
}

/** What a tree row shows: a folder expanded, the active file selected, another open file marked as
 *  open in a tab, and the one row that is the tree's tab stop (the focused row, else the first). */
export function explorerRowState(
  node: ExplorerNodeSpec,
  view: {
    expanded: ReadonlySet<string>;
    activePath: string | null;
    openPaths: ReadonlySet<string>;
    focusPath: string | null;
    firstPath: string | undefined;
  },
): { expanded: boolean; selected: boolean; open: boolean; tabbed: boolean } {
  const expanded = node.kind === "dir" && view.expanded.has(node.path);
  const selected = node.path === view.activePath;
  const open = !selected && node.kind !== "dir" && view.openPaths.has(node.path);
  const tabbed =
    view.focusPath === node.path || (view.focusPath == null && view.firstPath === node.path);
  return { expanded, selected, open, tabbed };
}

/** Rows of a folder mount in batches of this size, one batch per frame, so expanding a folder
 *  with thousands of entries never blocks the page in a single render. */
const ROW_MOUNT_BATCH = 200;

// One spec object per listing entry, so a memoised row sees the same `node` on every render.
const specByEntry = new WeakMap<ExplorerEntry, ExplorerNodeSpec>();

export function explorerEntrySpec(e: ExplorerEntry): ExplorerNodeSpec {
  const cached = specByEntry.get(e);
  if (cached) return cached;
  const kind = rowKindOf(e.kind);
  const spec: ExplorerNodeSpec = {
    path: e.path,
    name: e.name,
    kind,
    format: kind === "file" ? e.kind : undefined,
  };
  specByEntry.set(e, spec);
  return spec;
}

/** The rows of a listed folder that are mounted so far. The row on the way to `revealPath`, or to
 *  `activePath` when nothing is being revealed, is mounted at once. `showTruncated` is true once
 *  every listed row is mounted and the listing itself was cut short. */
export function useExplorerRowMountLimit(
  st: ExplorerDirListing | undefined,
  revealPath: string | null,
  activePath: string | null = null,
): { total: number; limit: number; rows: ExplorerEntry[]; showTruncated: boolean } {
  const wanted = revealPath ?? activePath;
  const total = st?.entries.length ?? 0;
  const [mounted, setMounted] = useState(ROW_MOUNT_BATCH);
  useEffect(() => {
    if (mounted >= total) return;
    const frame = requestAnimationFrame(() =>
      setMounted((count) => Math.min(total, count + ROW_MOUNT_BATCH)),
    );
    return () => cancelAnimationFrame(frame);
  }, [mounted, total]);
  // The row on the way to the file being revealed (or the active file) must exist at once, so the
  // reveal can scroll to it; rows mounted for it stay mounted once the reveal has finished.
  const wantedIndex = useMemo(() => {
    if (!st || !wanted || total <= ROW_MOUNT_BATCH) return -1;
    return st.entries.findIndex((e) => e.path === wanted || pathInside(e.path, wanted));
  }, [st, wanted, total]);
  const limit = Math.min(total, Math.max(mounted, wantedIndex + 1));
  useEffect(() => {
    if (limit > mounted) setMounted(limit);
  }, [limit, mounted]);
  const entries = st?.entries ?? [];
  const rows = limit < total ? entries.slice(0, limit) : entries;
  return { total, limit, rows, showTruncated: !!st?.truncated && limit >= total };
}

export function useExplorerTreeModel({
  tree,
  onActivateRow,
  onOpenMenu,
}: {
  tree: ExplorerTreeApi;
  /** Leaf activation — supported file rows only (dirs toggle internally). */
  onActivateRow: (node: ExplorerNodeSpec) => void;
  onOpenMenu: (node: ExplorerNodeSpec, x: number, y: number) => void;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const [focusPath, setFocusPath] = useState<string | null>(null);

  // The latest callbacks behind one object whose identity never changes (see RowActions).
  const latest = useLatest({ toggleDir: tree.toggleDir, onActivateRow, onOpenMenu });
  const actions = useMemo<ExplorerRowActions>(
    () => ({
      toggleDir: (path) => latest.current.toggleDir(path),
      setFocusPath,
      onActivateRow: (node) => latest.current.onActivateRow(node),
      onOpenMenu: (node, x, y) => latest.current.onOpenMenu(node, x, y),
    }),
    [],
  );

  const onKeyDown = (e: ReactKeyboardEvent<HTMLDivElement>) => {
    const container = ref.current;
    if (!container) return;
    const items = Array.from(container.querySelectorAll<HTMLElement>('[role="treeitem"]'));
    if (items.length === 0) return;
    const activeEl = document.activeElement as HTMLElement | null;
    let idx = items.indexOf(activeEl as HTMLElement);
    if (idx < 0) idx = items.findIndex((el) => el.dataset.vrTreePath === focusPath);
    if (idx < 0) idx = 0;
    const cur = items[idx];
    const focusItem = (el: HTMLElement | undefined) => {
      if (!el) return;
      el.focus();
      el.scrollIntoView?.({ block: "nearest" });
    };
    switch (e.key) {
      case "ArrowDown":
        e.preventDefault();
        focusItem(items[Math.min(items.length - 1, idx + 1)]);
        break;
      case "ArrowUp":
        e.preventDefault();
        focusItem(items[Math.max(0, idx - 1)]);
        break;
      case "Home":
        e.preventDefault();
        focusItem(items[0]);
        break;
      case "End":
        e.preventDefault();
        focusItem(items[items.length - 1]);
        break;
      case "ArrowRight": {
        e.preventDefault();
        const state = cur.getAttribute("aria-expanded");
        const path = cur.dataset.vrTreePath;
        if (state === "false" && path) tree.expandDir(path);
        else if (state === "true" && path) focusItem(items.find((el) => el.dataset.vrParent === path));
        break;
      }
      case "ArrowLeft": {
        e.preventDefault();
        const state = cur.getAttribute("aria-expanded");
        const path = cur.dataset.vrTreePath;
        if (state === "true" && path) {
          tree.collapseDir(path);
          break;
        }
        const parent = cur.dataset.vrParent;
        if (parent) {
          const parentEl = items.find((el) => el.dataset.vrTreePath === parent);
          if (parentEl) focusItem(parentEl);
        }
        break;
      }
      case "Enter":
      case " ": {
        e.preventDefault();
        cur.click();
        break;
      }
    }
  };

  return { ref, focusPath, actions, onKeyDown };
}
