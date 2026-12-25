import {
  type ChangeEvent,
  type KeyboardEvent,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import {
  useWorkspaceStore,
  normalizePath,
  type WorkspaceTreePath,
  pathParent,
} from "@rightkit/agent-ui-core/state/workspaceStore";
import { openWorkspaceWatch, postWorkspaceTreeExpand } from "@rightkit/agent-ui-core/lib/daemon/workspace-files";
import type { WorkspaceEntry, WorkspaceWatchEvent } from "@rightkit/agent-ui-core/lib/types/workspace-files";
import { useWorkspaceTree } from "@rightkit/agent-ui-hooks/hooks/useWorkspaceTree";
import type { DaemonConfig } from "@rightkit/agent-ui-core/lib/types/settings-plugins";

export type FilesPanelStatus = "idle" | "loading" | "ready" | "unavailable" | "error";

export interface FilesPanelProps {
  onClose: () => void;
  onMaximize?: () => void;
  workspaceRoot?: string;
  status?: FilesPanelStatus;
  entries?: FileEntry[];
  statusMessage?: string;
  onRetry?: () => void;
  onOpenWorkspace?: () => void;
  onActivate?: (entry: { path: string; name: string }) => void;
  onReveal?: (path: string) => void;
  onCopyPath?: (path: string) => void;
  config?: DaemonConfig | null;
}

export interface FileEntry {
  name: string;
  suffix?: string;
  children?: FileEntry[];
}

const DEFAULT_EMPTY_TREE: FileEntry[] = [];
export const FILES_ROW_HEIGHT = 26;
const OVERSCAN = 6;

export interface FlatRow {
  depth: number;
  name: string;
  path: string;
  parentPath: string;
  kind: "directory" | "file";
  suffix?: string | null;
  isExpanded: boolean;
  hasChildren: boolean;
  sizeBytes?: number | null;
  modifiedAt?: string | null;
  gitStatus?: string | null;
  lastKnown?: boolean | null;
}

function flattenTree(
  root: { path: string; entries: WorkspaceEntry[] },
  expanded: Record<string, WorkspaceTreePath>,
  recursiveFilter: string,
): FlatRow[] {
  const out: FlatRow[] = [];
  const visited: Set<string> = new Set();

  function walk(parentPath: string, entries: WorkspaceEntry[], depth: number) {
    for (const entry of entries) {
      if (visited.has(entry.path)) continue;
      visited.add(entry.path);

      const isExpanded = Boolean(expanded[entry.path]);
      const hasChildren = entry.kind === "directory";
      const matches =
        !recursiveFilter ||
        entry.name.toLowerCase().includes(recursiveFilter) ||
        entry.path.toLowerCase().includes(recursiveFilter);
      if (matches) {
        out.push({
          depth,
          name: entry.name,
          path: entry.path,
          parentPath,
          kind: entry.kind,
          suffix: entry.suffix,
          isExpanded,
          hasChildren,
          sizeBytes: entry.sizeBytes,
          modifiedAt: entry.modifiedAt,
          gitStatus: entry.gitStatus,
          lastKnown: expanded[entry.path]?.lastKnown,
        });
      }
      if (hasChildren) {
        const childEntries = lookupEntries(entry.path, expanded);
        if (childEntries && (isExpanded || recursiveFilter)) {
          walk(entry.path, childEntries, depth + 1);
        }
      }
    }
  }

  walk(root.path, root.entries, 0);
  return out;
}

function lookupEntries(
  dirPath: string,
  expanded: Record<string, WorkspaceTreePath>,
): WorkspaceEntry[] | null {
  const value = expanded[dirPath];
  if (!value) return null;
  return value.entries;
}

export function useLiveFilesTree(props: FilesPanelProps) {
  const workspaceRoot = (props.workspaceRoot ?? "").trim();
  const setWorkspaceRoot = useWorkspaceStore((state) => state.setWorkspaceRoot);
  useEffect(() => {
    setWorkspaceRoot(workspaceRoot);
  }, [workspaceRoot, setWorkspaceRoot]);

  const [filter, setFilter] = useState("");
  const [activeIndex, setActiveIndex] = useState(0);
  const [quickOpenOpen, setQuickOpenOpen] = useState(false);
  const [recentOpen, setRecentOpen] = useState(false);
  const [reloadToken, setReloadToken] = useState(0);
  const treeRef = useRef<HTMLDivElement | null>(null);

  const { status, entries, truncated, lastKnown, reason, refresh } = useWorkspaceTree({
    config: props.config ?? null,
    workspaceRoot,
    path: "",
    reloadToken,
  });

  const expanded = useWorkspaceStore((state) => state.expanded);
  const rememberPath = useWorkspaceStore((state) => state.rememberPath);
  const markPathLastKnown = useWorkspaceStore((state) => state.markPathLastKnown);
  const forgetPath = useWorkspaceStore((state) => state.forgetPath);
  const selection = useWorkspaceStore((state) => state.selection);
  const setSelection = useWorkspaceStore((state) => state.setSelection);
  const expandedRef = useRef(expanded);
  const watchTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const pendingWatchPathsRef = useRef<Set<string>>(new Set());

  useEffect(() => {
    expandedRef.current = expanded;
  }, [expanded]);

  const refreshExpandedPath = useCallback(
    async (path: string) => {
      if (!props.config || !workspaceRoot) return;
      try {
        const response = await postWorkspaceTreeExpand(props.config, workspaceRoot, path);
        rememberPath(path, response.entries, response.truncated, { lastKnown: false });
      } catch {
        markPathLastKnown(path);
      }
    },
    [markPathLastKnown, props.config, rememberPath, workspaceRoot],
  );

  useEffect(() => {
    if (!props.config || !workspaceRoot) return;
    let disposed = false;
    let watchHandle: { close: () => void } | null = null;
    const controller = new AbortController();

    const flush = () => {
      watchTimerRef.current = null;
      if (disposed) return;
      const paths = [...pendingWatchPathsRef.current];
      pendingWatchPathsRef.current.clear();
      if (paths.length === 0) return;

      const fullRescan = paths.includes("");
      if (fullRescan) setReloadToken((token) => token + 1);
      const expandedPaths = Object.keys(expandedRef.current).filter(
        (path) => path && (fullRescan || paths.includes(path)),
      );
      for (const path of expandedPaths) void refreshExpandedPath(path);
    };

    const onEvent = (event: WorkspaceWatchEvent) => {
      if (disposed) return;
      const changedPath = normalizePath(event.path);
      if (event.kind === "rescan" || !changedPath) {
        pendingWatchPathsRef.current.add("");
      } else {
        pendingWatchPathsRef.current.add(pathParent(changedPath));
        if (event.kind === "created" || event.kind === "removed") {
          pendingWatchPathsRef.current.add(changedPath);
        }
      }
      if (watchTimerRef.current === null) {
        watchTimerRef.current = setTimeout(flush, 120);
      }
    };

    void openWorkspaceWatch(
      props.config,
      workspaceRoot,
      onEvent,
      () => {
      },
      { signal: controller.signal },
    ).then((handle) => {
      if (disposed) handle.close();
      else watchHandle = handle;
    }).catch(() => {
    });

    return () => {
      disposed = true;
      controller.abort();
      watchHandle?.close();
      if (watchTimerRef.current !== null) {
        clearTimeout(watchTimerRef.current);
        watchTimerRef.current = null;
      }
      pendingWatchPathsRef.current.clear();
    };
  }, [props.config, refreshExpandedPath, workspaceRoot]);

  useEffect(() => {
    if (entries.length > 0 || truncated) {
      rememberPath("", entries, truncated, { lastKnown: lastKnown });
    }
  }, [entries, truncated, lastKnown, rememberPath]);

  const rows = useMemo(() => {
    const normalized = filter.trim().toLowerCase();
    return flattenTree({ path: "", entries }, expanded, normalized);
  }, [entries, expanded, filter]);

  useEffect(() => {
    setActiveIndex((current) => Math.min(current, Math.max(rows.length - 1, 0)));
  }, [rows.length]);

  // The row that takes focus (Tab, or a click where buttons take it) is the active row, so Enter opens it.
  const rowsRef = useRef(rows);
  rowsRef.current = rows;
  // After every render: the tree element is often not there on the first one.
  useEffect(() => {
    const tree = treeRef.current;
    if (!tree) return;
    const follow = (event: FocusEvent) => {
      const id = (event.target as HTMLElement).id;
      const index = rowsRef.current.findIndex((row) => filesRowElementId(row.path) === id);
      if (index >= 0) setActiveIndex(index);
    };
    tree.addEventListener("focusin", follow);
    return () => tree.removeEventListener("focusin", follow);
  });

  const handleFilterChange = useCallback((event: ChangeEvent<HTMLInputElement>) => {
    setFilter(event.target.value);
  }, []);

  const activateDirectory = useCallback(
    (row: FlatRow) => {
      const clicked = rows.findIndex((candidate) => candidate.path === row.path);
      if (clicked >= 0) setActiveIndex(clicked);
      if (row.kind !== "directory") {
        setSelection({ path: row.path, fingerprint: null });
        props.onActivate?.({ path: row.path, name: row.name });
        return;
      }
      if (expanded[row.path]) {
        forgetPath(row.path);
      } else {
        rememberPath(row.path, [], false, { lastKnown: false });
        void loadChild(
          workspaceRoot,
          row.path,
          props.config ?? null,
          rememberPath,
          markPathLastKnown,
        );
      }
    },
    [
      expanded,
      forgetPath,
      markPathLastKnown,
      rememberPath,
      setSelection,
      props,
      rows,
      workspaceRoot,
    ],
  );

  const expandDirectory = useCallback(
    (path: string) => {
      void loadChild(
        workspaceRoot,
        path,
        props.config ?? null,
        rememberPath,
        markPathLastKnown,
      );
    },
    [workspaceRoot, props.config, rememberPath, markPathLastKnown],
  );

  const handleKeyDown = useCallback(
    (event: KeyboardEvent<HTMLDivElement>) => {
      if (event.key === "ArrowDown") {
        event.preventDefault();
        setActiveIndex((current) => Math.min(current + 1, rows.length - 1));
      } else if (event.key === "ArrowUp") {
        event.preventDefault();
        setActiveIndex((current) => Math.max(current - 1, 0));
      } else if (event.key === "ArrowRight") {
        event.preventDefault();
        const row = rows[activeIndex];
        if (row && row.kind === "directory" && !expanded[row.path]) {
          expandDirectory(row.path);
          rememberPath(row.path, [], false, { lastKnown: false });
        }
      } else if (event.key === "ArrowLeft") {
        event.preventDefault();
        const row = rows[activeIndex];
        if (row && row.kind === "directory" && expanded[row.path]) {
          forgetPath(row.path);
        } else if (row && row.parentPath !== undefined) {
          const parentIndex = rows.findIndex((candidate) => candidate.path === row.parentPath);
          if (parentIndex >= 0) {
            setActiveIndex(parentIndex);
            forgetPath(row.parentPath);
          }
        }
      } else if (event.key === "Enter") {
        event.preventDefault();
        const row = rows[activeIndex];
        if (row) activateDirectory(row);
      } else if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "p") {
        event.preventDefault();
        setQuickOpenOpen(true);
      } else if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "r") {
        event.preventDefault();
        setReloadToken((token) => token + 1);
        void refresh();
      } else if (event.key === "Escape") {
        setFilter("");
      }
    },
    [
      activeIndex,
      rows,
      expanded,
      rememberPath,
      forgetPath,
      activateDirectory,
      expandDirectory,
      refresh,
    ],
  );

  const handleCopyPath = useCallback(
    (row: FlatRow) => {
      const fullPath = joinWorkspacePath(workspaceRoot, row.path);
      props.onCopyPath?.(fullPath);
    },
    [props, workspaceRoot],
  );

  const handleReveal = useCallback(
    (row: FlatRow) => {
      const fullPath = joinWorkspacePath(workspaceRoot, row.path);
      props.onReveal?.(fullPath);
    },
    [props, workspaceRoot],
  );

  const activeRowId = rows[activeIndex] ? filesRowElementId(rows[activeIndex].path) : undefined;

  /** A row's secondary action copies its path; with shift held it reveals the file instead. */
  const handleContextAction = (row: FlatRow, shiftKey: boolean) =>
    shiftKey ? handleReveal(row) : handleCopyPath(row);

  const reload = () => {
    setReloadToken((token) => token + 1);
    void refresh();
  };

  const pickPath = (path: string) => {
    setSelection({ path, fingerprint: null });
    props.onActivate?.({ path, name: basenameOf(path) });
  };
  const pickFromQuickOpen = (path: string) => {
    pickPath(path);
    setQuickOpenOpen(false);
  };
  const pickFromRecent = (path: string) => {
    pickPath(path);
    setRecentOpen(false);
  };

  return {
    workspaceRoot,
    filter,
    handleFilterChange,
    selection,
    status,
    entries,
    reason,
    lastKnown,
    rows,
    activeIndex,
    activeRowId,
    treeRef,
    handleKeyDown,
    activateDirectory,
    handleCopyPath,
    handleReveal,
    quickOpenOpen,
    setQuickOpenOpen,
    recentOpen,
    setRecentOpen,
    reload,
    pickPath,
    pickFromQuickOpen,
    pickFromRecent,
    handleContextAction,
    /** A tree that has loaded, or is loading, shows its rows; any other state shows its status. */
    showsTree: status === "ready" || status === "loading",
  };
}

/** Fixed-height windowing for the tree, keeping the active row in view. */
export function useFilesTreeWindow(rows: FlatRow[], activeIndex: number) {
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const [scrollTop, setScrollTop] = useState(0);
  const [viewportHeight, setViewportHeight] = useState(0);

  useEffect(() => {
    const node = scrollRef.current;
    if (!node) return;
    const handle = () => setScrollTop(node.scrollTop);
    const resize = () => setViewportHeight(node.clientHeight);
    handle();
    resize();
    node.addEventListener("scroll", handle, { passive: true });
    const observer = new ResizeObserver(resize);
    observer.observe(node);
    return () => {
      node.removeEventListener("scroll", handle);
      observer.disconnect();
    };
  }, []);

  // Only a move of the active row scrolls: new rows (a folder opened, a file changed) leave the view alone.
  const hasActive = activeIndex < rows.length;
  useEffect(() => {
    const node = scrollRef.current;
    if (!node || !hasActive) return;
    const top = activeIndex * FILES_ROW_HEIGHT;
    const bottom = top + FILES_ROW_HEIGHT;
    if (top < node.scrollTop) {
      node.scrollTop = top;
    } else if (bottom > node.scrollTop + node.clientHeight) {
      node.scrollTop = bottom - node.clientHeight;
    }
  }, [activeIndex, hasActive]);

  const total = rows.length * FILES_ROW_HEIGHT;
  const startIndex = Math.max(0, Math.floor(scrollTop / FILES_ROW_HEIGHT) - OVERSCAN);
  const visibleCount = Math.ceil(viewportHeight / FILES_ROW_HEIGHT) + OVERSCAN * 2;
  const endIndex = Math.min(rows.length, startIndex + visibleCount);
  const visibleRows = rows.slice(startIndex, endIndex);

  return { scrollRef, total, startIndex, visibleRows };
}

export function usesLiveFilesTree(props: FilesPanelProps): boolean {
  const workspaceRoot = (props.workspaceRoot ?? "").trim();
  const legacyEntries = props.entries && props.entries.length > 0;
  return !legacyEntries && Boolean(props.config && workspaceRoot && props.onActivate);
}

export function useStaticFilesFilter(props: FilesPanelProps) {
  const [filter, setFilter] = useState("");
  const tree =
    props.status === "ready" ? (props.entries ?? DEFAULT_EMPTY_TREE) : DEFAULT_EMPTY_TREE;
  const filtered = useMemo(() => {
    const normalized = filter.trim().toLowerCase();
    if (!normalized) return tree;
    return tree.filter((entry) => entry.name.toLowerCase().includes(normalized));
  }, [tree, filter]);

  /** A loaded workspace with nothing in it is empty; an unloaded one shows its status. */
  const view: "empty" | "status" | "tree" =
    tree.length > 0 ? "tree" : props.status === "ready" ? "empty" : "status";
  const panelStatus: FilesPanelStatus = props.status ?? "idle";

  return {
    filter,
    setFilter,
    tree,
    filtered,
    view,
    status: panelStatus,
    reason: props.statusMessage ?? null,
    offersOpenWorkspace: props.status === "idle" && Boolean(props.onOpenWorkspace),
  };
}

export function useStaticFileRow(entry: FileEntry, query: string) {
  const [open, setOpen] = useState(false);
  const hasChildren = !!entry.children && entry.children.length > 0;
  const visibleChildren = useMemo(() => {
    if (!entry.children) return [] as FileEntry[];
    const normalized = query.trim().toLowerCase();
    if (!normalized) return entry.children;
    return entry.children.filter((child) => child.name.toLowerCase().includes(normalized));
  }, [entry.children, query]);
  const matchSelf = useMemo(() => {
    const normalized = query.trim().toLowerCase();
    if (!normalized) return true;
    return entry.name.toLowerCase().includes(normalized);
  }, [entry.name, query]);

  /** Only a row with children opens and closes. */
  const toggle = () => {
    if (hasChildren) setOpen((value) => !value);
  };

  return { open, setOpen, toggle, hasChildren, visibleChildren, matchSelf };
}

/** A row's own suffix, else the one its name ends in. */
export function filesRowSuffix(row: FlatRow): string | undefined {
  return row.suffix ?? deriveSuffixFromName(row.name);
}

/** The id the host gives a row's element. */
export function filesRowElementId(path: string): string {
  return `files-row-${encodeURIComponent(path)}`;
}

export function basenameOf(path: string): string {
  return normalizePath(path).split("/").pop() ?? path;
}

export function joinWorkspacePath(root: string, relative: string): string {
  const separator = root.includes("\\") && !root.includes("/") ? "\\" : "/";
  const cleanRoot = root.replace(/[\\/]+$/, "");
  const cleanRelative = normalizePath(relative).replace(/\\/g, separator);
  if (!cleanRelative) return root;
  if (!cleanRoot) return root ? `${separator}${cleanRelative}` : cleanRelative;
  return `${cleanRoot}${separator}${cleanRelative}`;
}

async function loadChild(
  workspaceRoot: string,
  path: string,
  config: DaemonConfig | null,
  rememberPath: (
    path: string,
    entries: WorkspaceEntry[],
    truncated: boolean,
    options?: { lastKnown?: boolean },
  ) => void,
  markPathLastKnown: (path: string) => void,
) {
  if (!config) return;
  try {
    const response = await postWorkspaceTreeExpand(config, workspaceRoot, path);
    rememberPath(path, response.entries, response.truncated, { lastKnown: false });
  } catch {
    markPathLastKnown(path);
  }
}

export function deriveSuffixFromName(name: string): string | undefined {
  const idx = name.lastIndexOf(".");
  if (idx < 0) return undefined;
  return name.slice(idx);
}

export function gitStatusGlyph(status: string): string {
  switch (status.toLowerCase()) {
    case "modified":
    case "m":
      return "M";
    case "added":
    case "a":
      return "A";
    case "deleted":
    case "d":
      return "D";
    case "renamed":
    case "r":
      return "R";
    case "copied":
    case "c":
      return "C";
    case "untracked":
    case "?":
      return "U";
    case "conflicted":
    case "!":
      return "!";
    default:
      return status.slice(0, 1).toUpperCase();
  }
}

export function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes}B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)}KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)}MB`;
}

export type FileTypeFamily = "folder" | "python" | "typescript" | "data" | "other";

/** The short type badge for a suffix and the family a host colours it by; no suffix is a folder. */
export function fileTypeBadge(suffix: string | null | undefined): { family: FileTypeFamily; label: string } {
  if (!suffix) return { family: "folder", label: "" };
  if (suffix === ".py" || suffix === ".ipynb") return { family: "python", label: "py" };
  if (suffix === ".ts" || suffix === ".tsx") return { family: "typescript", label: "ts" };
  const data = [".json", ".md", ".toml", ".yaml", ".yml", ".csv"].includes(suffix);
  return { family: data ? "data" : "other", label: suffix.slice(1) };
}

export function canRetryFilesStatus(status: FilesPanelStatus): boolean {
  return status === "error" || status === "unavailable";
}
