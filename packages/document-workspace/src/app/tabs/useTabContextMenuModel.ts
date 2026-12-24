// The tab menu's facts, actions and offered entries: what kind of document it is for, the path,
// clipboard and reveal calls behind its rows, and which rows there are. No words.
import { useLatest } from "@rightkit/platform-ui/headless";
import { useMemo } from "react";
import type { LoadedDocument } from "@rightkit/document-core/documents/types";
import { revealInFileExplorer } from "@rightkit/document-core/state/tauriBridge";
import {
  breadcrumbPath,
  copyText,
  isLocalFileDoc,
  pathBase,
  pathFolder,
  relativePath,
} from "../sidebar/SidebarPathUtils.js";

export type TabMenuEntryId =
  | "open"
  | "close"
  | "close-others"
  | "close-right"
  | "close-all"
  | "pin-tab"
  | "open-beside"
  | "close-split"
  | "pin-sidebar"
  | "copy-path"
  | "copy-relative"
  | "copy-name"
  | "copy-folder"
  | "copy-breadcrumbs"
  | "reveal";

export interface TabMenuEntry {
  id: TabMenuEntryId;
  separatorBefore?: boolean;
  disabled?: boolean;
  run: () => unknown;
}

export function useTabContextMenuModel({
  doc,
  openLocalPaths,
  onActivate,
  onCloseDoc,
  onCloseOthers,
  onCloseRight,
  onCloseAll,
  onTogglePin,
  onToggleSidebarPin,
  onOpenBeside,
  onCloseSplit,
  pinned = false,
  pinLimitReached = false,
}: {
  doc: LoadedDocument;
  openLocalPaths: string[];
  onActivate: (path: string) => void;
  onCloseDoc: (path: string) => void;
  onCloseOthers: (path: string) => void;
  onCloseRight: (path: string) => void;
  onCloseAll: () => void;
  onTogglePin: (path: string) => void;
  onToggleSidebarPin: (path: string) => void;
  onOpenBeside?: (path: string) => void;
  onCloseSplit?: (keepPath: string) => void;
  /** The tab is pinned to the strip. */
  pinned?: boolean;
  /** Pinning another tab would pass the stored limit, so an unpinned tab's pin row is disabled. */
  pinLimitReached?: boolean;
}) {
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
  // Stable while the document and the open paths are, so the menu's items can be memoized on it.
  const actions = useMemo(
    () => ({
      open: () => cb.current.onActivate(docPath),
      close: () => cb.current.onCloseDoc(docPath),
      closeOthers: () => cb.current.onCloseOthers(docPath),
      closeRight: () => cb.current.onCloseRight(docPath),
      closeAll: () => cb.current.onCloseAll(),
      togglePin: () => cb.current.onTogglePin(docPath),
      openBeside: () => cb.current.onOpenBeside?.(docPath),
      closeSplit: () => cb.current.onCloseSplit?.(docPath),
      toggleSidebarPin: () => cb.current.onToggleSidebarPin(docPath),
      copyPath: () => copyText(pathText),
      copyRelativePath: () => copyText(relativePath(docPath, openLocalPaths)),
      copyFileName: () => copyText(pathBase(docPath)),
      copyFolderPath: () => copyText(pathFolder(docPath)),
      copyBreadcrumbsPath: () => copyText(breadcrumbPath(docPath)),
      reveal: () => revealInFileExplorer(docPath),
    }),
    [pathText, docPath, openLocalPaths, cb],
  );
  const offersBeside = !!onOpenBeside;
  const offersCloseSplit = !!onCloseSplit;
  // Stable while the facts behind it are, so the menu's items can be memoized on it.
  const entries = useMemo<TabMenuEntry[]>(
    () => [
      { id: "open", run: actions.open },
      { id: "close", run: actions.close },
      { id: "close-others", run: actions.closeOthers },
      { id: "close-right", run: actions.closeRight },
      { id: "close-all", run: actions.closeAll },
      {
        id: "pin-tab",
        separatorBefore: true,
        disabled: !pinned && pinLimitReached,
        run: actions.togglePin,
      },
      ...(offersBeside ? [{ id: "open-beside" as const, run: actions.openBeside }] : []),
      ...(offersCloseSplit ? [{ id: "close-split" as const, run: actions.closeSplit }] : []),
      ...(local
        ? [{ id: "pin-sidebar" as const, separatorBefore: true, run: actions.toggleSidebarPin }]
        : []),
      { id: "copy-path", separatorBefore: true, run: actions.copyPath },
      ...(local
        ? [
            { id: "copy-relative" as const, run: actions.copyRelativePath },
            { id: "copy-name" as const, run: actions.copyFileName },
            { id: "copy-folder" as const, run: actions.copyFolderPath },
            { id: "copy-breadcrumbs" as const, run: actions.copyBreadcrumbsPath },
            { id: "reveal" as const, separatorBefore: true, run: actions.reveal },
          ]
        : []),
    ],
    [local, pinned, pinLimitReached, offersBeside, offersCloseSplit, actions],
  );
  return { local, isWeb, docPath, pathText, actions, entries };
}
