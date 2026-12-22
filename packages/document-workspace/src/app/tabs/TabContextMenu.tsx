// Context menu for one tab in the title-bar strip: the tab actions (close, pin, open beside) plus the
// path and reveal rows shared with the sidebar. The sidebar keeps its own DocumentMenu; this one adds the
// tab-only rows. The shell's ContextMenu owns keyboard, dismissal, focus return and viewport fit.
import { useLatest } from "@rightkit/platform-ui/headless";
import { useMemo } from "react";
import { ContextMenu, type MenuItem } from "@rightkit/react-shell/react";
import type { LoadedDocument } from "@rightkit/document-core/documents/types";
import { revealInFileExplorer } from "@rightkit/document-core/state/tauriBridge";
import { isMac } from "@rightkit/document-core/platform";
import { compactMenuItemClass, menuPanelClass } from "../sidebar/SidebarPrimitives.js";
import {
  breadcrumbPath,
  copyText,
  isLocalFileDoc,
  pathBase,
  pathFolder,
  relativePath,
} from "../sidebar/SidebarPathUtils.js";

export interface TabContextMenuProps {
  menu: { doc: LoadedDocument; x: number; y: number };
  openLocalPaths: string[];
  /** The tab is pinned to the strip. */
  pinned: boolean;
  /** Pinning another tab would pass the stored limit, so the pin row is disabled. */
  pinLimitReached: boolean;
  /** The sidebar's pinned-file list (a separate, persisted list of files). */
  sidebarPinned: boolean;
  /** Open beside is offered when provided; the strip omits it when there is no second document. */
  onOpenBeside?: (path: string) => void;
  /** Set when this document is one side of a split view. Ends the split and keeps `keepPath` open as the
   *  single page. */
  onCloseSplit?: (keepPath: string) => void;
  onClose: () => void;
  onActivate: (path: string) => void;
  onCloseDoc: (path: string) => void;
  onCloseOthers: (path: string) => void;
  onCloseRight: (path: string) => void;
  onCloseAll: () => void;
  onTogglePin: (path: string) => void;
  onToggleSidebarPin: (path: string) => void;
  titleFor: (doc: LoadedDocument) => string;
}

export function TabContextMenu({
  menu,
  openLocalPaths,
  pinned,
  pinLimitReached,
  sidebarPinned,
  onOpenBeside,
  onCloseSplit,
  onClose,
  onActivate,
  onCloseDoc,
  onCloseOthers,
  onCloseRight,
  onCloseAll,
  onTogglePin,
  onToggleSidebarPin,
  titleFor,
}: TabContextMenuProps) {
  const { doc, x, y } = menu;
  const local = isLocalFileDoc(doc);
  const pathText = doc.web?.url ?? doc.path;
  const docPath = doc.path;
  const isWeb = doc.format === "web";
  // Callbacks change identity every render; items must not (exitMs treats a new items identity as a
  // re-open), so run() reads the latest props through a ref.
  const cb = useLatest({
    onActivate,
    onCloseDoc,
    onCloseOthers,
    onCloseRight,
    onCloseAll,
    onTogglePin,
    onToggleSidebarPin,
    onOpenBeside,
    onCloseSplit,
  });
  const items: MenuItem[] = useMemo(
    () => [
      { id: "open", label: "Open", run: () => cb.current.onActivate(docPath) },
      { id: "close", label: "Close", run: () => cb.current.onCloseDoc(docPath) },
      { id: "close-others", label: "Close other tabs", run: () => cb.current.onCloseOthers(docPath) },
      { id: "close-right", label: "Close tabs to the right", run: () => cb.current.onCloseRight(docPath) },
      { id: "close-all", label: "Close all", run: () => cb.current.onCloseAll() },
      {
        id: "pin-tab",
        label: pinned
          ? "Unpin tab"
          : pinLimitReached
            ? "Pin tab (limit reached)"
            : "Pin tab",
        separatorBefore: true,
        disabled: !pinned && pinLimitReached,
        run: () => cb.current.onTogglePin(docPath),
      },
      ...(onOpenBeside
        ? [
            {
              id: "open-beside",
              label: "Open beside",
              run: () => cb.current.onOpenBeside?.(docPath),
            },
          ]
        : []),
      ...(onCloseSplit
        ? [
            {
              id: "close-split",
              label: "Show single page",
              run: () => cb.current.onCloseSplit?.(docPath),
            },
          ]
        : []),
      ...(local
        ? [
            {
              id: "pin-sidebar",
              label: sidebarPinned ? "Unpin from sidebar" : "Pin to sidebar",
              separatorBefore: true,
              run: () => cb.current.onToggleSidebarPin(docPath),
            },
          ]
        : []),
      {
        id: "copy-path",
        label: isWeb ? "Copy URL" : "Copy Path",
        separatorBefore: true,
        run: () => copyText(pathText),
      },
      ...(local
        ? [
            {
              id: "copy-relative",
              label: "Copy Relative Path",
              run: () => copyText(relativePath(docPath, openLocalPaths)),
            },
            { id: "copy-name", label: "Copy File Name", run: () => copyText(pathBase(docPath)) },
            { id: "copy-folder", label: "Copy Folder Path", run: () => copyText(pathFolder(docPath)) },
            {
              id: "copy-breadcrumbs",
              label: "Copy Breadcrumbs Path",
              run: () => copyText(breadcrumbPath(docPath)),
            },
            {
              id: "reveal",
              label: isMac() ? "Reveal in Finder" : "Reveal in File Explorer",
              separatorBefore: true,
              run: () => revealInFileExplorer(docPath),
            },
          ]
        : []),
    ],
    [
      local,
      isWeb,
      pinned,
      pinLimitReached,
      sidebarPinned,
      !!onOpenBeside,
      !!onCloseSplit,
      pathText,
      docPath,
      openLocalPaths,
      cb,
    ],
  );

  return (
    <ContextMenu
      x={x}
      y={y}
      items={items}
      onClose={onClose}
      label={`${titleFor(doc)} tab options`}
      width={224}
      itemAs="button"
      showLead={false}
      renderItem={(item) => item.label}
      className={`${menuPanelClass} overflow-y-auto py-0.5`}
      scrimClassName="no-print"
      exitMs={80}
      exitClassName="vr-pop-exit"
      slots={{
        item: `${compactMenuItemClass} [&.is-active]:bg-ink/50 [&.is-active]:text-paper`,
        separator: "my-1 h-px bg-line",
      }}
    />
  );
}
