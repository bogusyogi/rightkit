// The tab menu's facts and actions: what kind of document it is for, and the path, clipboard and
// reveal calls behind its rows. No rows, no words.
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
  return { local, isWeb, docPath, pathText, actions };
}
