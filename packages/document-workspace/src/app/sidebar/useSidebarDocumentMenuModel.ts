// Which actions a document's context menu offers, and what each one does.
import { useLatest } from "@rightkit/platform-ui/headless";
import { useMemo } from "react";
import type { MenuItem } from "@rightkit/react-shell/react";
import type { LoadedDocument } from "@rightkit/document-core/documents/types";
import { revealInFileExplorer } from "@rightkit/document-core/state/tauriBridge";
import {
  breadcrumbPath,
  copyText,
  isLocalFileDoc,
  pathBase,
  pathFolder,
  relativePath,
} from "./SidebarPathUtils.js";

export type SidebarDocumentMenuActionId =
  | "open"
  | "close"
  | "close-others"
  | "close-right"
  | "close-all"
  | "pin"
  | "copy-path"
  | "copy-relative"
  | "copy-name"
  | "copy-folder"
  | "copy-breadcrumbs"
  | "reveal";

/** A menu item without its words; the host labels it by id. */
export type SidebarDocumentMenuEntry = Omit<MenuItem, "id" | "label"> & {
  id: SidebarDocumentMenuActionId;
};

export function useSidebarDocumentMenuModel({
  menu,
  openLocalPaths,
  pinned,
  onActivate,
  onCloseDoc,
  onCloseOthers,
  onCloseRight,
  onCloseAll,
  onTogglePin,
}: {
  menu: { doc: LoadedDocument };
  openLocalPaths: string[];
  pinned: boolean;
  onActivate: (path: string) => void;
  onCloseDoc: (path: string) => void;
  onCloseOthers?: () => void;
  onCloseRight?: () => void;
  onCloseAll: () => void;
  onTogglePin: (path: string) => void;
}) {
  const { doc } = menu;
  const local = isLocalFileDoc(doc);
  const pathText = doc.web?.url ?? doc.path;
  // Callbacks change identity every render; items must not (exitMs treats a new items identity as
  // a re-open), so run() reads the latest props through a ref.
  const cb = useLatest({ onActivate, onCloseDoc, onCloseOthers, onCloseRight, onCloseAll, onTogglePin });
  const hasOthers = !!onCloseOthers;
  const hasRight = !!onCloseRight;
  const docPath = doc.path;
  const isWeb = doc.format === "web";
  const entries = useMemo<SidebarDocumentMenuEntry[]>(
    () => [
      { id: "open", run: () => cb.current.onActivate(docPath) },
      { id: "close", run: () => cb.current.onCloseDoc(docPath) },
      ...(hasOthers ? [{ id: "close-others" as const, run: () => cb.current.onCloseOthers?.() }] : []),
      ...(hasRight ? [{ id: "close-right" as const, run: () => cb.current.onCloseRight?.() }] : []),
      { id: "close-all", run: () => cb.current.onCloseAll() },
      ...(local ? [{ id: "pin" as const, run: () => cb.current.onTogglePin(docPath) }] : []),
      {
        id: "copy-path",
        separatorBefore: true,
        run: () => copyText(pathText),
      },
      ...(local
        ? [
            { id: "copy-relative" as const, run: () => copyText(relativePath(docPath, openLocalPaths)) },
            { id: "copy-name" as const, run: () => copyText(pathBase(docPath)) },
            { id: "copy-folder" as const, run: () => copyText(pathFolder(docPath)) },
            { id: "copy-breadcrumbs" as const, run: () => copyText(breadcrumbPath(docPath)) },
            {
              id: "reveal" as const,
              separatorBefore: true,
              run: () => revealInFileExplorer(docPath),
            },
          ]
        : []),
    ],
    [hasOthers, hasRight, local, pinned, isWeb, pathText, docPath, openLocalPaths],
  );
  return { entries, isWeb };
}
