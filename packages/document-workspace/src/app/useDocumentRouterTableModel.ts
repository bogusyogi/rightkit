import {
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ComponentProps,
  type CSSProperties,
  type ReactNode,
  type RefObject,
  type UIEvent,
  type WheelEvent,
} from "react";
import { splitSideStyle } from "./split/splitGeometry.js";
import type { EditingTabs } from "./shell/readEdit.js";
import type { DocumentRouter } from "../documents/DocumentRouter.js";
import { capabilitiesFor } from "../documents/capabilities.js";
import { isUntitled } from "@rightkit/document-core/documents/types";
import type { LoadedDocument, SearchProvider, ViewMeta, ViewMode } from "@rightkit/document-core/documents/types";
import type { DocxMenuApi } from "@rightkit/docx-editor/documents/docx/menuApi";
import type { ImageSaveFunction } from "@rightkit/media-ui";
import type { MarkdownExportApi } from "@rightkit/markdown-editor/documents/markdown/export/markdownExportTypes";
import type { SourceEditorViewState } from "../documents/txt/TxtEditor.js";
import type { PdfSaveFunction } from "../documents/pdf/pdfEditor.js";
import type { PdfSavePlan } from "../documents/pdf/pdfEditModel.js";

/** How a mounted pane is shown. Inactive panes are hidden with visibility, never `display:none`:
 *  WebView2 reloads a srcdoc iframe whose subtree was `display:none`. The paint-warm pane stays
 *  painted but transparent, so switching back to it is immediate. */
function paneStyle(visible: boolean, isPaintWarm: boolean, sideGeometry: CSSProperties): CSSProperties {
  if (visible) {
    return {
      ...sideGeometry,
      contentVisibility: "visible",
      visibility: "visible",
      opacity: 1,
      willChange: "opacity",
      zIndex: 1,
    };
  }
  if (isPaintWarm) {
    return {
      contentVisibility: "visible",
      visibility: "visible",
      opacity: 0,
      willChange: "opacity",
      zIndex: 0,
      pointerEvents: "none",
    };
  }
  return { contentVisibility: "hidden", visibility: "hidden", zIndex: 0, pointerEvents: "none" };
}

// Inactive DOCX/PDF panes must not publish toolbar or view-state updates, but their callbacks also
// must not change identity on every App render (their effects depend on these props).
export const inactiveDocxToolbar = (_api: DocxMenuApi | null) => {};
export const inactivePdfViewState = (_view: ViewMeta) => {};
export const inactivePdfPrint = (_fn: (() => Promise<boolean>) | null) => {};
export const inactiveMarkdownExport = (_api: MarkdownExportApi | null) => {};

export interface DocumentRouterTableProps {
  mountedDocs: LoadedDocument[];
  activePath: string | null;
  /** Paths currently allowed to own a heavy DocumentRouter tree. */
  livePaths: ReadonlySet<string>;
  renderedPaths: Set<string>;
  views: Record<string, ViewMode>;
  /** Which open documents are being edited. */
  editing: EditingTabs;
  contentScrollRef: RefObject<HTMLDivElement | null>;
  onContentScroll: (e: UIEvent<HTMLDivElement>) => void;
  onDocumentWheel: (e: WheelEvent<HTMLDivElement>) => void;
  subscribeEdits: (path: string, cb: () => void) => () => void;
  getEditSnapshot: (path: string) => string | undefined;
  getExternalSeq: (path: string) => number;
  /** App-owned source selection/scroll survives a dirty router shell + cold remount. */
  sourceViewStateRef: RefObject<Record<string, SourceEditorViewState>>;
  onTxtChange: (path: string, prevContent: string, text: string) => void;
  onSave: (doc: LoadedDocument) => void;
  onDocxSaveAs: (doc: LoadedDocument, buf: ArrayBuffer) => void;
  onDocxSave: (path: string, buf: ArrayBuffer) => void;
  onDocxChange: (path: string) => void;
  docxSaver: RefObject<(() => Promise<ArrayBuffer | null>) | null>;
  imageSaver: RefObject<ImageSaveFunction | null>;
  docxSaversRef: RefObject<Map<string, () => Promise<ArrayBuffer | null>>>;
  pdfSaversRef: RefObject<Map<string, PdfSaveFunction>>;
  pdfSavePlansRef: RefObject<Map<string, () => Promise<PdfSavePlan>>>;
  imageSaversRef: RefObject<Map<string, ImageSaveFunction>>;
  setDocxMenu: (api: DocxMenuApi | null) => void;
  setPdfPrint: (fn: (() => Promise<boolean>) | null) => void;
  setMarkdownExport: (api: MarkdownExportApi | null) => void;
  onImageChange: (path: string) => void;
  onPdfDirtyChange: (path: string, dirty: boolean) => void;
  openImageSibling: (currentPath: string, targetPath: string) => void;
  registerSearchProviderFor: (path: string) => (provider: SearchProvider | null) => void;
  onPdfViewState: (m: ViewMeta) => void;
  findBarEl: ReactNode;
  findMode?: "find" | "replace";
  canReplaceSearch: boolean;
  onChangeView: (view: ViewMode) => void;
  toggleFind: (replace: boolean) => void;
  closeFind: () => void;
  /** The side-by-side pair and the left share of the width, or null when one page is shown. Both sides
   *  are visible; only `activePath` is active (owns the scroll ref, wheel, find bar and toolbars). */
  split: { sides: readonly [string, string]; ratio: number } | null;
  /** Makes a visible, inactive side the active one. Called by the veil that covers that side. */
  onActivatePath: (path: string) => void;
  onOpenPath: (path: string, opts?: { background?: boolean }) => void;
  trackMdxGrant: (entryPath: string, grantedPath: string) => void;
  htmlPropsFor: (entryPath: string) => ComponentProps<typeof DocumentRouter>["html"] | undefined;
}

/** The text a pane's router is given. */
export function useFrozenRouterText(
  doc: LoadedDocument,
  getEditSnapshot: (path: string) => string | undefined,
): string {
  // Local keystrokes already live inside each editor + edit store. Freeze this input until disk/doc
  // identity changes; otherwise unrelated shell bookkeeping can feed a newer snapshot back through
  // DocumentRouter and repaint a heavy viewer mid-edit. Cold remounts still read latest snapshot.
  return useMemo(() => getEditSnapshot(doc.path) ?? doc.content, [doc, getEditSnapshot]);
}

export function registerDocxSaver(
  saversRef: DocumentRouterTableProps["docxSaversRef"],
  activeSaver: DocumentRouterTableProps["docxSaver"],
  path: string,
  activePath: string | null,
  fn: (() => Promise<ArrayBuffer | null>) | null,
): void {
  if (fn) saversRef.current?.set(path, fn);
  else saversRef.current?.delete(path);
  // Compare by path instead of closure-captured isActive so the active-pointer
  // update works regardless of when the viewer mounts (deferred by App.tsx).
  if (path === activePath) activeSaver.current = fn;
}

export function registerImageSaver(
  saversRef: DocumentRouterTableProps["imageSaversRef"],
  activeSaver: DocumentRouterTableProps["imageSaver"],
  path: string,
  activePath: string | null,
  fn: ImageSaveFunction | null,
): void {
  if (fn) saversRef.current?.set(path, fn);
  else saversRef.current?.delete(path);
  if (path === activePath) activeSaver.current = fn;
}

export function registerPaneSaver<T>(
  saversRef: RefObject<Map<string, T>>,
  path: string,
  fn: T | null | undefined,
): void {
  if (fn) saversRef.current?.set(path, fn);
  else saversRef.current?.delete(path);
}

/** A Word save from a pane: a new document asks where to go, a saved one is written in place. */
export function saveDocxBuffer(
  doc: LoadedDocument,
  buf: ArrayBuffer,
  onDocxSaveAs: DocumentRouterTableProps["onDocxSaveAs"],
  onDocxSave: DocumentRouterTableProps["onDocxSave"],
): void {
  if (isUntitled(doc.path)) {
    void onDocxSaveAs(doc, buf);
  } else {
    void onDocxSave(doc.path, buf);
  }
}

/** Which encoding warning a text document carries: some bytes were lost in decoding, or the file is
 *  not UTF-8 (its encoding is kept on save), or none. */
export function encodingNotice(
  doc: Pick<LoadedDocument, "lossy" | "encoding">,
  textLike: boolean,
): "lossy" | "detected" | null {
  if (!textLike) return null;
  if (doc.lossy) return "lossy";
  return doc.encoding && doc.encoding !== "UTF-8" ? "detected" : null;
}

/** What only the active pane may do: take the shared scroll ref, scroll and wheel, and publish its
 *  toolbar, print, export, view state, find and replace. Markdown owns its own scroll, so its page
 *  takes the scroll ref instead of the pane. `scroll` goes on the pane element, `router` on its
 *  DocumentRouter. */
export function paneGatedProps(
  pane: { isActive: boolean; markdownOwnsScroll: boolean },
  props: Pick<
    DocumentRouterTableProps,
    | "contentScrollRef"
    | "onContentScroll"
    | "onDocumentWheel"
    | "setDocxMenu"
    | "setPdfPrint"
    | "setMarkdownExport"
    | "onPdfViewState"
    | "findBarEl"
    | "findMode"
    | "canReplaceSearch"
    | "toggleFind"
  >,
) {
  const { isActive, markdownOwnsScroll } = pane;
  const paneScrolls = isActive && !markdownOwnsScroll;
  const markdownScrolls = isActive && markdownOwnsScroll;
  return {
    scroll: {
      ref: paneScrolls ? props.contentScrollRef : undefined,
      onScroll: paneScrolls ? props.onContentScroll : undefined,
      onWheelCapture: isActive ? props.onDocumentWheel : undefined,
      ...(paneScrolls ? { "data-document-scroll": "" } : {}),
    },
    router: {
      onDocxToolbar: isActive ? props.setDocxMenu : inactiveDocxToolbar,
      registerPdfPrint: isActive ? props.setPdfPrint : inactivePdfPrint,
      registerMarkdownExport: isActive ? props.setMarkdownExport : inactiveMarkdownExport,
      markdownScrollRef: markdownScrolls ? props.contentScrollRef : undefined,
      onMarkdownScroll: markdownScrolls ? props.onContentScroll : undefined,
      onPdfViewState: isActive ? props.onPdfViewState : inactivePdfViewState,
      findBar: isActive ? props.findBarEl : undefined,
      findMode: isActive ? props.findMode : undefined,
      onRequestReplace:
        isActive && props.canReplaceSearch ? () => props.toggleFind(true) : undefined,
    },
  };
}

/** Which mounted documents are active, visible, warm or live, one entry per pane. */
export function useDocumentRouterTableModel({
  mountedDocs,
  activePath,
  livePaths,
  renderedPaths,
  views,
  split,
}: Pick<
  DocumentRouterTableProps,
  "mountedDocs" | "activePath" | "livePaths" | "renderedPaths" | "views" | "split"
>) {
  const activePathRef = useRef(activePath);
  const [previousActivePath, setPreviousActivePath] = useState<string | null>(null);
  const [resizeActive, setResizeActive] = useState(false);

  useLayoutEffect(() => {
    if (activePathRef.current === activePath) return;
    setPreviousActivePath(activePathRef.current);
    activePathRef.current = activePath;
  }, [activePath]);

  useEffect(() => {
    let timer: number | undefined;
    let frame: number | undefined;
    const onResize = (): void => {
      setResizeActive(true);
      if (timer) window.clearTimeout(timer);
      if (frame) window.cancelAnimationFrame(frame);
      timer = window.setTimeout(() => {
        frame = window.requestAnimationFrame(() => setResizeActive(false));
      }, 120);
    };
    window.addEventListener("resize", onResize);
    return () => {
      window.removeEventListener("resize", onResize);
      if (timer) window.clearTimeout(timer);
      if (frame) window.cancelAnimationFrame(frame);
    };
  }, []);

  // During the activation render, the ref still points at the pane that was active in the previous
  // commit. Keep that router live synchronously so a fast switch cannot unmount it before App's
  // after-paint MRU bookkeeping catches up.
  const transitionPreviousPath =
    activePathRef.current !== activePath ? activePathRef.current : previousActivePath;

  return mountedDocs.map((doc) => {
    const isActive = doc.path === activePath;
    const view: ViewMode = views[doc.path] ?? "preview";
    const markdownOwnsScroll = doc.format === "md";
    const textLike = capabilitiesFor(doc.format).canReplace;
    // Background/restored tabs stay as lightweight shells. Active bypasses deferred bookkeeping:
    // its router mounts in this same commit, so first visit and cold revisit never paint an empty
    // shell. App defers only eviction/cleanup after activation has settled.
    // Visible is a separate notion from active: in a side-by-side view both sides are visible, and
    // only the active one is interactive. A side's index places its pane (splitSideStyle).
    const sideIndex = split ? split.sides.indexOf(doc.path) : -1;
    const visible = isActive || sideIndex >= 0;
    const sideGeometry =
      sideIndex === 0 || sideIndex === 1 ? splitSideStyle(sideIndex, split?.ratio ?? 0.5) : {};
    const hasRendered = isActive || renderedPaths.has(doc.path);
    const isLive =
      visible ||
      doc.path === transitionPreviousPath ||
      (hasRendered && livePaths.has(doc.path));
    // Keep only the immediately previous pane paint-warm. Warming every rendered document makes
    // each resize reflow every open Markdown/HTML tree & blocks window IPC for seconds.
    const isPaintWarm = !resizeActive && doc.path === transitionPreviousPath;
    return {
      key: `${doc.tabKey ?? doc.path}:${doc.reloadSeq ?? 0}`,
      doc,
      isActive,
      view,
      markdownOwnsScroll,
      textLike,
      encodingNotice: encodingNotice(doc, textLike),
      sideIndex,
      visible,
      sideGeometry,
      paneStyle: paneStyle(visible, isPaintWarm, sideGeometry),
      hasRendered,
      isLive,
      isPaintWarm,
    };
  });
}
