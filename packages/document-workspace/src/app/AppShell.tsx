import { AppFrame, Plane } from "@rightkit/react-shell/react";
import { Sidebar } from "./Sidebar.js";
import { Toolbar } from "./Toolbar.js";
import { DocumentContextMenu } from "./DocumentContextMenu.js";
import { ToastViewport } from "./ToastViewport.js";
import { AppDialogsHost } from "./AppDialogsHost.js";
import { DocumentPane } from "./DocumentPane.js";
import { TitleTools } from "./shell/TitleTools.js";
import { DropOverlay } from "./useFileDragOverlay.js";
import { useAppContext } from "./AppProvider.js";
import "../styles/start.css";
import "../styles/overlays.css";

/** Layout shell: renders the sidebar, toolbar, document pane, and dialogs from the composed app state. */
export function AppShell() {
  const {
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
  menuSlot,
  modeSlot,
  active,
  activeIndex,
  activeEditable,
  activeReadEdit,
  editing,
  toggleEdit,
  canOpenFind,
  findOpen,
  titleBarTitle,
  titleBarTitleFor,
  subscribeEdits,
  getEditSnapshot,
  getExternalSeq,
  sidebarCollapsed,
  isDirty,
  dirtyPaths,
  subscribeDirty,
  tabStripProps,
  view,
  docBarSlot,
  setDocBarSlot,
  inspectorOpen,
  toggleInspector,
  closeInspector,
  findBarEl,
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
  docxMenu,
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
  split,
  splitNarrow,
  } = useAppContext();
  // Side-by-side: both sides are shown unless the window is narrow, when only the active side is.
  const splitRouter =
    split.sides && !splitNarrow ? { sides: split.sides, ratio: split.ratio } : null;
  const splitSideTitle = (path: string): string => {
    const doc = openDocs.find((d) => d.path === path);
    return doc ? titleBarTitleFor(doc) : path;
  };
  const splitChrome =
    split.sides && splitRouter
      ? {
          ratio: split.ratio,
          onRatioChange: split.setRatio,
          left: {
            title: splitSideTitle(split.sides[0]),
            active: split.activeSide === 0,
            onSelect: () => void activate(split.sides?.[0] ?? ""),
            onClose: () => split.closeSide(0),
          },
          right: {
            title: splitSideTitle(split.sides[1]),
            active: split.activeSide === 1,
            onSelect: () => void activate(split.sides?.[1] ?? ""),
            onClose: () => split.closeSide(1),
          },
        }
      : null;
  return (
    <AppFrame>
      <div
        className="vr-app-root flex h-full w-full bg-[var(--chrome)] text-paper"
        {...rootDragProps}
      >
        {dragOver && <DropOverlay />}
        {/* Keyboard/screen-reader users can jump straight past the sidebar + toolbars to the document. */}
        <a href="#vr-doc-pane" className="vr-skip-link">
          Skip to content
        </a>
        {!distractionFree && (
          <Sidebar
            activePath={activePath}
            openPaths={openPathsSet}
            recents={recents}
            pinnedPaths={pinnedPaths}
            pinnedEntries={pinnedEntries}
            onActivate={activate}
            onOpenRecent={openRecent}
            onOpenPath={openExplorerPath}
            onTogglePin={onTogglePin}
            onTogglePinDir={library.onTogglePinDir}
            onClearRecents={library.onClearRecents}
            onOpenDialog={onOpenDialog}
            onOpenUrl={openUrl}
            onOpenClipboard={openFromClipboard}
            onNew={newDocument}
            onOpenSettings={handleOpenSettings}
            mode={sidebarMode}
            setOpen={setSidebarOpen}
            titlebarSlot={menuSlot}
          />
        )}
        <Plane className="min-w-0 flex-1 overflow-visible">
          <main className="flex min-h-0 min-w-0 flex-1 flex-col">
            {!distractionFree && (
              <Toolbar
                doc={active}
                title={titleBarTitle}
                compute={titleBarTitleFor}
                subscribeEdits={subscribeEdits}
                getEditSnapshot={getEditSnapshot}
                sidebarCollapsed={sidebarCollapsed}
                menuSlot={menuSlot}
                isDirty={isDirty}
                dirtyPaths={dirtyPaths}
                subscribeDirty={subscribeDirty}
                tabs={tabStripProps}
                modeSlot={
                  active && (
                    <TitleTools
                      doc={active}
                      editable={activeEditable}
                      dirtyHint={dirtyPaths.has(active.path)}
                      isDirty={isDirty}
                      subscribeDirty={subscribeDirty}
                      onSave={() => {
                        if (active.format === "docx" && docxMenu) void docxMenu.save();
                        else if (active.format === "html") docs.onHtmlSaveShortcut(active.path);
                        else onSave(active);
                      }}
                      canFind={canOpenFind}
                      findOpen={findOpen}
                      onToggleFind={() => toggleFind(false)}
                      inspectorOpen={inspectorOpen}
                      onToggleInspector={toggleInspector}
                    />
                  )
                }
              />
            )}
            {/* The Info inspector is a flex SIBLING of the content plane — the plane shrinks so the
                panel never overlaps the floating format bar or find bar inside it. */}
            <DocumentPane
              active={active}
              activeIndex={activeIndex}
              activeEditable={activeEditable}
              editing={activeReadEdit === "edit"}
              onToggleEdit={toggleEdit}
              view={view}
              distractionFree={distractionFree}
              docBarSlot={docBarSlot}
              setDocBarSlot={setDocBarSlot}
              modeSlot={modeSlot}
              inspectorOpen={inspectorOpen}
              closeInspector={closeInspector}
              findBarEl={findBarEl}
              zoom={zoom}
              openingPath={docs.openingPath}
              restoringSession={restoringSession}
              openDocs={openDocs}
              splitChrome={splitChrome}
              startPage={{
                onNew: newDocument,
                onOpenDialog,
                onOpenUrl: openUrl,
                onOpenClipboard: openFromClipboard,
                recents,
                onOpenRecent: openRecent,
              }}
              blockDrafts={blockDrafts}
              router={{
                mountedDocs: openDocs,
                activePath,
                livePaths,
                renderedPaths,
                views,
                editing,
                contentScrollRef,
                onContentScroll: viewState.onContentScroll,
                onDocumentWheel: zoom.onDocumentWheel,
                subscribeEdits,
                getEditSnapshot,
                getExternalSeq,
                sourceViewStateRef,
                onTxtChange: docs.onTxtChange,
                onSave,
                onDocxSaveAs: docs.onDocxSaveAs,
                onDocxSave: docs.onDocxSave,
                onDocxChange: docs.onDocxChange,
                docxSaver: docs.docxSaver,
                imageSaver: docs.imageSaver,
                docxSaversRef: docs.docxSaversRef,
                pdfSaversRef: docs.pdfSaversRef,
                pdfSavePlansRef: docs.pdfSavePlansRef,
                imageSaversRef: docs.imageSaversRef,
                setDocxMenu,
                setPdfPrint: registerPdfPrint,
                setMarkdownExport: registerMarkdownExport,
                onImageChange: docs.onImageChange,
                onPdfDirtyChange: docs.onPdfDirtyChange,
                openImageSibling: docs.openImageSibling,
                registerSearchProviderFor,
                onPdfViewState: viewState.onPdfViewState,
                findBarEl: null,
                findMode,
                canReplaceSearch: !!searchProvider?.canReplace,
                onChangeView,
                toggleFind,
                closeFind,
                onOpenPath: onOpenPathForRouter,
                trackMdxGrant: docs.trackMdxGrant,
                htmlPropsFor,
                split: splitRouter,
                onActivatePath: (path: string) => void activate(path),
              }}
              subscribeEdits={subscribeEdits}
              getEditSnapshot={getEditSnapshot}
            />
          </main>
        </Plane>
        {docContextMenu && (
          <DocumentContextMenu
            menu={docContextMenu}
            onClose={closeDocContextMenu}
            onCopyContents={copyContents}
          />
        )}
        <ToastViewport />
        <AppDialogsHost
          docs={docs}
          openDocs={openDocs}
          quitDirtyDocs={quitDirtyDocs}
          paletteItems={paletteItems}
          overlays={{
            settingsOpen,
            setSettingsOpen,
            paletteOpen,
            setPaletteOpen,
            helpOpen,
            setHelpOpen,
            openUrlDialog,
            setOpenUrlDialog,
          }}
          onHistoryPurged={library.onHistoryPurged}
          open={open}
          openLiveUrl={openLiveUrl}
          viewConfirm={
            viewState.pendingViewChange
              ? {
                  onDone: () => void viewState.confirmViewChange("done"),
                  onDiscard: () => void viewState.confirmViewChange("discard"),
                  onStay: () => void viewState.confirmViewChange("stay"),
                  error:
                    viewState.pendingViewChange.drafts.find((d) => d.error)?.error ??
                    viewState.pendingViewChange.drafts.find((d) => d.reason)?.reason ??
                    null,
                }
              : null
          }
          fullscreenConfirm={fullscreenConfirm}
        />
      </div>
    </AppFrame>
  );
}
