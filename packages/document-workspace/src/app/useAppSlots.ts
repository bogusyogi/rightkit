import { useCallback, useMemo } from "react";
import type { LoadedDocument, ReadEditMode, ViewMode } from "@rightkit/document-core/documents/types";
import type { DocxMenuApi } from "@rightkit/docx-editor/documents/docx/menuApi";
import { capabilitiesFor } from "../documents/capabilities.js";
import type { useDocuments } from "./useDocuments.js";
import type { useFormatApis } from "./useFormatApis.js";
import type { useViewState } from "./useViewState.js";

type Docs = ReturnType<typeof useDocuments>;
type Formats = ReturnType<typeof useFormatApis>;

/** What the host's document menus are given. */
export interface DocumentMenusSlotProps {
  doc: LoadedDocument;
  view: ViewMode;
  onSave: () => void;
  onSaveAs: () => void;
  onPrint: () => void;
  /** Absent for formats that are already a PDF or cannot be laid out for print. */
  onSaveAsPdf?: () => void;
  onClose: () => void;
  onChangeView: (v: ViewMode) => void;
  onEditImageExternal?: () => void;
  /** Present once a DOCX editor is mounted — drives docx's menus + save/print. */
  docxMenu?: DocxMenuApi | null;
  /** Wave 2 Read mode — menu/view-switch editing affordances hide; file + viewing actions stay. */
  readOnly?: boolean;
}

/** What the host's view switch is given. */
export type DocumentModeSlotProps = Pick<
  DocumentMenusSlotProps,
  "doc" | "view" | "onChangeView" | "readOnly"
>;

export interface AppSlotsInput {
  docs: Docs;
  active: LoadedDocument | null;
  view: ViewMode;
  onChangeView: ReturnType<typeof useViewState>["requestViewChange"];
  handlePrint: Formats["handlePrint"];
  handleSaveAsPdf: Formats["handleSaveAsPdf"];
  docxMenu: Formats["docxMenu"];
  activeReadEdit: ReadEditMode;
}

/**
 * Stable close/edit/open callbacks and the docked-bar menu + mode slot props. Extracted verbatim from
 * useAppState; hook call order is unchanged.
 */
export function useAppSlots({
  docs,
  active,
  view,
  onChangeView,
  handlePrint,
  handleSaveAsPdf,
  docxMenu,
  activeReadEdit,
}: AppSlotsInput) {
  const { onSave, onSaveAs, requestClose, open } = docs;
  // Stabilized chrome props so the memoized Sidebar/Toolbar skip the per-keystroke
  // App re-render — slots are memoized on the data they actually read.
  const closeActive = useCallback(() => {
    if (active) requestClose(active.path);
  }, [active, requestClose]);
  const editActiveImageExternal = useCallback(() => {
    if (active) docs.onEditImageExternal(active);
  }, [active, docs]);
  // T2-3: stable identity so the memoized DocumentRouterTable doesn't see a fresh function every render.
  const onOpenPathForRouter = useCallback(
    (p: string, opts?: { background?: boolean }) => {
      void open(p, opts);
    },
    [open],
  );
  const menuProps = useMemo<DocumentMenusSlotProps | null>(
    () =>
      active
        ? {
            doc: active,
            view,
            onSave: () =>
              active.format === "html" ? docs.onHtmlSaveShortcut(active.path) : onSave(active),
            onSaveAs: () => onSaveAs(active),
            onPrint: () => handlePrint(active),
            onSaveAsPdf:
              active.format === "pdf" || active.format === "web" || active.format === "docx"
                ? undefined
                : () => handleSaveAsPdf(active),
            onClose: closeActive,
            onEditImageExternal: editActiveImageExternal,
            onChangeView,
            docxMenu: active.format === "docx" ? docxMenu : null,
            readOnly: activeReadEdit === "read",
          }
        : null,
    [
      active,
      view,
      docxMenu,
      onChangeView,
      onSave,
      onSaveAs,
      handlePrint,
      handleSaveAsPdf,
      docs,
      closeActive,
      editActiveImageExternal,
      activeReadEdit,
    ],
  );
  const modeProps = useMemo<DocumentModeSlotProps | null>(
    () =>
      active && capabilitiesFor(active.format).canSwitchView
        ? { doc: active, view, onChangeView, readOnly: activeReadEdit === "read" }
        : null,
    [active, view, onChangeView, activeReadEdit],
  );
  return { onOpenPathForRouter, menuProps, modeProps };
}
