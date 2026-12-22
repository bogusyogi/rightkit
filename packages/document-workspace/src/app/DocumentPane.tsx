import type { ComponentProps, ReactNode } from "react";
import { tabDomId } from "./tabs/tabIds.js";
import { PencilSimple } from "@phosphor-icons/react/dist/icons/PencilSimple";
import { shortcutLabel } from "@rightkit/document-core/platform";
import { DocumentTools } from "./shell/DocumentTools.js";
import { DocBarSlotContext } from "@rightkit/document-core/app/shell/docBar";
import { InfoInspector } from "./shell/InfoInspector.js";
import { StartPage } from "./shell/StartPage.js";
import { OpeningProgress } from "./OpeningProgress.js";
import { BlockDraftProvider } from "@rightkit/document-core/app/BlockDraftContext";
import { DocumentRouterTable } from "./DocumentRouterTable.js";
import { SplitLayout } from "./split/SplitLayout.js";
import type { LoadedDocument } from "@rightkit/document-core/documents/types";

type InspectorProps = ComponentProps<typeof InfoInspector>;
type RouterProps = ComponentProps<typeof DocumentRouterTable>;

export type DocumentPaneProps = {
  active: LoadedDocument | null;
  activeIndex: number;
  activeEditable: boolean;
  editing: boolean;
  onToggleEdit: () => void;
  view: ComponentProps<typeof DocumentTools>["view"];
  distractionFree: boolean;
  docBarSlot: HTMLElement | null;
  setDocBarSlot: (el: HTMLElement | null) => void;
  modeSlot: ReactNode;
  inspectorOpen: boolean;
  closeInspector: () => void;
  findBarEl: ReactNode;
  zoom: {
    zoomHud: ReactNode;
    zoomedAwayFromDefault: boolean;
    zoomPercentLabel: string;
    resetDocumentZoom: () => void;
  };
  openingPath: string | null;
  restoringSession: boolean;
  openDocs: LoadedDocument[];
  startPage: ComponentProps<typeof StartPage>;
  blockDrafts: ComponentProps<typeof BlockDraftProvider>["registry"];
  router: RouterProps;
  /** Side-by-side chrome (headers and divider) over the plane; null when one page is shown. */
  splitChrome: ComponentProps<typeof SplitLayout> | null;
  subscribeEdits: InspectorProps["subscribeEdits"];
  getEditSnapshot: InspectorProps["getEditSnapshot"];
};

/** The document column: the content plane (find bar, zoom pill, opening/restore indicators, start
 * page, router table), the tool bar under it, and the Info inspector. */
export function DocumentPane(p: DocumentPaneProps) {
  const { active, distractionFree, zoom } = p;
  return (
    <div data-vr-sheet={distractionFree ? undefined : ""} className="flex min-h-0 min-w-0 flex-1">
      <div className="relative flex min-h-0 min-w-0 flex-1 flex-col">
        <DocBarSlotContext.Provider value={distractionFree ? null : p.docBarSlot}>
          <div
            data-vr-content-plane
            id="vr-doc-pane"
            role="tabpanel"
            aria-labelledby={active ? tabDomId(active) : undefined}
            className="relative min-h-0 min-w-0 flex-1 overflow-hidden bg-[var(--reader-surface)]"
          >
            {p.findBarEl && (
              <div
                data-vr-toolbar-find=""
                className="no-print vr-chrome absolute top-2 z-50 overflow-y-auto max-h-[calc(100%-1rem)]"
              >
                {p.findBarEl}
              </div>
            )}
            {/* While zoom is off 100% the pill STAYS and becomes the reset control. Cmd/Ctrl+0 has
          always reset zoom, but nothing advertised it, so a mis-scrolled document looked stuck.
          At 100% it reverts to the old transient read-out and stops taking pointer events. */}
            {zoom.zoomedAwayFromDefault ? (
              <button
                type="button"
                onClick={zoom.resetDocumentZoom}
                aria-label="Reset zoom to 100%"
                className="no-print absolute right-4 top-4 z-50 rounded border border-line bg-panel-2 px-2 py-1 font-mono text-xs text-muted shadow-xl hover:text-fg"
              >
                {zoom.zoomPercentLabel} · Reset
              </button>
            ) : (
              zoom.zoomHud && (
                <div className="no-print pointer-events-none absolute right-4 top-4 z-50 rounded border border-line bg-panel-2 px-2 py-1 font-mono text-xs text-muted shadow-xl">
                  {zoom.zoomHud}
                </div>
              )
            )}
            {p.openingPath && (
              <OpeningProgress
                key={p.openingPath}
                fileName={p.openingPath.split(/[\\/]/).pop() || "document"}
              />
            )}
            {/* Restore indicator: only show once the launch effect has populated tabs (openDocs
          non-empty) but no tab is active yet. Before that (initial mount, no saved session)
          the StartPage is the right thing — the launch effect flips restoringSession true
          on entry and false in `finally`. Gating on openDocs.length > 0 keeps the existing
          "fresh launch with nothing to restore" path showing StartPage immediately, so
          its interactions (New document, Open URL, Paste) keep working. */}
            {!active && p.restoringSession && p.openDocs.length > 0 && (
              <div
                role="status"
                aria-live="polite"
                data-testid="restoring-session"
                className="absolute inset-0 flex items-center justify-center bg-[var(--reader-surface)] outline-none"
              >
                <div className="flex items-center gap-3 font-sans text-sm text-muted">
                  <span className="h-2 w-2 animate-pulse rounded-full bg-copper" aria-hidden />
                  Restoring session…
                </div>
              </div>
            )}
            {!active && (!p.restoringSession || p.openDocs.length === 0) && (
              <div className="absolute inset-0 overflow-auto bg-[var(--reader-surface)] outline-none">
                <StartPage {...p.startPage} />
              </div>
            )}
            {/* One scroll pane per MOUNTED tab. Inactive panes stay in layout with visibility:hidden —
          React keeps their state (DOM, iframe, scroll), and WebView2 doesn't discard srcdoc
          iframes the way it can on display:none transitions. Only the active pane owns the
          shared scroll ref + wheel/scroll handlers. */}
            {p.splitChrome && <SplitLayout {...p.splitChrome} />}
            <BlockDraftProvider registry={p.blockDrafts}>
              <DocumentRouterTable {...p.router} />
            </BlockDraftProvider>
          </div>
        </DocBarSlotContext.Provider>
        {/* One bar under the page: the format's own tools (portalled in through <DocBar>), then how the
            document is shown, then Edit or Done. Outside the scrolling plane, so it covers nothing. */}
        {active && !distractionFree && (
          <div data-vr-dock={active.format} className="no-print">
            <div data-vr-doc-bar>
              <div ref={p.setDocBarSlot} data-vr-dock-tools />
              {p.modeSlot}
              <DocumentTools doc={active} view={p.view} />
              {p.activeEditable && (
                <button
                  type="button"
                  data-vr-edit-toggle={p.editing ? "done" : "edit"}
                  title={
                    p.editing
                      ? `Finish editing (${shortcutLabel("mod+e")})`
                      : `Edit this document (${shortcutLabel("mod+e")})`
                  }
                  onClick={p.onToggleEdit}
                  className="vr-press vr-focus"
                >
                  {!p.editing && <PencilSimple size={16} aria-hidden />}
                  {p.editing ? "Done" : "Edit"}
                </button>
              )}
            </div>
          </div>
        )}
      </div>
      {p.inspectorOpen && active && !distractionFree && (
        <InfoInspector
          doc={active}
          onClose={p.closeInspector}
          subscribeEdits={p.subscribeEdits}
          getEditSnapshot={p.getEditSnapshot}
        />
      )}
    </div>
  );
}
