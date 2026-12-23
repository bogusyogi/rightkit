import { hostAppName } from "@rightkit/document-core/host";
import { createContext, useCallback, useContext, useMemo, type ReactNode } from "react";
import { useSplitView } from "./split/useSplitView.js";
import { useSplitNarrow } from "./split/useSplitNarrow.js";
import type { TabStripProps } from "./tabs/tabStripProps.js";
import { capabilitiesFor } from "../documents/capabilities.js";
import { useReadEdit } from "./useReadEdit.js";
import { useSearchJumpSource } from "./sidebar/search/useSearchJumpSource.js";
import { toast } from "@rightkit/platform-ui/headless";
import type { ViewMode } from "@rightkit/document-core/documents/types";
import { useAppDocumentCore } from "./useAppDocumentCore.js";
import { useAppChromeState } from "./useAppChromeState.js";
import { useAppShellSetup } from "./useAppShellSetup.js";
import { useAppPaneSearch } from "./useAppPaneSearch.js";
import { useAppTabChrome } from "./useAppTabChrome.js";
import { useAppCommands } from "./useAppCommands.js";
import { useAppSlots } from "./useAppSlots.js";
import { writeClipboardText } from "@rightkit/document-core/state/tauriBridge";
import { notices } from "../notices.js";

/**
 * Hook composition for the whole app shell. Hook call order matches the original useAppState exactly:
 * document core → chrome state → shell setup → pane/search → tab chrome/zoom/lifecycle → commands &
 * shortcuts → slots. Plain (non-hook) derivations stay between the same hook calls they originally did.
 */
function useAppState() {
  const {
    blockDrafts,
    tabs,
    docBarSlot,
    setDocBarSlot,
    dirtyPaths,
    subscribeDirty,
    viewState,
    library,
    docs,
  } = useAppDocumentCore();
  const { openDocs, activePath, editsRef, subscribeEdits, getEditSnapshot, getExternalSeq } = tabs;
  const { views, contentScrollRef, requestViewChange } = viewState;
  const { recents, pinnedPaths, pinnedEntries, onTogglePin } = library;
  const { activate, open, openLiveUrl, openRecent, onOpenDialog, newDocument, onSave } = docs;
  const { isDirty, restoringSession } = docs;

  const {
    settingsOpen,
    setSettingsOpen,
    paletteOpen,
    setPaletteOpen,
    helpOpen,
    setHelpOpen,
    openUrlDialog,
    setOpenUrlDialog,
    tabOverviewOpen,
    setTabOverviewOpen,
    sidebarMode,
    setSidebarOpen,
    inspectorOpen,
    toggleInspector,
    closeInspector,
  } = useAppChromeState();
  const sidebarCollapsed = sidebarMode !== "expanded";

  const {
    settings,
    update,
    handleOpenSettings,
    dragOver,
    rootDragProps,
    docxMenu,
    setDocxMenu,
    markdownExport,
    registerPdfPrint,
    registerMarkdownExport,
    handlePrint,
    handleSaveAsPdf,
    docContextMenu,
    closeDocContextMenu,
    autoUpdateCheckRan,
    previewScrollStore,
    sourceViewStateRef,
  } = useAppShellSetup({ docs, activePath, setSettingsOpen });

  const active = openDocs.find((d) => d.path === activePath) ?? null;
  // Tab order == openDocs order (titlebar tabs use index-keyed ids for aria-controls/labelledby).
  const activeIndex = openDocs.findIndex((d) => d.path === activePath);
  const quitDirtyDocs = openDocs.filter((doc) => isDirty(doc));
  const view = active ? (views[active.path] ?? "preview") : "preview";

  const {
    livePaths,
    renderedPaths,
    searchProvider,
    openFind,
    toggleFind,
    closeFind,
    findBarProps,
    canOpenFind,
    findOpen,
    findMode,
    registerSearchProviderFor,
    htmlPropsFor,
  } = useAppPaneSearch({
    docs,
    tabs,
    openDocs,
    activePath,
    active,
    blockDrafts,
    previewScrollStore,
    sourceViewStateRef,
  });

  // Read the live editsRef (not the debounced `edits` state) so the controlled editor + command-palette
  // text actions see the latest keystroke without App re-rendering on every keystroke.
  const activeText = active ? (editsRef.current[active.path] ?? active.content) : "";
  const activeEditable = active ? capabilitiesFor(active.format).canEdit : false;
  const {
    editing,
    mode: activeReadEdit,
    beginEdit,
    toggleEdit,
  } = useReadEdit({
    active,
    openDocs,
    blockDrafts,
    overlayOpen: settingsOpen || paletteOpen || helpOpen || openUrlDialog || tabOverviewOpen,
  });
  // Raw source is an editing surface, so choosing it from reading starts editing.
  const onChangeView = useCallback(
    (next: ViewMode) => {
      if (next === "source" || next === "both") beginEdit();
      return requestViewChange(next);
    },
    [beginEdit, requestViewChange],
  );
  useSearchJumpSource(activePath, onChangeView);
  const activeTextLike = active ? capabilitiesFor(active.format).canReplace : false;
  // Whole-document copy — shared by the command palette, the bottom-bar button, and the document
  // context menu's "Copy contents". Null for non-text formats (pdf/image/docx binary surfaces).
  const copyContents =
    activeTextLike && active
      ? () =>
          void writeClipboardText(activeText)
            .then(() => toast(notices().documentContentsCopied, "success"))
            .catch(() => toast(notices().clipboardCopyFailed, "error"))
      : null;

  const {
    titleBarTitleFor,
    tabStripProps,
    openPathsSet,
    openExplorerPath,
    cycleTab,
    jumpToTab,
    zoom,
    openFromClipboard,
  } = useAppTabChrome({
    docs,
    tabs,
    activePath,
    sidebarCollapsed,
    tabOverviewOpen,
    setTabOverviewOpen,
    pinnedPaths,
    onTogglePin,
    dirtyPaths,
    subscribeDirty,
    active,
    view,
    settings,
    update,
    autoUpdateCheckRan,
  });
  const titleBarTitle = active ? titleBarTitleFor(active) : hostAppName();

  const { paletteItems, distractionFree, fullscreenConfirm } =
    useAppCommands({
      docs,
      openDocs,
      recents,
      active,
      activeEditable,
      activeReadEdit,
      toggleEdit,
      beginEdit,
      activeTextLike,
      activeText,
      copyContents,
      settings,
      update,
      onChangeView,
      docxMenu,
      markdownExport,
      handlePrint,
      handleSaveAsPdf,
      openFromClipboard,
      cycleTab,
      jumpToTab,
      blockDrafts,
      searchProvider,
      canOpenFind,
      findOpen,
      openFind,
      settingsOpen,
      setSettingsOpen,
      paletteOpen,
      setPaletteOpen,
      helpOpen,
      setHelpOpen,
      openUrlDialog,
      setOpenUrlDialog,
      setTabOverviewOpen,
    });

  const { onOpenPathForRouter, menuProps, modeProps } = useAppSlots({
    docs,
    active,
    view,
    onChangeView,
    handlePrint,
    handleSaveAsPdf,
    docxMenu,
    activeReadEdit,
  });

  // Side-by-side documents. The tab strip gets the open-beside actions; the shell reads the pair and the
  // narrow-window flag to decide between two sides and one page.
  const split = useSplitView({ openDocs, activePath, activate });
  const splitNarrow = useSplitNarrow();
  const { openBeside, closeSide, sides } = split;
  const tabStripPropsWithSplit = useMemo<TabStripProps>(
    () => ({
      ...tabStripProps,
      onOpenBeside: openBeside,
      besideSides: sides,
      onCloseSplit: (keepPath: string) => closeSide(sides?.[0] === keepPath ? 1 : 0),
    }),
    [tabStripProps, openBeside, closeSide, sides],
  );

  const openUrl = () => setOpenUrlDialog(true);
  return {
    split,
    splitNarrow,
    dragOver,
    rootDragProps,
    distractionFree,
    activePath,
    openPathsSet,
    recents,
    pinnedPaths,
    pinnedEntries,
    activate,
    openRecent,
    openExplorerPath,
    onTogglePin,
    library,
    onOpenDialog,
    openUrl,
    openFromClipboard,
    newDocument,
    handleOpenSettings,
    sidebarMode,
    setSidebarOpen,
    menuProps,
    modeProps,
    active,
    activeIndex,
    activeEditable,
    activeReadEdit,
    editing,
    toggleEdit,
    titleBarTitle,
    titleBarTitleFor,
    subscribeEdits,
    getEditSnapshot,
    getExternalSeq,
    sidebarCollapsed,
    isDirty,
    dirtyPaths,
    subscribeDirty,
    tabStripProps: tabStripPropsWithSplit,
    view,
    docBarSlot,
    setDocBarSlot,
    inspectorOpen,
    toggleInspector,
    closeInspector,
    findBarProps,
    canOpenFind,
    findOpen,
    zoom,
    docs,
    restoringSession,
    openDocs,
    blockDrafts,
    livePaths,
    renderedPaths,
    views,
    contentScrollRef,
    viewState,
    onSave,
    setDocxMenu,
    registerPdfPrint,
    registerMarkdownExport,
    findMode,
    searchProvider,
    toggleFind,
    closeFind,
    onChangeView,
    registerSearchProviderFor,
    onOpenPathForRouter,
    htmlPropsFor,
    sourceViewStateRef,
    tabs,
    docxMenu,
    settings,
    update,
    docContextMenu,
    closeDocContextMenu,
    copyContents,
    paletteItems,
    settingsOpen,
    setSettingsOpen,
    paletteOpen,
    setPaletteOpen,
    helpOpen,
    setHelpOpen,
    openUrlDialog,
    setOpenUrlDialog,
    quitDirtyDocs,
    open,
    openLiveUrl,
    fullscreenConfirm,
  };
}

export type AppState = ReturnType<typeof useAppState>;

const AppContext = createContext<AppState | null>(null);

/** Read the composed app state inside AppProvider. */
export function useAppContext(): AppState {
  const app = useContext(AppContext);
  if (!app) throw new Error("useAppContext must be used inside AppProvider");
  return app;
}

/** Mounts the composed app state (all top-level hooks) for AppShell and its children. */
export function AppProvider({ children }: { children: ReactNode }) {
  const app = useAppState();
  return <AppContext.Provider value={app}>{children}</AppContext.Provider>;
}
