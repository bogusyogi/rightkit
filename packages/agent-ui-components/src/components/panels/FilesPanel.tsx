import Icon from "@rightkit/agent-ui-core/components/Icon";
import {
  type FilesPanelProps,
  type FilesPanelStatus,
  type FileEntry,
  type FlatRow,
  FILES_ROW_HEIGHT,
  deriveSuffixFromName,
  formatBytes,
  gitStatusGlyph,
  useFilesTreeWindow,
  useLiveFilesTree,
  usesLiveFilesTree,
  useStaticFileRow,
  useStaticFilesFilter,
} from "./filesPanelModel.js";
import WorkspaceQuickOpen from "./WorkspaceQuickOpen.js";
import WorkspaceRecentMenu from "./WorkspaceRecentMenu.js";

export type { FilesPanelProps, FilesPanelStatus, FileEntry };

function FileIcon({ suffix }: { suffix?: string }) {
  if (!suffix)
    return (
      <span className="text-text-3">
        <Icon name="folder" size={12} />
      </span>
    );
  if (suffix === ".py" || suffix === ".ipynb")
    return <span className="text-[11px] text-accent-2">py</span>;
  if (suffix === ".ts" || suffix === ".tsx")
    return <span className="text-[11px] text-accent">ts</span>;
  if (suffix === ".json") return <span className="text-[11px] text-text-2">json</span>;
  if (suffix === ".md") return <span className="text-[11px] text-text-2">md</span>;
  if (suffix === ".toml" || suffix === ".yaml" || suffix === ".yml")
    return <span className="text-[11px] text-text-2">{suffix.slice(1)}</span>;
  if (suffix === ".csv") return <span className="text-[11px] text-text-2">csv</span>;
  return <span className="font-mono text-[11px] text-text-3">{suffix.slice(1)}</span>;
}

interface ListFilesPanelProps
  extends Omit<
    FilesPanelProps,
    "entries" | "status" | "statusMessage" | "onRetry" | "onOpenWorkspace"
  > {}

function ListFilesPanel(props: ListFilesPanelProps) {
  const {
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
  } = useLiveFilesTree(props);

  return (
    <aside
      aria-label="Files panel"
      data-testid="files-panel"
      className="flex h-full w-full min-w-0 shrink-0 flex-col overflow-hidden bg-panel/85"
    >
      <header className="flex h-9 flex-none items-center gap-2 border-b border-line px-3 text-[13px] font-medium text-text">
        <span className="flex-1 truncate">Files</span>
        <button
          type="button"
          aria-label="Refresh"
          title="Refresh"
          data-testid="files-refresh"
          onClick={reload}
          className="cr-control-pill grid h-6 w-6 place-items-center rounded-md border border-transparent text-text-3 cursor-pointer hover:bg-panel-2 hover:text-text focus:outline-none focus-visible:ring-2 focus-visible:ring-accent/60"
        >
          <Icon name="refresh" size={12} />
        </button>
        <button
          type="button"
          aria-label="Quick open"
          title="Quick open (⌘P / Ctrl+P)"
          data-testid="files-quick-open"
          onClick={() => setQuickOpenOpen(true)}
          className="cr-control-pill grid h-6 w-6 place-items-center rounded-md border border-transparent text-text-3 cursor-pointer hover:bg-panel-2 hover:text-text focus:outline-none focus-visible:ring-2 focus-visible:ring-accent/60"
        >
          <Icon name="search" size={12} />
        </button>
        <button
          type="button"
          aria-label="Recent files"
          title="Recent files"
          data-testid="files-recent"
          onClick={() => setRecentOpen(true)}
          className="cr-control-pill grid h-6 w-6 place-items-center rounded-md border border-transparent text-text-3 cursor-pointer hover:bg-panel-2 hover:text-text focus:outline-none focus-visible:ring-2 focus-visible:ring-accent/60"
        >
          <Icon name="clock" size={12} />
        </button>
        <button
          type="button"
          aria-label="Maximize"
          title="Maximize"
          onClick={props.onMaximize}
          className="cr-control-pill grid h-6 w-6 place-items-center rounded-md border border-transparent text-text-3 cursor-pointer hover:bg-panel-2 hover:text-text focus:outline-none focus-visible:ring-2 focus-visible:ring-accent/60"
        >
          <Icon name="maximize" size={13} />
        </button>
        <button
          type="button"
          aria-label="Close files panel"
          title="Close"
          onClick={props.onClose}
          className="cr-control-pill grid h-6 w-6 place-items-center rounded-md border border-transparent text-text-3 cursor-pointer hover:bg-panel-2 hover:text-text focus:outline-none focus-visible:ring-2 focus-visible:ring-accent/60"
        >
          <Icon name="close" size={13} />
        </button>
      </header>

      <div className="flex-none border-b border-line px-3 py-2">
        <label className="relative block">
          <span className="pointer-events-none absolute left-2.5 top-1/2 -translate-y-1/2 text-text-3">
            <Icon name="search" size={12} />
          </span>
          <input
            type="search"
            value={filter}
            onChange={handleFilterChange}
            placeholder="Filter files... (↑↓ Enter ⌘P)"
            aria-label="Filter files"
            data-testid="files-filter"
            className="block w-full rounded-md border border-line bg-panel-2 py-1.5 pl-7 pr-3 text-[12px] text-text placeholder:text-text-3 focus:border-accent/60 focus:outline-none focus-visible:ring-2 focus-visible:ring-accent/60"
          />
        </label>
        <p className="mt-1 truncate text-[10px] text-text-3">
          {workspaceRoot ? workspaceRoot : "No workspace selected"}
        </p>
        {selection?.path ? (
          <p className="mt-1 truncate text-[10px] text-accent" data-testid="files-selection">
            {selection.path}
          </p>
        ) : null}
        {lastKnown ? (
          <p className="mt-1 truncate text-[10px] text-warning" data-testid="files-last-known">
            Showing last-known tree (refresh failed)
          </p>
        ) : null}
      </div>

      <div
        ref={treeRef}
        className="min-h-0 flex-1 overflow-y-auto px-1 py-1 focus:outline-none"
        data-testid="files-tree"
        role="tree"
        aria-label="Workspace files"
        aria-activedescendant={activeRowId}
        tabIndex={0}
        onKeyDown={handleKeyDown}
      >
        {status === "ready" || status === "loading" ? (
          rows.length === 0 ? (
            <div
              data-testid="files-empty"
              className="mx-1 mt-2 rounded-md border border-line/70 bg-panel-2/60 p-3 text-[12px] text-text-2"
            >
              <p className="font-medium text-text">No matches</p>
              <p className="mt-1 leading-snug text-text-3">
                {filter
                  ? "Nothing in this workspace matches the current filter."
                  : "Workspace has no entries yet."}
              </p>
            </div>
          ) : (
            <VirtualizedTree
              rows={rows}
              activeIndex={activeIndex}
              onActivate={activateDirectory}
              onCopy={handleCopyPath}
              onReveal={handleReveal}
            />
          )
        ) : (
          <HonestState
            status={status}
            reason={reason}
            onRetry={reload}
          />
        )}
      </div>

      {quickOpenOpen ? (
        <WorkspaceQuickOpen
          workspaceRoot={workspaceRoot}
          entries={entries}
          onClose={() => setQuickOpenOpen(false)}
          onPick={(path) => {
            pickPath(path);
            setQuickOpenOpen(false);
          }}
        />
      ) : null}

      {recentOpen ? (
        <WorkspaceRecentMenu
          workspaceRoot={workspaceRoot}
          onClose={() => setRecentOpen(false)}
          onPick={(path) => {
            pickPath(path);
            setRecentOpen(false);
          }}
        />
      ) : null}
    </aside>
  );
}

function VirtualizedTree({
  rows,
  activeIndex,
  onActivate,
  onCopy,
  onReveal,
}: {
  rows: FlatRow[];
  activeIndex: number;
  onActivate: (row: FlatRow) => void;
  onCopy: (row: FlatRow) => void;
  onReveal: (row: FlatRow) => void;
}) {
  const { scrollRef, total, startIndex, visibleRows } = useFilesTreeWindow(rows, activeIndex);

  return (
    <div
      ref={scrollRef}
      className="relative h-full overflow-y-auto"
      data-testid="files-virtualized"
    >
      <div style={{ height: total, position: "relative" }}>
        <ul
          className="m-0 list-none p-0"
          style={{ position: "absolute", top: startIndex * FILES_ROW_HEIGHT, left: 0, right: 0 }}
        >
          {visibleRows.map((row, idx) => {
            const absoluteIndex = startIndex + idx;
            const isActive = absoluteIndex === activeIndex;
            const rowId = `files-row-${encodeURIComponent(row.path)}`;
            return (
              <li key={row.path} style={{ height: FILES_ROW_HEIGHT }}>
                <button
                  id={rowId}
                  type="button"
                  role="treeitem"
                  aria-level={row.depth + 1}
                  aria-posinset={absoluteIndex + 1}
                  aria-setsize={rows.length}
                  aria-expanded={row.kind === "directory" ? row.isExpanded : undefined}
                  aria-selected={isActive}
                  title={row.lastKnown ? "Last-known directory contents" : undefined}
                  data-testid={rowId}
                  onClick={() => onActivate(row)}
                  onContextMenu={(event) => {
                    event.preventDefault();
                    if (event.shiftKey) onReveal(row);
                    else onCopy(row);
                  }}
                  className={`flex w-full items-center gap-1.5 rounded px-1 text-left text-[12px] transition-colors duration-100 focus:outline-none focus-visible:ring-2 focus-visible:ring-accent/60 ${
                    isActive ? "bg-panel-2 text-text" : "text-text-2 hover:bg-panel-2/70"
                  }`}
                  style={{ paddingLeft: `${row.depth * 12 + 4}px`, height: FILES_ROW_HEIGHT }}
                >
                  <span
                    aria-hidden="true"
                    className={`grid h-3 w-3 place-items-center text-text-3 transition-transform duration-100 ${
                      row.isExpanded ? "rotate-90" : ""
                    } ${row.kind === "directory" ? "" : "invisible"}`}
                  >
                    <Icon name="chevron" size={10} />
                  </span>
                  <FileIcon suffix={row.suffix ?? deriveSuffixFromName(row.name)} />
                  <span className="truncate font-mono">{row.name}</span>
                  {row.gitStatus ? (
                    <span
                      role="img"
                      aria-label={`Git status: ${row.gitStatus}`}
                      title={`Git status: ${row.gitStatus}`}
                      data-testid={`files-git-status-${encodeURIComponent(row.path)}`}
                      className="ml-auto text-[10px] font-semibold text-accent-2"
                    >
                      {gitStatusGlyph(row.gitStatus)}
                    </span>
                  ) : null}
                  {row.sizeBytes != null && row.kind === "file" ? (
                    <span className="ml-auto pl-2 text-[10px] text-text-3">
                      {formatBytes(row.sizeBytes)}
                    </span>
                  ) : null}
                </button>
              </li>
            );
          })}
        </ul>
      </div>
    </div>
  );
}

function HonestState({
  status,
  reason,
  onRetry,
}: {
  status: FilesPanelStatus;
  reason: string | null;
  onRetry?: () => void;
}) {
  const title =
    status === "idle"
      ? "Workspace not loaded"
      : status === "loading"
        ? "Loading workspace…"
        : status === "unavailable"
          ? "Workspace unavailable"
          : "Workspace failed to load";
  const body =
    reason ??
    (status === "idle"
      ? "Open a workspace to see files here."
      : status === "loading"
        ? "Reading the workspace folder tree."
        : status === "unavailable"
          ? "The workspace module is being built. Try again in a moment."
          : "The workspace folder could not be read.");
  return (
    <div
      data-testid={`files-status-${status}`}
      role={status === "error" ? "alert" : "status"}
      aria-live="polite"
      className="mx-1 mt-2 rounded-md border border-line/70 bg-panel-2/60 p-3 text-[12px] text-text-2"
    >
      <p className="font-medium text-text">{title}</p>
      <p className="mt-1 leading-snug text-text-3">{body}</p>
      {(status === "error" || status === "unavailable") && onRetry ? (
        <button
          type="button"
          onClick={onRetry}
          className="cr-control-pill mt-2 inline-flex h-7 cursor-pointer items-center rounded-md border border-line bg-panel px-2 text-[11px] font-medium text-text hover:border-accent/60 hover:text-accent focus:outline-none focus-visible:ring-2 focus-visible:ring-accent/60"
        >
          Retry
        </button>
      ) : null}
    </div>
  );
}

// The default export retains the original `FilesPanel` interface (status +
// entries driven by the owning surface) while internally rendering the D1
// keyboard-native tree. The legacy `entries` prop continues to drive the
// static placeholder tree; when the owning surface wires up a daemon
// config (via the optional `onActivate`/`onReveal`/`onCopyPath` props plus
// no `entries` payload), the panel switches to the live tree backed by
// `useWorkspaceTree`. The honest-state branches remain unchanged.
export default function FilesPanel(props: FilesPanelProps) {
  const workspaceRoot = (props.workspaceRoot ?? "").trim();
  const useLiveTree = usesLiveFilesTree(props);
  if (!useLiveTree) {
    return <StaticFilesPanel {...props} entries={props.entries} />;
  }
  return <ListFilesPanel {...props} workspaceRoot={workspaceRoot} />;
}

function StaticFilesPanel(props: FilesPanelProps & { entries?: FileEntry[] }) {
  const { filter, setFilter, tree, filtered } = useStaticFilesFilter(props);

  return (
    <aside
      aria-label="Files panel"
      data-testid="files-panel"
      className="flex h-full w-full min-w-0 shrink-0 flex-col overflow-hidden bg-panel/85"
    >
      <header className="flex h-9 flex-none items-center gap-2 border-b border-line px-3 text-[13px] font-medium text-text">
        <span className="flex-1 truncate">Files</span>
        <button
          type="button"
          aria-label="Maximize"
          title="Maximize"
          onClick={props.onMaximize}
          className="cr-control-pill grid h-6 w-6 place-items-center rounded-md border border-transparent text-text-3 cursor-pointer hover:bg-panel-2 hover:text-text focus:outline-none focus-visible:ring-2 focus-visible:ring-accent/60"
        >
          <Icon name="maximize" size={13} />
        </button>
        <button
          type="button"
          aria-label="Close files panel"
          title="Close"
          onClick={props.onClose}
          className="cr-control-pill grid h-6 w-6 place-items-center rounded-md border border-transparent text-text-3 cursor-pointer hover:bg-panel-2 hover:text-text focus:outline-none focus-visible:ring-2 focus-visible:ring-accent/60"
        >
          <Icon name="close" size={13} />
        </button>
      </header>
      <div className="flex-none border-b border-line px-3 py-2">
        <input
          type="search"
          value={filter}
          onChange={(event) => setFilter(event.target.value)}
          placeholder="Filter files..."
          aria-label="Filter files"
          data-testid="files-filter"
          className="block w-full rounded-md border border-line bg-panel-2 py-1.5 px-3 text-[12px] text-text placeholder:text-text-3 focus:border-accent/60 focus:outline-none focus-visible:ring-2 focus-visible:ring-accent/60"
        />
        <p className="mt-1 text-[10px] text-text-3">
          {props.workspaceRoot?.trim() ? props.workspaceRoot : "No workspace selected"}
        </p>
      </div>
      <div className="min-h-0 flex-1 overflow-y-auto px-1 py-1" data-testid="files-tree">
        {props.status === "ready" && tree.length === 0 ? (
          <div
            data-testid="files-empty"
            role="status"
            className="mx-1 mt-2 rounded-md border border-line/70 bg-panel-2/60 p-3 text-[12px] text-text-2"
          >
            Workspace is empty.
          </div>
        ) : tree.length === 0 ? (
          <HonestState
            status={props.status ?? "idle"}
            reason={props.statusMessage ?? null}
            onRetry={props.onRetry}
          />
        ) : (
          <div role="tree" aria-label="Workspace files" className="m-0 p-0">
            {filtered.map((entry) => (
              <StaticRow key={entry.name} entry={entry} depth={0} query={filter} />
            ))}
          </div>
        )}
      </div>
      {props.status === "idle" && props.onOpenWorkspace ? (
        <button
          type="button"
          onClick={props.onOpenWorkspace}
          className="cr-control-pill mx-3 mb-3 h-8 rounded-md border border-line bg-panel-2 px-3 text-[12px] text-text"
        >
          Open workspace
        </button>
      ) : null}
    </aside>
  );
}

function StaticRow({ entry, depth, query }: { entry: FileEntry; depth: number; query: string }) {
  const { open, setOpen, hasChildren, visibleChildren, matchSelf } = useStaticFileRow(entry, query);
  const indent = depth * 12;
  if (!matchSelf) return null;
  return (
    <li>
      <button
        type="button"
        onClick={() => hasChildren && setOpen((value) => !value)}
        aria-expanded={open}
        className={`flex w-full items-center gap-1.5 rounded px-1 py-1 text-left text-[12px] transition-colors duration-100 focus:outline-none focus-visible:ring-2 focus-visible:ring-accent/60 ${
          hasChildren ? "cursor-pointer hover:bg-panel-2" : "cursor-default"
        }`}
        style={{ paddingLeft: `${indent + 4}px` }}
      >
        <span
          aria-hidden="true"
          className={`grid h-3 w-3 place-items-center text-text-3 transition-transform duration-100 ${
            open ? "rotate-90" : ""
          }`}
        >
          <Icon name="chevron" size={10} />
        </span>
        <FileIcon suffix={entry.suffix} />
        <span className="font-mono text-text-2">{entry.name}</span>
      </button>
      {hasChildren && open ? (
        <ul className="m-0 min-w-0 list-none border-0 p-0">
          {visibleChildren.map((child) => (
            <StaticRow key={child.name} entry={child} depth={depth + 1} query={query} />
          ))}
        </ul>
      ) : null}
    </li>
  );
}
