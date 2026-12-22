import { useCloseFindOnSurfaceChange } from "../../app/useCloseFindOnSurfaceChange.js";
import {
  lazy,
  Suspense,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
  type RefObject,
  type UIEventHandler,
} from "react";
import { PaneActiveContext, usePaneVisible } from "@rightkit/document-core/app/shell/docBar";
import { useEditText } from "../../app/useEditText.js";
import { useMirroredEditText } from "../useMirroredEditText.js";
import { Keyboard } from "@phosphor-icons/react/dist/icons/Keyboard";
import { Target } from "@phosphor-icons/react/dist/icons/Target";
import { FullscreenIcon } from "../FullscreenIcon.js";
import type { EditorView } from "@codemirror/view";
import type { EditorView as ProseMirrorEditorView } from "prosemirror-view";
import { TextSelection } from "prosemirror-state";
import type { SearchProvider, ViewMode } from "@rightkit/document-core/documents/types";
import type { SourceEditorViewState } from "../txt/TxtEditor.js";
import { scrollPosIntoView } from "../txt/cmScroll.js";
import { MarkdownEditor, type MarkdownToolbarState } from "@rightkit/markdown-editor/documents/markdown/MarkdownEditor";
import type { MarkdownSourceRange } from "@rightkit/markdown-editor/documents/markdown/MarkdownProtectedBlock";
import type { MarkdownTableContext } from "@rightkit/markdown-editor/documents/markdown/tables/markdownTableCommands";
import {
  collectMarkdownHeadings,
  collectSourceMapHeadings,
  type MarkdownHeading,
} from "@rightkit/markdown-editor/documents/markdown/markdownTools";
import { Dropdown, Item, Sep, TBtn } from "@rightkit/document-core/documents/toolbarPrimitives";
import { useMarkdownCoreSubscription } from "@rightkit/markdown-editor/documents/markdown/core/useMarkdownCoreSubscription";
import { useMarkdownCoreOptional } from "@rightkit/markdown-editor/documents/markdown/MarkdownCoreProvider";
import { MarkdownWorkspacePanel } from "@rightkit/markdown-editor/documents/markdown/properties/MarkdownWorkspacePanel";
import type { MarkdownExportApi } from "@rightkit/markdown-editor/documents/markdown/export/markdownExportTypes";
import { useSettings } from "@rightkit/document-core/settings/settings";
import { logicalSourceToPmPosition, postPmSelectionToCore } from "@rightkit/markdown-editor/documents/markdown/projection/pmSelectionBridge";
import { publishMarkdownDocumentActivity } from "@rightkit/markdown-editor/documents/markdown/markdownDocumentActivity";
import { useMarkdownRemoteImageSession } from "@rightkit/markdown-editor/documents/markdown/remoteImages";
import { documentEvent } from "@rightkit/document-core/host";
import { MarkdownPaneDivider } from "./MarkdownPaneDivider.js";
import { useMarkdownScrollLink } from "./MarkdownScrollLink.js";

/** Below this container width the Both view shows the rendered page alone. */
const SPLIT_MIN_WIDTH = 900;

// Source editor (CodeMirror) is lazy so md OPEN stays light — only the preview loads. DocumentRouter
// prefetches this chunk when a md doc opens, so by the time the drawer is opened it's already warm
// (the drawer shows readable source while the chunk resolves). The preview never unmounts, so the
// Suspense fallback only ever covers the drawer.
const TextEditor = lazy(() => import("../txt/TxtEditor.js").then((m) => ({ default: m.TextEditor })));
const noopSubscribeEdits = (_path: string, _cb: () => void) => () => {};
const noopEditSnapshot = (_path: string) => undefined;

export function MarkdownSourceFallback({ text }: { text: string }) {
  return (
    <div className="h-full overflow-auto bg-panel px-8 py-6">
      <pre
        data-vr-markdown-source-fallback=""
        className="min-h-full whitespace-pre-wrap rounded-lg px-8 py-7 font-mono text-sm leading-relaxed"
        style={{ background: "var(--reader-surface)", color: "var(--doc-fg)" }}
      >
        {text}
      </pre>
    </div>
  );
}

export function selectAndScrollSourceLine(view: EditorView, lineNumber: number) {
  const line = view.state.doc.line(Math.max(1, Math.min(lineNumber, view.state.doc.lines)));
  view.dispatch({
    selection: { anchor: line.from, head: line.to },
    scrollIntoView: true,
    userEvent: "select.pointer",
  });
  scrollPosIntoView(view, line.from);
  view.focus();
}

export function selectAndScrollSourceRange(view: EditorView, range: MarkdownSourceRange) {
  const from = Math.max(0, Math.min(range.from, view.state.doc.length));
  const to = Math.max(from, Math.min(range.to, view.state.doc.length));
  view.dispatch({
    selection: { anchor: from, head: to },
    scrollIntoView: true,
    userEvent: "select.pointer",
  });
  scrollPosIntoView(view, from);
  view.focus();
}

/**
 * Re-runs an outline jump on the next frame and after 80 and 250 ms, but only while the
 * selection still holds what the first jump set. A caret move or edit by the user ends the retries.
 */
function retryJumpWhileUnchanged(view: EditorView, jump: () => void) {
  const { anchor, head } = view.state.selection.main;
  const retry = () => {
    const current = view.state.selection.main;
    if (current.anchor === anchor && current.head === head) jump();
  };
  requestAnimationFrame(retry);
  window.setTimeout(retry, 80);
  window.setTimeout(retry, 250);
}

interface Props {
  text: string;
  documentPath?: string;
  subscribeEdits?: (path: string, cb: () => void) => () => void;
  getEditSnapshot?: (path: string) => string | undefined;
  devMode?: boolean;
  /** Source drawer open. The preview stays MOUNTED across this toggle (drawer-style, like HTML) — no
   *  remount, so opening source no longer flashes a loading skeleton / re-renders / resets scroll. */
  showSource: boolean;
  /** Wave 2 Read mode: hybrid view becomes non-editable and the source drawer stays closed —
   *  editing is only ever reachable in Edit. */
  readOnly?: boolean;
  /** Close the shared find bar when the rendered/source surface switches. */
  onCloseFind?: () => void;
  onChange: (text: string) => void;
  onSave: () => void;
  registerSearchProvider: (provider: SearchProvider | null) => void;
  findBar?: ReactNode;
  findMode?: "find" | "replace";
  onRequestFind?: () => void;
  onRequestReplace?: () => void;
  onOpenPath?: (path: string) => void;
  onChangeView?: (view: ViewMode) => void;
  active?: boolean;
  registerMarkdownExport?: (api: MarkdownExportApi | null) => void;
  /** App-owned raw-source selection/scroll, retained across a shelled dirty tab. */
  sourceViewStateRef?: RefObject<Record<string, SourceEditorViewState>>;
  scrollContainerRef?: RefObject<HTMLDivElement | null>;
  onScroll?: UIEventHandler<HTMLDivElement>;
  /** Caret or selection saved with the document, as logical source offsets. */
  restoredSelection?: { anchor: number; head: number };
  onSelectionChange?: (selection: { anchor: number; head: number }) => void;
  /**
   * Optional: Markdown document core to wire edits through. When
   * supplied, the source editor applies edits via the core instead
   * of the legacy `subscribeEdits`/`onChange` pipeline. Off by
   * default to preserve existing behavior.
   */
  markdownCore?: import("@rightkit/markdown-editor/documents/markdown/core/MarkdownDocumentCore").MarkdownDocumentCore;
  /** Side by side (Both): the source pane sits beside the page, and a divider resizes them. */
  sideBySide?: boolean;
}

export function MarkdownSourceDrawer({
  documentPath,
  text,
  onChange,
  onSave,
  registerSourceProvider,
  findBar,
  findMode,
  onRequestFind,
  onRequestReplace,
  headings,
  sourceFocusMode,
  sourceTypewriterMode,
  sourceFullscreen,
  sourceWidth,
  initialViewState,
  onJumpLine,
  onToggleFocus,
  onToggleTypewriter,
  onToggleFullscreen,
  onViewStateChange,
  onEditorReady,
  externalHistory = false,
  markdownCore,
  restoreTitle,
  expandTitle,
  showFullscreenToggle = true,
  linkScroll,
  onToggleLinkScroll,
  order,
  onFocusCapture,
  className = `relative flex min-h-0 min-w-0 flex-col bg-panel ${sourceFullscreen ? "-ml-px flex-1" : "shrink-0 border-l border-line"}`,
}: {
  documentPath?: string;
  text: string;
  onChange: (text: string) => void;
  onSave: () => void;
  registerSourceProvider: (provider: SearchProvider | null) => void;
  findBar?: ReactNode;
  findMode?: "find" | "replace";
  onRequestFind?: () => void;
  onRequestReplace?: () => void;
  headings: ReturnType<typeof collectMarkdownHeadings>;
  sourceFocusMode: boolean;
  sourceTypewriterMode: boolean;
  sourceFullscreen: boolean;
  sourceWidth: number;
  initialViewState: SourceEditorViewState | null;
  onJumpLine: (line: number) => void;
  onToggleFocus: () => void;
  onToggleTypewriter: () => void;
  onToggleFullscreen: () => void;
  onViewStateChange: (state: SourceEditorViewState) => void;
  onEditorReady: (view: EditorView | null) => void;
  externalHistory?: boolean;
  markdownCore?: import("@rightkit/markdown-editor/documents/markdown/core/MarkdownDocumentCore").MarkdownDocumentCore;
  restoreTitle?: string;
  expandTitle?: string;
  showFullscreenToggle?: boolean;
  className?: string;
  /** Side-by-side only: whether the page and the source scroll together. Omit outside that layout. */
  linkScroll?: boolean;
  onToggleLinkScroll?: () => void;
  /** Flex order inside the split row. Side by side places the source before the page. */
  order?: number;
  onFocusCapture?: () => void;
}) {
  return (
    <section
      className={className}
      onFocusCapture={onFocusCapture}
      style={{
        ...(sourceFullscreen ? undefined : { width: `${sourceWidth}%` }),
        order,
      }}
    >
      <div className="min-h-0 flex-1">
        <Suspense fallback={<MarkdownSourceFallback text={text} />}>
          <TextEditor
            documentPath={documentPath}
            mono
            markdownToolbar
            text={text}
            onChange={onChange}
            onSave={onSave}
            registerSearchProvider={registerSourceProvider}
            findBar={findBar}
            findMode={findMode}
            onRequestFind={onRequestFind}
            onRequestReplace={onRequestReplace}
            sourceToolbarActions={
              <MarkdownSourceActions
                headings={headings}
                focusMode={sourceFocusMode}
                typewriterMode={sourceTypewriterMode}
                sourceFullscreen={sourceFullscreen}
                onJumpLine={onJumpLine}
                onToggleFocus={onToggleFocus}
                onToggleTypewriter={onToggleTypewriter}
                onToggleFullscreen={onToggleFullscreen}
                restoreTitle={restoreTitle}
                expandTitle={expandTitle}
                showFullscreenToggle={showFullscreenToggle}
                linkScroll={linkScroll}
                onToggleLinkScroll={onToggleLinkScroll}
              />
            }
            initialViewState={initialViewState}
            onViewStateChange={onViewStateChange}
            onEditorReady={onEditorReady}
            autoFocus
            sourceFocusMode={sourceFocusMode}
            sourceTypewriterMode={sourceTypewriterMode}
            externalHistory={externalHistory}
            markdownCore={markdownCore}
          />
        </Suspense>
      </div>
    </section>
  );
}

export function useMarkdownSourceDrawer(
  text: string,
  onEditorReady?: (
    view: EditorView | null,
    jumpSourceToLine: (lineNumber: number) => void,
    jumpSourceToRange: (range: MarkdownSourceRange) => void,
  ) => void,
  onCaretOffsetChange?: (offset: number) => void,
  mappedHeadings?: MarkdownHeading[],
  documentPath?: string,
  externalSourceViewStateRef?: RefObject<Record<string, SourceEditorViewState>>,
) {
  const localSourceViewStateRef = useRef<SourceEditorViewState | null>(null);
  const sourceEditorRef = useRef<EditorView | null>(null);
  const [sourceWidth, setSourceWidth] = useState(42); // % — wide enough for Markdown tools while keeping preview visible
  const [sourceFullscreen, setSourceFullscreen] = useState(false);
  const [sourceFocusMode, setSourceFocusMode] = useState(false);
  const [sourceTypewriterMode, setSourceTypewriterMode] = useState(false);
  const headings = useMemo(
    () => mappedHeadings ?? collectMarkdownHeadings(text),
    [mappedHeadings, text],
  );

  const jumpSourceToLine = useCallback((lineNumber: number) => {
    const view = sourceEditorRef.current;
    if (!view) return;
    selectAndScrollSourceLine(view, lineNumber);
    retryJumpWhileUnchanged(view, () => selectAndScrollSourceLine(view, lineNumber));
  }, []);
  const jumpSourceToRange = useCallback((range: MarkdownSourceRange) => {
    const view = sourceEditorRef.current;
    if (!view) return;
    selectAndScrollSourceRange(view, range);
    retryJumpWhileUnchanged(view, () => selectAndScrollSourceRange(view, range));
  }, []);

  const drawerProps = {
    headings,
    sourceFocusMode,
    sourceTypewriterMode,
    sourceFullscreen,
    sourceWidth,
    initialViewState:
      (documentPath ? externalSourceViewStateRef?.current[documentPath] : undefined) ??
      localSourceViewStateRef.current,
    onJumpLine: jumpSourceToLine,
    onToggleFocus: () => setSourceFocusMode((value) => !value),
    onToggleTypewriter: () => setSourceTypewriterMode((value) => !value),
    onToggleFullscreen: () => setSourceFullscreen((value) => !value),
    onViewStateChange: (state: SourceEditorViewState) => {
      if (documentPath && externalSourceViewStateRef)
        externalSourceViewStateRef.current[documentPath] = state;
      else localSourceViewStateRef.current = state;
      onCaretOffsetChange?.(state.head);
    },
    onEditorReady: (view: EditorView | null) => {
      sourceEditorRef.current = view;
      onEditorReady?.(view, jumpSourceToLine, jumpSourceToRange);
    },
  };

  return {
    sourceWidth,
    setSourceWidth,
    sourceFullscreen,
    sourceEditorRef,
    jumpSourceToLine,
    jumpSourceToRange,
    drawerProps,
  };
}

export function MarkdownSplitPane({
  text,
  showSource,
  readOnly = false,
  onCloseFind,
  onChange,
  onSave,
  registerSearchProvider,
  findBar,
  findMode,
  onRequestFind,
  onRequestReplace,
  documentPath,
  subscribeEdits,
  getEditSnapshot,
  onOpenPath,
  onChangeView,
  active = true,
  registerMarkdownExport,
  sourceViewStateRef,
  scrollContainerRef,
  onScroll,
  restoredSelection,
  onSelectionChange,
  markdownCore,
  sideBySide = false,
}: Props) {
  const { settings } = useSettings();
  // When the core is supplied, mirror its snapshot into local state
  // so the rest of the component works without further changes. The
  // source editor's own updates route back through the core via the
  // legacy `onChange` path; the core is the source of truth.
  const contextCore = useMarkdownCoreOptional();
  const shown = usePaneVisible(active);
  useMarkdownRemoteImageSession(documentPath, shown);
  const resolvedCore = markdownCore ?? contextCore;
  const coreSnapshot = useMarkdownCoreSubscription(resolvedCore ?? undefined);
  const liveText = useEditText(
    subscribeEdits ?? noopSubscribeEdits,
    getEditSnapshot ?? noopEditSnapshot,
    documentPath ?? "",
  );
  // Core mode: MarkdownCoreProvider owns external ingress (origin-tagged); no mirror into the core.
  const [legacyText, setLegacyText] = useMirroredEditText(liveText, text);
  // Legacy fallback for non-core mode. In core mode the hot path is
  // direct: CodeMirror feeds update.changes and ProseMirror feeds
  // local block patches without whole-string LCS. This callback is
  // retained only for external reconciliation (bounded diff).
  const commitSurfaceChange = useCallback(
    (next: string, origin: "source" | "hybrid") => {
      if (!resolvedCore) {
        setLegacyText(next);
        onChange(next);
        return;
      }
      const current = resolvedCore.snapshot();
      if (current.logicalSource === next) return;
      // Complete-source callbacks are reconciliation-only. Keep this path
      // bounded and deterministic; local core surfaces feed native ranges.
      const edits: readonly import("@rightkit/markdown-editor/documents/markdown/core/types").MarkdownTextEdit[] = [
        {
          from: 0,
          to: current.logicalSource.length,
          insert: next,
          inheritMode: "preserve" as const,
        },
      ];
      resolvedCore.applyCommand({
        edits,
        expectedRevision: current.revision,
        origin,
        label: "Typing",
        coalesceKey: `${origin}:typing`,
      });
    },
    [onChange, resolvedCore, setLegacyText],
  );
  const handleHybridChange = useCallback(
    (next: string) => commitSurfaceChange(next, "hybrid"),
    [commitSurfaceChange],
  );
  const handleSourceChange = useCallback(
    (next: string) => commitSurfaceChange(next, "source"),
    [commitSurfaceChange],
  );
  const renderedText = coreSnapshot?.logicalSource ?? legacyText;
  // Headings feed only the source drawer's outline, so they are built while the drawer is open.
  const sourceDrawerOpen = showSource && !readOnly;
  const mappedHeadings = useMemo(() => {
    if (!sourceDrawerOpen) return [];
    return coreSnapshot
      ? collectSourceMapHeadings(coreSnapshot.logicalSource, coreSnapshot.sourceMap)
      : undefined;
  }, [coreSnapshot, sourceDrawerOpen]);
  const [caretOffset, setCaretOffset] = useState(0);
  // Focus and typewriter aids for the rendered page. They are separate from the source drawer's
  // own toggles, which stay on the CodeMirror surface.
  const [renderedFocusMode, setRenderedFocusMode] = useState(false);
  const [renderedTypewriterMode, setRenderedTypewriterMode] = useState(false);
  const toggleRenderedFocus = useCallback(() => setRenderedFocusMode((value) => !value), []);
  const toggleRenderedTypewriter = useCallback(
    () => setRenderedTypewriterMode((value) => !value),
    [],
  );
  const [tableContext, setTableContext] = useState<MarkdownTableContext | null>(null);
  // Side by side shows both editors but one toolbar: the one for the side being edited.
  const paneActive = useContext(PaneActiveContext);
  const [toolbarSide, setToolbarSide] = useState<"source" | "page">("source");
  const [toolbarState, setToolbarState] = useState<MarkdownToolbarState>({
    headingLevel: null,
    bold: false,
    italic: false,
    strike: false,
    code: false,
    highlight: false,
  });
  const [imageDialogRequest, setImageDialogRequest] = useState(0);
  const hybridEditorRef = useRef<ProseMirrorEditorView | null>(null);
  const selectionRangeRef = useRef({ anchor: 0, head: 0 });
  const captureHybridSelection = useCallback(() => {
    const view = hybridEditorRef.current;
    if (!view || !resolvedCore) return undefined;
    // Keyboard focus may leave the browser range in this editor before ProseMirror's
    // selection observer catches up. Reconcile that owned range before formatting.
    const domSelection = view.dom.ownerDocument.getSelection();
    if (
      domSelection?.anchorNode &&
      domSelection.focusNode &&
      view.dom.contains(domSelection.anchorNode) &&
      view.dom.contains(domSelection.focusNode)
    ) {
      try {
        const anchor = view.posAtDOM(domSelection.anchorNode, domSelection.anchorOffset);
        const head = view.posAtDOM(domSelection.focusNode, domSelection.focusOffset);
        const selection = TextSelection.between(
          view.state.doc.resolve(anchor),
          view.state.doc.resolve(head),
        );
        if (!selection.eq(view.state.selection))
          view.dispatch(view.state.tr.setSelection(selection));
      } catch {
        // Detached ranges use the editor's last owned selection.
      }
    }
    const snapshot = resolvedCore.snapshot();
    const hint = postPmSelectionToCore(
      resolvedCore,
      view.state.doc,
      view.state.selection,
      snapshot,
    );
    if (!hint) return undefined;
    const range = { anchor: hint.anchor, head: hint.head };
    selectionRangeRef.current = range;
    return range;
  }, [resolvedCore]);

  useEffect(() => {
    if (!active || !resolvedCore || !registerMarkdownExport) return;
    const fallbackTitle = (documentPath?.split(/[\\/]/).pop() ?? "Untitled").replace(
      /\.(md|markdown)$/i,
      "",
    );
    const api: MarkdownExportApi = {
      documentPath,
      getRevision: () => resolvedCore.snapshot().revision,
      // Export pipeline (DOM render, standalone HTML) is loaded on first export, not on open.
      createSnapshot: async (options) => {
        const { renderMarkdownExport } = await import("@rightkit/markdown-editor/documents/markdown/export/renderMarkdownExport");
        return renderMarkdownExport({
          snapshot: resolvedCore.snapshot(),
          documentPath,
          fallbackTitle,
          theme: options?.theme ?? "current",
          remoteImages: options?.remoteImages ?? "preserve",
          displayedImage: options?.displayedImage,
          safeHtmlEnabled: settings.markdownSafeHtml,
        });
      },
    };
    registerMarkdownExport(api);
    return () => registerMarkdownExport(null);
  }, [active, documentPath, registerMarkdownExport, resolvedCore, settings.markdownSafeHtml]);
  const pendingSourceRangeRef = useRef<MarkdownSourceRange | null>(null);
  const { sourceEditorRef, sourceWidth, setSourceWidth, jumpSourceToRange, drawerProps } =
    useMarkdownSourceDrawer(
    renderedText,
    (view, _jumpLine, jumpRange) => {
      if (view && pendingSourceRangeRef.current) {
        const range = pendingSourceRangeRef.current;
        pendingSourceRangeRef.current = null;
        jumpRange(range);
      }
    },
    setCaretOffset,
    mappedHeadings,
    documentPath,
    sourceViewStateRef,
  );

  // The active surface owns find: Hybrid when rendered, Source while the drawer is open.
  const hybridProviderRef = useRef<SearchProvider | null>(null);
  const sourceProviderRef = useRef<SearchProvider | null>(null);
  // Read mode keeps the drawer closed even if a persisted view asks for "source" — the drawer is
  // the editing surface, and Read never exposes one.
  // Side by side needs two panes. Below SPLIT_MIN_WIDTH the source drawer stays closed and the page
  // shows alone; the chosen view is kept, so widening the window brings the split back.
  const rootRef = useRef<HTMLDivElement | null>(null);
  const [rootWidth, setRootWidth] = useState(0);
  useEffect(() => {
    const el = rootRef.current;
    if (!el) return;
    const measure = () => setRootWidth(el.getBoundingClientRect().width);
    measure();
    if (typeof ResizeObserver === "undefined") {
      window.addEventListener("resize", measure);
      return () => window.removeEventListener("resize", measure);
    }
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    return () => observer.disconnect();
  }, []);
  const roomForSplit = rootWidth === 0 || rootWidth >= SPLIT_MIN_WIDTH;
  const drawer = showSource && !readOnly && !(sideBySide && !roomForSplit);
  // Both panes are visible only in the side-by-side view. The page stays mounted in every case.
  const split = drawer && sideBySide;
  const [linkScroll, setLinkScroll] = useState(true);
  const toggleLinkScroll = useCallback(() => setLinkScroll((value) => !value), []);
  useMarkdownScrollLink({
    enabled: split && linkScroll,
    pageViewRef: hybridEditorRef,
    sourceViewRef: sourceEditorRef,
  });
  useCloseFindOnSurfaceChange(drawer, !!findMode, onCloseFind);
  const showSourceRef = useRef(drawer);
  showSourceRef.current = drawer;
  const publish = useCallback(() => {
    registerSearchProvider(
      showSourceRef.current ? sourceProviderRef.current : hybridProviderRef.current,
    );
  }, [registerSearchProvider]);
  const registerHybridProvider = useCallback(
    (p: SearchProvider | null) => {
      hybridProviderRef.current = p;
      publish();
    },
    [publish],
  );
  const registerSourceProvider = useCallback(
    (p: SearchProvider | null) => {
      sourceProviderRef.current = p;
      publish();
    },
    [publish],
  );
  useEffect(() => {
    publish();
  }, [publish]); // re-expose the active surface when the drawer toggles
  useEffect(() => () => registerSearchProvider(null), [registerSearchProvider]);

  const openSourceAtRange = useCallback(
    (range: { from: number; to: number }) => {
      const from = Math.max(0, Math.min(range.from, renderedText.length));
      const to = Math.max(from, Math.min(range.to, renderedText.length));
      pendingSourceRangeRef.current = { from, to };
      if (!showSourceRef.current) {
        onChangeView?.("source");
        return;
      }
      jumpSourceToRange({ from, to });
      pendingSourceRangeRef.current = null;
    },
    [jumpSourceToRange, onChangeView, renderedText],
  );

  // Read-mode outline/issue jump: the source drawer is unavailable, so select the range inside the
  // hybrid view instead — same "jump to the thing" intent, never an edit surface.
  const revealInHybrid = useCallback(
    (range: { from: number; to: number }) => {
      const view = hybridEditorRef.current;
      if (!view || view.isDestroyed || !resolvedCore) return;
      const pos = logicalSourceToPmPosition(view.state.doc, range.from, resolvedCore.snapshot());
      const clamped = Math.max(0, Math.min(pos, view.state.doc.content.size));
      try {
        const sel = TextSelection.near(view.state.doc.resolve(clamped));
        view.dispatch(view.state.tr.setSelection(sel).scrollIntoView());
        view.focus();
      } catch {
        // Positions inside protected/atom blocks have no text cursor — leave the doc as-is.
      }
    },
    [resolvedCore],
  );

  useEffect(() => {
    publishMarkdownDocumentActivity(documentPath, shown);
    return () => publishMarkdownDocumentActivity(documentPath, false);
  }, [shown, documentPath]);

  // Read mode: undo/redo mutate the doc — the listeners stay off entirely (the Edit menu that
  // fires these events is hidden too, so nothing is lost).
  useEffect(() => {
    if (!active || !resolvedCore || readOnly) return;
    const onUndo = () => {
      if (!drawer) captureHybridSelection();
      resolvedCore.undo();
    };
    const onRedo = () => {
      if (!drawer) captureHybridSelection();
      resolvedCore.redo();
    };
    window.addEventListener(documentEvent("undo"), onUndo);
    window.addEventListener(documentEvent("redo"), onRedo);
    return () => {
      window.removeEventListener(documentEvent("undo"), onUndo);
      window.removeEventListener(documentEvent("redo"), onRedo);
    };
  }, [active, resolvedCore, readOnly, drawer, captureHybridSelection]);

  useEffect(() => {
    if (!drawer || !sourceEditorRef.current) return;
    if (pendingSourceRangeRef.current) {
      const range = pendingSourceRangeRef.current;
      pendingSourceRangeRef.current = null;
      jumpSourceToRange(range);
      return;
    }
  }, [drawer, jumpSourceToRange, sourceEditorRef.current]);

  const getInsertAt = useCallback(() => {
    return (
      sourceEditorRef.current?.state.selection.main.head ??
      selectionRangeRef.current.head ??
      caretOffset
    );
  }, [caretOffset, sourceEditorRef]);

  return (
    <div ref={rootRef} className="flex h-full min-h-0 min-w-0 bg-ink">
      {/* Hybrid render is ALWAYS mounted; source hides it via CSS
          so the ProseMirror view stays mounted and pointer-movement caching
          remains free. The section's parent chain never changes shape. Side by side,
          the source drawer takes a flex order before this section, so nothing remounts. */}
      <section
        className={drawer && !split ? "hidden" : "min-h-0 min-w-0 flex-1"}
        aria-hidden={drawer && !split ? true : undefined}
        onFocusCapture={split ? () => setToolbarSide("page") : undefined}
      >
        <PaneActiveContext.Provider value={paneActive && (!split || toolbarSide === "page")}>
        {/* resolvedCore is fixed for a mounted tab, and chromeHidden only hides the panel's own
              chrome — the editor's parent chain never changes shape, so toggling the source drawer
              can NEVER remount the hybrid editor (the DocumentRouter md invariant, one level down). */}
        {resolvedCore ? (
          <MarkdownWorkspacePanel
            core={resolvedCore}
            caretOffset={caretOffset}
            documentPath={documentPath}
            safeHtml={settings.markdownSafeHtml}
            onJumpToRange={readOnly ? revealInHybrid : openSourceAtRange}
            getInsertAt={getInsertAt}
            selection={selectionRangeRef.current}
            getEditorView={() => hybridEditorRef.current}
            tableContext={tableContext}
            toolbarState={toolbarState}
            onInsertImage={() => setImageDialogRequest((request) => request + 1)}
            chromeHidden={drawer && !split}
            readOnly={readOnly}
            onToggleSource={() => onChangeView?.("source")}
            captureSelection={captureHybridSelection}
            scrollContainerRef={scrollContainerRef}
            onScroll={onScroll}
            findBar={findBar}
            findMode={findMode}
            onRequestFind={onRequestFind}
            onRequestReplace={onRequestReplace}
            focusMode={renderedFocusMode}
            onToggleFocus={toggleRenderedFocus}
            typewriterMode={renderedTypewriterMode}
            onToggleTypewriter={toggleRenderedTypewriter}
          >
            <MarkdownEditor
              text={renderedText}
              onChange={handleHybridChange}
              onSave={onSave}
              documentPath={documentPath}
              onOpenPath={onOpenPath}
              onSourceJump={readOnly ? revealInHybrid : openSourceAtRange}
              restoredSelection={restoredSelection}
              onCaretOffsetChange={setCaretOffset}
              onSelectionRangeChange={(selection) => {
                selectionRangeRef.current = selection;
                onSelectionChange?.(selection);
              }}
              onEditorReady={(view) => {
                hybridEditorRef.current = view;
              }}
              onTableContextChange={setTableContext}
              onToolbarStateChange={(next) =>
                setToolbarState((current) =>
                  current.headingLevel === next.headingLevel &&
                  current.bold === next.bold &&
                  current.italic === next.italic &&
                  current.strike === next.strike &&
                  current.code === next.code &&
                  current.highlight === next.highlight
                    ? current
                    : next,
                )
              }
              registerSearchProvider={registerHybridProvider}
              core={resolvedCore}
              mappedHeadings={mappedHeadings}
              requestImageDialog={imageDialogRequest}
              focusMode={renderedFocusMode}
              typewriterMode={renderedTypewriterMode}
              surfaceHidden={(drawer && !split) || !shown}
              active={active}
              readOnly={readOnly}
            />
          </MarkdownWorkspacePanel>
        ) : (
          <MarkdownEditor
            text={renderedText}
            onChange={handleHybridChange}
            onSave={onSave}
            documentPath={documentPath}
            onOpenPath={onOpenPath}
            onSourceJump={readOnly ? revealInHybrid : openSourceAtRange}
              restoredSelection={restoredSelection}
            onCaretOffsetChange={setCaretOffset}
            onSelectionRangeChange={(selection) => {
              selectionRangeRef.current = selection;
                onSelectionChange?.(selection);
            }}
            onEditorReady={(view) => {
              hybridEditorRef.current = view;
            }}
            registerSearchProvider={registerHybridProvider}
            core={resolvedCore}
            focusMode={renderedFocusMode}
            typewriterMode={renderedTypewriterMode}
            surfaceHidden={!shown}
            active={active}
            readOnly={readOnly}
          />
        )}
        </PaneActiveContext.Provider>
      </section>

      {split && (
        <div className="flex min-h-0 shrink-0" style={{ order: -1 }}>
          <MarkdownPaneDivider
            value={sourceWidth}
            min={20}
            max={80}
            containerRef={rootRef}
            onChange={setSourceWidth}
          />
        </div>
      )}

      {drawer && (
        <PaneActiveContext.Provider value={paneActive && (!split || toolbarSide === "source")}>
        <MarkdownSourceDrawer
          onFocusCapture={split ? () => setToolbarSide("source") : undefined}
          documentPath={documentPath}
          text={renderedText}
          onChange={handleSourceChange}
          externalHistory={Boolean(resolvedCore)}
          onSave={onSave}
          registerSourceProvider={registerSourceProvider}
          findBar={findBar}
          findMode={findMode}
          onRequestFind={onRequestFind}
          onRequestReplace={onRequestReplace}
          {...drawerProps}
          sourceFullscreen={!split}
          showFullscreenToggle={!split}
          className={
            split
              ? "relative flex min-h-0 min-w-0 flex-col bg-panel shrink-0 border-r border-line"
              : undefined
          }
          order={split ? -2 : undefined}
          linkScroll={linkScroll}
          onToggleLinkScroll={split ? toggleLinkScroll : undefined}
          markdownCore={resolvedCore ?? undefined}
        />
        </PaneActiveContext.Provider>
      )}
    </div>
  );
}

export function MarkdownSourceActions({
  headings,
  focusMode,
  typewriterMode,
  sourceFullscreen,
  onJumpLine,
  onToggleFocus,
  onToggleTypewriter,
  onToggleFullscreen,
  restoreTitle = "Restore markdown split",
  expandTitle = "Expand markdown source",
  showFullscreenToggle = true,
  linkScroll,
  onToggleLinkScroll,
}: {
  headings: ReturnType<typeof collectMarkdownHeadings>;
  focusMode: boolean;
  typewriterMode: boolean;
  sourceFullscreen: boolean;
  onJumpLine: (line: number) => void;
  onToggleFocus: () => void;
  onToggleTypewriter: () => void;
  onToggleFullscreen: () => void;
  restoreTitle?: string;
  expandTitle?: string;
  showFullscreenToggle?: boolean;
  linkScroll?: boolean;
  onToggleLinkScroll?: () => void;
}) {
  return (
    <>
      {headings.length > 0 && (
        <Dropdown label="Outline" title="Jump to heading" minWidth={80} panelWidth={220}>
          {(close) =>
            headings.map((heading) => (
              <Item
                key={`${heading.line}-${heading.text}`}
                onRun={() => {
                  onJumpLine(heading.line);
                  close();
                }}
              >
                <span style={{ paddingLeft: (heading.depth - 1) * 10 }}>
                  {heading.text || `Line ${heading.line}`}
                </span>
              </Item>
            ))
          }
        </Dropdown>
      )}
      <Sep />
      <TBtn
        label={<Target size={16} aria-hidden="true" />}
        title="Focus current source line"
        active={focusMode}
        onRun={onToggleFocus}
      />
      <TBtn
        label={<Keyboard size={16} aria-hidden="true" />}
        title="Typewriter source mode"
        active={typewriterMode}
        onRun={onToggleTypewriter}
      />
      {onToggleLinkScroll && (
        <TBtn
          label="Link scroll"
          title="Link scrolling between source and page"
          active={linkScroll}
          onRun={onToggleLinkScroll}
          width={84}
        />
      )}
      {showFullscreenToggle && (
        <TBtn
          label={<FullscreenIcon restore={sourceFullscreen} />}
          title={sourceFullscreen ? restoreTitle : expandTitle}
          onRun={onToggleFullscreen}
        />
      )}
    </>
  );
}
