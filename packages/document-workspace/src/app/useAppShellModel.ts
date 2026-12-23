import { useAppContext } from "./AppProvider.js";

/** The composed app state, plus the rules the frame needs to lay it out. */
export function useAppShellModel() {
  const app = useAppContext();
  const { split, splitNarrow, openDocs, titleBarTitleFor, activate, active, docxMenu, docs, onSave, viewState } = app;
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
  const saveActive = () => {
    if (!active) return;
    if (active.format === "docx" && docxMenu) void docxMenu.save();
    else if (active.format === "html") docs.onHtmlSaveShortcut(active.path);
    else onSave(active);
  };
  const viewConfirm = viewState.pendingViewChange
    ? {
        onDone: () => void viewState.confirmViewChange("done"),
        onDiscard: () => void viewState.confirmViewChange("discard"),
        onStay: () => void viewState.confirmViewChange("stay"),
        error:
          viewState.pendingViewChange.drafts.find((d) => d.error)?.error ??
          viewState.pendingViewChange.drafts.find((d) => d.reason)?.reason ??
          null,
      }
    : null;
  return { ...app, splitRouter, splitChrome, saveActive, viewConfirm };
}
