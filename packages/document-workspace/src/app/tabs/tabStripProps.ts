// The tab strip's input contract: what the shell supplies to the strip and the pieces it feeds.
import type { LoadedDocument } from "@rightkit/document-core/documents/types";

/**
 * Everything the strip needs, supplied by the shell (App builds this once so the
 * memoized strip skips per-keystroke re-renders the same way Sidebar/Toolbar do).
 */
export interface TabStripProps {
  /** openDocs in order — single source of truth for tab order. */
  docs: LoadedDocument[];
  activePath: string | null;
  sidebarCollapsed: boolean;
  /** Dispatches documentEvent("toggle-sidebar") (the sidebar owns the actual state). */
  onToggleSidebar: () => void;
  onActivate: (path: string) => void;
  /** Goes through the existing dirty-confirm flow (requestClose). */
  onRequestClose: (path: string) => void;
  onCloseAll: () => void;
  onCloseRight: (path: string) => void;
  onReorderTabs: (fromPath: string, toPath: string, position?: "before" | "after") => void;
  /** New untitled txt buffer (Ctrl/Cmd+T). */
  onNewDocument: () => void;
  onTogglePin: (path: string) => void;
  pinnedPaths: ReadonlySet<string>;
  openLocalPaths: string[];
  titleFor: (doc: LoadedDocument) => string;
  isDirty: (doc: LoadedDocument) => boolean;
  dirtyPaths: ReadonlySet<string>;
  subscribeDirty: (path: string, cb: () => void) => () => void;
  subscribeEdits: (path: string, cb: () => void) => () => void;
  getEditSnapshot: (path: string) => string | undefined;
  /** LiveTitle compute — keeps untitled tab names live while typing. */
  computeTitle: (doc: LoadedDocument) => string;
  overviewOpen: boolean;
  onOverviewOpenChange: (open: boolean) => void;
  /** Bulk-close an arbitrary subset (integrator wires closeMany — the overview's
   *  "Close all" footer uses it; dirty docs still go through the unsaved-changes
   *  chooser). */
  onClosePaths: (paths: string[]) => void;
  /** Open `path` beside the active document. Omit to hide "Open beside" in the tab menu. */
  onOpenBeside?: (path: string) => void;
  /** The two documents of the current side-by-side view, or null when showing one page. */
  besideSides?: readonly [string, string] | null;
  /** End the side-by-side view, keeping `keepPath` open as the single page. Omit to hide "Show single
   *  page" in the tab menu. */
  onCloseSplit?: (keepPath: string) => void;
}
